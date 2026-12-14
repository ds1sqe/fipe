//! The envelope format, the cache entries an executable carries beside
//! a unit or envelope, and rebuilding the program from either form.
use super::{
    bytes, carried, executable, fnv, number, parsed, parsed_files, transported,
    Error, NativeInput, Reader, SourceProfile, Unit,
};
use fipe_admit::admit::{self, Executable, Limits, PrepareError, Store};
use fipe_check::check::{self, Standalone};
use fipe_host_runner::PrepareProfile;
use fipe_library::library;
use fipe_mir::mir::Program;
use fipe_semantic::decl::Declarations;
use std::collections::BTreeMap;

/// The first eight bytes of an encoded [`Envelope`]. A [`Unit`] starts
/// with its fingerprint instead; one that equals these bytes fails to
/// decode as an envelope, so it is refused, never misread.
pub const ENVELOPE_MAGIC: [u8; 8] = *b"\0fipenv\x01";
const ENVELOPE_VERSION: u64 = 1;

/// The sources an executable built under a library profile carries.
///
/// They are the host declarations, the library sources with their
/// dependencies, roots and owner-local bindings, `main` and its file
/// modules, and a fingerprint that seals both the program they compile
/// to and every other byte of the envelope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub profile: SourceProfile,
    pub declarations: Vec<(String, String)>,
    /// Each library source: its name, text and declared dependencies.
    pub prepared: Vec<(String, String, Vec<String>)>,
    pub roots: Vec<String>,
    /// Each owner-local binding: owner, local name, target source.
    pub bindings: Vec<(String, String, String)>,
    pub main: String,
    pub files: Vec<(String, String)>,
    pub fingerprint: u64,
}

impl Envelope {
    /// The envelope of `main` and its file modules under `profile`'s
    /// declarations and prepared library, and its checked program.
    ///
    /// # Errors
    /// The Legacy profile, which carries a [`Unit`]; a source diagnostic
    /// or a located native transport refusal.
    pub fn new_checked(
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
    ) -> Result<(Self, Executable), String> {
        Self::new_in(profile, main, files, None)
    }

    /// As [`Self::new_checked`], its check reusing and filling `store`,
    /// as startup reuses an executable's [`embedded`] entries.
    ///
    /// # Errors
    /// As [`Self::new_checked`].
    pub fn new_cached(
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
        store: &dyn Store,
    ) -> Result<(Self, Executable), String> {
        Self::new_in(profile, main, files, Some(store))
    }

    fn new_in(
        profile: SourceProfile,
        main: &str,
        files: Vec<(String, String)>,
        store: Option<&dyn Store>,
    ) -> Result<(Self, Executable), String> {
        let prepared = profile
            .prepared()
            .ok_or("the legacy profile builds a unit, not an envelope")?;
        let owned = |text: &&str| String::from(*text);
        let mut envelope = Self {
            profile,
            declarations: profile
                .declaration_sources()
                .iter()
                .map(|(name, text)| (owned(name), owned(text)))
                .collect(),
            prepared: prepared
                .sources()
                .map(|(name, text)| {
                    let dependencies = prepared.dependencies(name);
                    let dependencies =
                        dependencies.into_iter().flatten().map(String::from);
                    (name.into(), text.into(), dependencies.collect())
                })
                .collect(),
            roots: vec![String::from("std")],
            bindings: prepared
                .bindings()
                .map(|row| {
                    (row.owner.into(), row.local.into(), row.target.into())
                })
                .collect(),
            main: main.into(),
            files,
            fingerprint: 0,
        };
        let (code, program) = envelope.checked(store)?;
        envelope.fingerprint = envelope.seal(program);
        Ok((envelope, code))
    }

    /// A program fingerprint sealed with every byte before the
    /// envelope's own fingerprint.
    pub(super) fn seal(&self, program: u64) -> u64 {
        let mut bytes = program.to_le_bytes().to_vec();
        bytes.extend(self.body());
        fnv(&bytes)
    }

    /// Prepare the library and check `main` over it, then verify native
    /// transport, all before any startup effect.
    ///
    /// # Errors
    /// Declarations or a library that do not prepare, a source
    /// diagnostic, or a located native transport refusal.
    pub fn compile_checked(&self) -> Result<Executable, String> {
        self.checked(None).map(|(code, _)| code)
    }

    /// The checked code, reusing `store`'s entries when there is one, so
    /// that a hit does not prepare the library, and the fingerprint of
    /// the join it emits.
    pub(super) fn checked(
        &self,
        store: Option<&dyn Store>,
    ) -> Result<(Executable, u64), String> {
        let (files, options) = (self.files.clone(), check::Options::default());
        let (interface, limits) =
            (Limits::default(), admit::ProducerLimits::default());
        let report = match store {
            Some(store) => {
                let declarations = self.declarations()?;
                let dependencies = self.dependencies();
                let sources = self.library(&dependencies);
                let roots: Vec<&str> =
                    self.roots.iter().map(String::as_str).collect();
                let report = Executable::check_bound_script_cached(
                    &self.main,
                    "",
                    files,
                    &sources,
                    &roots,
                    &self.bindings(),
                    &declarations,
                    options,
                    interface,
                    limits,
                    store,
                );
                if matches!(report, Err(PrepareError::InvalidSource { .. })) {
                    // The library's own refusal, in the words of a check
                    // without a store.
                    self.prepared()?;
                }
                report
            }
            None => Executable::check_prepared_script(
                &self.main,
                "",
                files,
                &self.prepared()?,
                options,
                interface,
                limits,
            ),
        };
        let code = executable(report)?;
        let fingerprint = transported(&code, || self.standalone())?;
        Ok((code, fingerprint))
    }

    /// The same sources checked by `Standalone` over the prepared
    /// library, as a VM runs them.
    ///
    /// # Errors
    /// As [`Self::compile_checked`], without the transport check.
    pub fn standalone(&self) -> Result<Standalone, String> {
        let prepared = self.prepared()?;
        let module = parsed("main", &self.main)?;
        let files = parsed_files(&self.files)?;
        Standalone::check_prepared(
            &module,
            &prepared,
            &files,
            check::Options::default(),
            None,
        )
        .map_err(|errors| format!("main: {errors:?}"))
    }

    fn prepared(&self) -> Result<library::Prepared, String> {
        let declarations = self.declarations()?;
        let dependencies = self.dependencies();
        let sources = self.library(&dependencies);
        let roots: Vec<&str> = self.roots.iter().map(String::as_str).collect();
        // Its bytes are the executable's own, so only their count bounds
        // them, as `Executable::check_bound_script_cached` bounds them.
        let limits = library::Limits {
            modules: sources.len(),
            source_bytes: usize::MAX,
        };
        library::prepare_bound(
            &sources,
            &roots,
            &declarations,
            limits,
            &self.bindings(),
        )
        .map_err(|error| format!("the library: {error:?}"))
    }

    fn declarations(&self) -> Result<Declarations, String> {
        let mut declarations = Declarations::new();
        for (name, text) in &self.declarations {
            let declared = if name == "commands" {
                declarations.commands(text)
            } else {
                declarations.module(name, text)
            };
            declared.map_err(|errors| format!("{name}: {errors:?}"))?;
        }
        Ok(declarations)
    }

    fn dependencies(&self) -> Vec<Vec<&str>> {
        self.prepared
            .iter()
            .map(|(_, _, names)| names.iter().map(String::as_str).collect())
            .collect()
    }

    /// The library's sources, each with its entry of `dependencies`.
    fn library<'a>(
        &'a self,
        dependencies: &'a [Vec<&'a str>],
    ) -> Vec<library::Source<'a>> {
        self.prepared
            .iter()
            .zip(dependencies)
            .map(|((name, text, _), dependencies)| library::Source {
                name,
                text,
                dependencies,
            })
            .collect()
    }

    fn bindings(&self) -> Vec<library::Binding<'_>> {
        self.bindings
            .iter()
            .map(|(owner, local, target)| library::Binding {
                owner,
                local,
                target,
            })
            .collect()
    }

    /// The source of each namespace a Fault may name: `main`, its file
    /// modules, then the library's.
    #[must_use]
    pub fn sources(&self) -> Vec<(String, String)> {
        let main = (String::from("main"), self.main.clone());
        let library = self
            .prepared
            .iter()
            .map(|(name, text, _)| (name.clone(), text.clone()));
        std::iter::once(main)
            .chain(self.files.iter().cloned())
            .chain(library)
            .collect()
    }

    fn body(&self) -> Vec<u8> {
        let mut out = ENVELOPE_MAGIC.to_vec();
        number(&mut out, ENVELOPE_VERSION);
        number(
            &mut out,
            match self.profile {
                SourceProfile::Legacy => 0,
                SourceProfile::Standard => 1,
                SourceProfile::None => 2,
            },
        );
        let list = |out: &mut Vec<u8>, count: usize| number(out, count as u64);
        let text =
            |out: &mut Vec<u8>, text: &String| bytes(out, text.as_bytes());
        list(&mut out, self.declarations.len());
        for (name, source) in &self.declarations {
            text(&mut out, name);
            text(&mut out, source);
        }
        list(&mut out, self.prepared.len());
        for (name, source, dependencies) in &self.prepared {
            text(&mut out, name);
            text(&mut out, source);
            list(&mut out, dependencies.len());
            for name in dependencies {
                text(&mut out, name);
            }
        }
        list(&mut out, self.roots.len());
        for root in &self.roots {
            text(&mut out, root);
        }
        list(&mut out, self.bindings.len());
        for (owner, local, target) in &self.bindings {
            text(&mut out, owner);
            text(&mut out, local);
            text(&mut out, target);
        }
        text(&mut out, &self.main);
        list(&mut out, self.files.len());
        for (stem, source) in &self.files {
            text(&mut out, stem);
            text(&mut out, source);
        }
        out
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.body();
        number(&mut out, self.fingerprint);
        out
    }

    /// # Errors
    ///
    /// Bytes that are not an envelope: another magic or version, a
    /// Legacy or unknown profile, a list longer than the bytes left, a
    /// repeated name, or bytes after the fingerprint.
    pub fn decode(input: &[u8]) -> Result<Self, Error> {
        let rest = input
            .strip_prefix(&ENVELOPE_MAGIC)
            .ok_or(Error::Malformed)?;
        let mut input = Reader(rest);
        if input.number()? != ENVELOPE_VERSION {
            return Err(Error::Malformed);
        }
        let profile = match input.number()? {
            1 => SourceProfile::Standard,
            2 => SourceProfile::None,
            _ => return Err(Error::Malformed),
        };
        let pair = |input: &mut Reader<'_>| Ok((input.text()?, input.text()?));
        let declarations = input.list(16, pair)?;
        let prepared = input.list(24, |input| {
            Ok((input.text()?, input.text()?, input.list(8, Reader::text)?))
        })?;
        let roots = input.list(8, Reader::text)?;
        let bindings = input.list(24, |input| {
            Ok((input.text()?, input.text()?, input.text()?))
        })?;
        let main = input.text()?;
        let files = input.list(16, pair)?;
        let fingerprint = input.number()?;
        if !input.0.is_empty() {
            return Err(Error::Malformed);
        }
        if !unique(declarations.iter().map(|(name, _)| name))
            || !unique(prepared.iter().map(|(name, _, _)| name))
            || !unique(files.iter().map(|(name, _)| name))
        {
            return Err(Error::Malformed);
        }
        Ok(Self {
            profile,
            declarations,
            prepared,
            roots,
            bindings,
            main,
            files,
            fingerprint,
        })
    }
}

fn unique<'a>(mut names: impl Iterator<Item = &'a String>) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    names.all(|name| seen.insert(name))
}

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
