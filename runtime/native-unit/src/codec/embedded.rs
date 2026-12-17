//! The bytes an executable embeds: its unit or envelope beside the
//! compilation cache entries, and the program rebuilt from them.
use super::{
    bytes, carried, number, Envelope, Error, NativeInput, Reader,
    SourceProfile, Unit, ENVELOPE_MAGIC,
};
use fipe_admit::admit::{Executable, Store};
use fipe_base::error::nat;
use fipe_host_runner::PrepareProfile;
use fipe_lex::lex::lex;
use fipe_mir::mir::Program;
use fipe_parse::parse::parse;
use fipe_semantic::resolve;
use std::{collections::BTreeMap, path::Path};

/// The first eight bytes of an executable's [`embedded`] bytes.
///
/// They hold compilation cache entries beside its [`Unit`] or
/// [`Envelope`]. A unit whose fingerprint equals them is refused, as one
/// that equals [`ENVELOPE_MAGIC`] is.
pub const ENTRIES_MAGIC: [u8; 8] = *b"\0fipcch\x01";

/// The compilation cache entries a build records for its executable:
/// `get` finds nothing, so every check is cold, and `put` keeps.
#[derive(Default)]
pub struct Recorded(std::cell::RefCell<BTreeMap<String, Vec<u8>>>);

impl Store for Recorded {
    fn get(&self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn put(&self, name: &str, bytes: &[u8]) {
        self.0.borrow_mut().insert(name.into(), bytes.to_vec());
    }
}

/// The compilation cache entries an executable carries. They are its
/// own bytes, trusted like the rest of the binary: `get` finds them,
/// and `put` drops, so startup writes nothing.
pub struct Embedded<'a>(pub(super) BTreeMap<&'a str, &'a [u8]>);

impl Store for Embedded<'_> {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).map(|bytes| bytes.to_vec())
    }
    fn put(&self, _: &str, _: &[u8]) {}
}

impl Unit {
    /// Check a file entry and return its embedded bytes and native code.
    /// The stem of `path` anchors `self.child` in the supplied file modules.
    ///
    /// # Errors
    /// As [`Self::new_cached`].
    ///
    /// ```
    /// use fipe_native::codec::{Unit, rebuild};
    /// let files = vec![("app.child".into(), "pub n = 8".into())];
    /// let (bytes, _) = Unit::build("app.fipe".as_ref(),
    ///     "use self.child\nchild.n", vec![], files).unwrap();
    /// assert!(rebuild(&bytes).is_ok());
    /// ```
    pub fn build(
        path: &Path,
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
    ) -> Result<(Vec<u8>, Executable), String> {
        Self::check_names(&host, &files)?;
        build(path, main, SourceProfile::Legacy, |home, store| {
            let (unit, code) =
                Self::new_in(main, host, files, home, Some(store))?;
            Ok((unit.encode(), code))
        })
    }
}

impl Envelope {
    /// As [`Unit::build`] for a library profile.
    ///
    /// # Errors
    /// As [`Self::new_cached`].
    ///
    /// ```
    /// use fipe_native::codec::{Envelope, SourceProfile, rebuild};
    /// let files = vec![("app.child".into(), "pub n = 8".into())];
    /// let (bytes, _) = Envelope::build("app.fipe".as_ref(), SourceProfile::None,
    ///     "use self.child\nchild.n", files).unwrap();
    /// assert!(rebuild(&bytes).is_ok());
    /// ```
    pub fn build(
        path: &Path,
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
    ) -> Result<(Vec<u8>, Executable), String> {
        build(path, main, profile, |home, store| {
            let (envelope, code) =
                Self::new_in(profile, main, files, home, Some(store))?;
            Ok((envelope.encode(), code))
        })
    }
}

// A home precedes the unit or envelope inside the cache framing. The
// second word is an impossible source count even if a unit's fingerprint
// happens to match the first word.
const HOME_MAGIC: &[u8] = b"\0fipdir\x01\xff\xff\xff\xff\xff\xff\xff\xff";

fn build(
    path: &Path,
    main: &str,
    profile: SourceProfile,
    check: impl FnOnce(
        Option<&str>,
        &Recorded,
    ) -> Result<(Vec<u8>, Executable), String>,
) -> Result<(Vec<u8>, Executable), String> {
    // Only explicit child imports depend on the entry stem. Keep the
    // existing cache key and bytes for all other scripts. The check
    // below owns diagnostics, including syntax errors.
    let children = parse(lex(main)).is_ok_and(|module| {
        resolve::imported_modules(&module)
            .iter()
            .any(|(root, _)| root.starts_with("self."))
    });
    let home = children
        .then(|| path.file_stem().unwrap_or_default().to_string_lossy());
    let recorded = Recorded::default();
    let (mut inner, code) = check(home.as_deref(), &recorded)?;
    if let Some(home) = home {
        let mut named = HOME_MAGIC.to_vec();
        bytes(&mut named, home.as_bytes());
        named.extend(inner);
        inner = named;
    }
    Ok((embedded(&inner, profile, recorded), code))
}

fn split_home(bytes: &[u8]) -> Result<(Option<String>, &[u8]), String> {
    let Some(rest) = bytes.strip_prefix(HOME_MAGIC) else {
        return Ok((None, bytes));
    };
    let mut input = Reader(rest);
    let home = input
        .text()
        .map_err(|error| error.diagnostic().to_string())?;
    Ok((Some(home), input.0))
}

/// The bytes an executable carries with cache entries.
///
/// After [`ENTRIES_MAGIC`] comes `inner`, a unit or envelope prefixed
/// by the entry stem when the entry imports children. The named
/// cache entries follow, including those in
/// `recorded` and the checked declarations for `profile`. Startup reuses
/// each matching entry and checks cold on a miss.
#[must_use]
pub fn embedded(
    inner: &[u8],
    profile: SourceProfile,
    recorded: Recorded,
) -> Vec<u8> {
    // Checked for the entry it puts.
    drop(profile.checked_declarations(Some(&recorded)));
    let entries = recorded.0.into_inner();
    let mut out = ENTRIES_MAGIC.to_vec();
    bytes(&mut out, inner);
    number(&mut out, entries.len() as u64);
    for (name, entry) in &entries {
        bytes(&mut out, name.as_bytes());
        bytes(&mut out, entry);
    }
    out
}

/// The unit or envelope bytes an executable carries, and its embedded
/// entries when it has them.
///
/// # Errors
/// [`ENTRIES_MAGIC`] followed by bytes that are not inner bytes and
/// entries with distinct UTF-8 names, exactly.
pub(super) fn entries(
    bytes: &[u8],
) -> Result<(&[u8], Option<Embedded<'_>>), Error> {
    fn count(rest: &mut &[u8]) -> Result<usize, Error> {
        let mut reader = Reader(rest);
        let count = reader.index()?;
        *rest = reader.0;
        Ok(count)
    }
    fn piece<'a>(rest: &mut &'a [u8]) -> Result<&'a [u8], Error> {
        let length = count(rest)?;
        if rest.len() < length {
            return Err(Error::Short);
        }
        let (taken, tail) = rest.split_at(length);
        *rest = tail;
        Ok(taken)
    }
    let Some(mut rest) = bytes.strip_prefix(&ENTRIES_MAGIC) else {
        return Ok((bytes, None));
    };
    let inner = piece(&mut rest)?;
    let mut entries = BTreeMap::new();
    for _ in 0..count(&mut rest)? {
        let name = std::str::from_utf8(piece(&mut rest)?)
            .map_err(|_| Error::Malformed)?;
        if entries.insert(name, piece(&mut rest)?).is_some() {
            return Err(Error::RepeatedEntry(name.to_owned()));
        }
    }
    if !rest.is_empty() {
        return Err(Error::Malformed);
    }
    Ok((inner, Some(Embedded(entries))))
}

/// A program an executable carries, rebuilt.
///
/// This holds the checked code, the join used to generate native code,
/// the source profile, the sources a Fault may name and the executable's
/// cache entries, including the host's checked declarations.
pub struct Rebuilt<'a> {
    pub code: Executable,
    /// The join, sharing the code's tables: read it only while `code`
    /// lives, as dropping the code empties them.
    pub program: Program,
    pub profile: SourceProfile,
    pub sources: Vec<(String, String)>,
    pub entries: Option<Embedded<'a>>,
}

/// The program an executable carries, rebuilt.
///
/// The check reuses matching [`embedded`] entries and compares the
/// computed fingerprint with the stored number. A [`Unit`] records the
/// program fingerprint. An [`Envelope`] records a fingerprint computed
/// from the program fingerprint and all envelope bytes before the
/// stored number, including source text and comments.
///
/// # Errors
/// Bytes that do not decode, sources that do not rebuild or a computed
/// fingerprint that differs from the stored one. The diagnostic keeps
/// the name of a repeated row.
///
/// ```
/// use fipe_native::codec::{Unit, rebuild};
/// assert!(rebuild(&[0]).err().unwrap().starts_with("error[NAT001]"));
/// let (mut unit, _) = Unit::new_checked("42", vec![], vec![]).unwrap();
/// unit.fingerprint ^= 1;
/// let reason = rebuild(&unit.encode()).err().unwrap();
/// assert!(reason.starts_with("error[NAT014] native.fingerprint:"));
/// ```
pub fn rebuild(bytes: &[u8]) -> Result<Rebuilt<'_>, String> {
    let (bytes, entries) =
        entries(bytes).map_err(|error| error.diagnostic().to_string())?;
    let (home, bytes) = split_home(bytes)?;
    let store = entries.as_ref().map(|entries| entries as &dyn Store);
    let is_envelope = bytes.starts_with(&ENVELOPE_MAGIC);
    let (code, profile, sources, sealed) = if is_envelope {
        let envelope = Envelope::decode(bytes)
            .map_err(|error| error.diagnostic().to_string())?;
        let (code, program) = envelope.checked(home.as_deref(), store)?;
        let sealed = envelope.seal(program) == envelope.fingerprint;
        (code, envelope.profile, envelope.sources(), sealed)
    } else {
        let unit = Unit::decode(bytes)
            .map_err(|error| error.diagnostic().to_string())?;
        let (code, program) = unit.checked(home.as_deref(), store)?;
        let sources = unit.sources.iter().chain(&unit.files).cloned().collect();
        (
            code,
            SourceProfile::Legacy,
            sources,
            program == unit.fingerprint,
        )
    };
    if !sealed {
        let what = if is_envelope { "envelope" } else { "program" };
        return Err(format!(
            "{}: the computed {what} fingerprint differs from the stored fingerprint",
            nat::FINGERPRINT.label()
        ));
    }
    let program = code.with_native_transport(Program::clone)?;
    Ok(Rebuilt {
        code,
        program,
        profile,
        sources,
        entries,
    })
}

/// Whether the program an executable carries is [`carried`], for a host
/// that does not price resources as the checked route does; checked
/// again by `Standalone`.
///
/// # Errors
/// Decoding and checking use the same diagnostics as [`rebuild`].
/// This call does not compare the program fingerprint.
///
/// ```
/// use fipe_native::codec::{Unit, carried_bytes};
/// let unit = Unit {
///     sources: vec![("main".into(), "1".into())],
///     files: vec![("a".into(), "pub n = 1".into()); 2],
///     fingerprint: 0,
/// };
/// let error = carried_bytes(&unit.encode()).unwrap_err();
/// assert!(error.contains("repeated file module 'a'"));
/// ```
pub fn carried_bytes(bytes: &[u8]) -> Result<bool, String> {
    let (bytes, _) =
        entries(bytes).map_err(|error| error.diagnostic().to_string())?;
    let (home, bytes) = split_home(bytes)?;
    let standalone = if bytes.starts_with(&ENVELOPE_MAGIC) {
        Envelope::decode(bytes)
            .map_err(|error| error.diagnostic().to_string())?
            .standalone_at(home.as_deref())?
    } else {
        Unit::decode(bytes)
            .map_err(|error| error.diagnostic().to_string())?
            .standalone_at(home.as_deref())?
    };
    Ok(carried(&standalone))
}
