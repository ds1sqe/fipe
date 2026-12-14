//! The bytes an executable embeds: its unit or envelope beside the
//! compilation cache entries, and the program rebuilt from them.
use super::{
    bytes, carried, number, Envelope, Error, NativeInput, Reader,
    SourceProfile, Unit, ENVELOPE_MAGIC,
};
use fipe_admit::admit::{Executable, Store};
use fipe_host_runner::PrepareProfile;
use fipe_mir::mir::Program;
use std::collections::BTreeMap;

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

/// The bytes an executable carries with cache entries.
///
/// After [`ENTRIES_MAGIC`] comes `inner`, the encoding of a unit or
/// envelope. The named cache entries follow, including those in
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
            return Err(Error::Malformed);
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
/// It is a [`Unit`] or an [`Envelope`] by its magic, matched with its
/// fingerprint. Its check reuses the [`embedded`] entries it carries, if
/// any; one that misses is checked cold, with the same result.
///
/// # Errors
/// Bytes that do not decode, sources that do not rebuild, or a program
/// other than the one the executable was built from.
pub fn rebuild(bytes: &[u8]) -> Result<Rebuilt<'_>, String> {
    let mismatch = || {
        String::from(
            "the program does not match the one this executable was built from",
        )
    };
    let (bytes, entries) = entries(bytes).map_err(|error| error.to_string())?;
    let store = entries.as_ref().map(|entries| entries as &dyn Store);
    let (code, profile, sources, sealed) = if bytes.starts_with(&ENVELOPE_MAGIC)
    {
        let envelope =
            Envelope::decode(bytes).map_err(|error| error.to_string())?;
        let (code, program) = envelope.checked(store)?;
        let sealed = envelope.seal(program) == envelope.fingerprint;
        (code, envelope.profile, envelope.sources(), sealed)
    } else {
        let unit = Unit::decode(bytes).map_err(|error| error.to_string())?;
        let (code, program) = unit.checked(store)?;
        let sources = unit.sources.iter().chain(&unit.files).cloned().collect();
        (
            code,
            SourceProfile::Legacy,
            sources,
            program == unit.fingerprint,
        )
    };
    if !sealed {
        return Err(mismatch());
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
/// As [`rebuild`].
pub fn carried_bytes(bytes: &[u8]) -> Result<bool, String> {
    let (bytes, _) = entries(bytes).map_err(|error| error.to_string())?;
    let standalone = if bytes.starts_with(&ENVELOPE_MAGIC) {
        Envelope::decode(bytes)
            .map_err(|error| error.to_string())?
            .standalone()?
    } else {
        Unit::decode(bytes)
            .map_err(|error| error.to_string())?
            .standalone()?
    };
    Ok(carried(&standalone))
}
