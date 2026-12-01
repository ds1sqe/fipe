//! The byte formats the backend shares with its runtime: the unit an
//! executable carries, and the frames of the host pipe.
//!
//! An integer is eight bytes little-endian; text and a list are their
//! length, then their contents.
//!
//! A function crosses only where the host shows it, in a main line or
//! the run's result, as the placeholder [`function`], which shows as
//! `<function>`; in a request or a reply it is [`Error::Opaque`].
//!
//! Both backends and the runtime use this crate, so each format has
//! one implementation.
use fipe::{
    admission::{Executable, Limits, PrepareError, ProducerLimits, Store},
    check,
    decl::Declarations,
    embed::Request,
    ir,
    lex::lex,
    library,
    mir::Program,
    parse::parse,
    token::{Magnitude, Span},
    value::{float::Float, BigInt, Closure, Packed, Reason, Record, Value},
    vm::{Fault, NativeRoute, Standalone},
};
pub use fipe_host::SourceProfile;
use std::{collections::BTreeMap, fmt, rc::Rc};

/// Why bytes do not decode, or a value does not cross the pipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The bytes end inside an item.
    Short,
    /// An encoded reply exceeds [`MAX_REPLY_BYTES`].
    TooLong(u64),
    /// A tag no item has.
    Tag(u64),
    /// Malformed text, numbers, graph references or excessive Value depth.
    Malformed,
    /// A closure or a witness the host would read, which only the
    /// program can.
    Opaque,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Short => f.write_str("the frame ends early"),
            Self::TooLong(length) => write!(f,
                "a reply of {length} bytes exceeds the {MAX_REPLY_BYTES} byte limit"),
            Self::Tag(tag) => write!(f, "no item has tag {tag}"),
            Self::Malformed => f.write_str("a malformed codec payload"),
            Self::Opaque => f.write_str(
                "a function or a witness cannot cross the host pipe",
            ),
        }
    }
}

impl std::error::Error for Error {}

/// Reject a program whose complete Host declaration set contains resources.
///
/// # Errors
/// Resource declarations are not supported by native execution, even when unused.
pub fn ensure_resource_free(program: &Program) -> Result<(), String> {
    if program.tables.borrow().has_resources {
        return Err(String::from(
            "native execution does not support resource declarations",
        ));
    }
    Ok(())
}

mod sealed {
    pub trait Input {}
    impl Input for fipe::mir::Program {}
    impl Input for fipe::vm::Standalone {}
    impl Input for fipe::admission::Executable {}
}

/// A backend can emit raw legacy MIR or a compiler-owned checked artifact.
pub trait NativeInput: sealed::Input {
    /// Borrow the program while its native transport proof is valid.
    ///
    /// # Errors
    /// A located transport refusal, or the legacy refusal for raw MIR.
    fn with_native_transport<T>(
        &self,
        emit: impl FnOnce(&Program) -> T,
    ) -> Result<T, String>;
}
impl NativeInput for Program {
    fn with_native_transport<T>(
        &self,
        emit: impl FnOnce(&Self) -> T,
    ) -> Result<T, String> {
        ensure_resource_free(self)?;
        Ok(emit(self))
    }
}
impl NativeInput for Standalone {
    fn with_native_transport<T>(
        &self,
        emit: impl FnOnce(&Program) -> T,
    ) -> Result<T, String> {
        let members = fipe_host::Host::data_members();
        if carried(self)
            && self.inspect(|program| data_members_only(program, members))
        {
            return Ok(self.inspect(emit));
        }
        self.for_native(members, emit).map_err(|(namespace, span)| {
            self.inspect(|program| {
                let tables = program.tables.borrow();
                let source = tables
                    .namespaces
                    .get(namespace)
                    .map_or("main", String::as_str);
                untransported(source, span)
            })
        })
    }
}
/// The join a [`fipe::admission::CheckedMachine`] installs for the code,
/// which the native std host admits and runs; see
/// [`Executable::for_native`]. Its refusal does not name the namespace,
/// as only the code's own tables do; [`Unit::compile_checked`] and
/// [`Envelope::compile_checked`] name it.
impl NativeInput for Executable {
    fn with_native_transport<T>(
        &self,
        emit: impl FnOnce(&Program) -> T,
    ) -> Result<T, String> {
        self.for_native(fipe_host::Host::data_members(), emit)
            .map_err(|(_, span)| untransported("its source", span))
    }
}

fn untransported(source: &str, span: Span) -> String {
    format!(
        "native execution cannot carry this program's values at {source} bytes {}..{}",
        span.start, span.end
    )
}

/// The transport check of `code`, the program's fingerprint, refused in
/// the words [`NativeInput`] for `standalone` gives: the same program
/// checked by `Standalone`, whose tables name the namespace. A refusal
/// it does not share is the code's own, at main.
fn transported(
    code: &Executable,
    standalone: impl FnOnce() -> Result<Standalone, String>,
) -> Result<u64, String> {
    let members = fipe_host::Host::data_members();
    code.for_native(members, fingerprint).map_err(|(_, span)| {
        standalone()
            .and_then(|standalone| standalone.with_native_transport(|_| ()))
            .err()
            .unwrap_or_else(|| untransported("main", span))
    })
}

/// Whether a checked program pays the full resource price natively: a
/// Carried route, whose resources sit only at closed positions.
#[must_use]
pub fn carried(program: &Standalone) -> bool {
    matches!(
        program.native_route(fipe_host::Host::data_members()),
        Ok(NativeRoute::Carried)
    )
}

/// Every reached Host declaration is one of `members` (`namespace.label`):
/// the legacy std host then answers only with data, never a resource.
fn data_members_only(program: &Program, members: &[&str]) -> bool {
    let tables = program.tables.borrow();
    tables.declarations.iter().all(|decl| {
        Some(decl.namespace) == tables.prelude_namespace
            || members.iter().any(|key| {
                key.rsplit_once('.')
                    == Some((
                        tables.namespaces[decl.namespace].as_str(),
                        decl.label.as_str(),
                    ))
            })
    })
}

/// The sources an executable carries and the fingerprint of the
/// program they compile to.
///
/// `sources` are `main` first, then the host's declarations,
/// `commands` before its modules; `files` the file modules `main` may
/// `use`, each by its stem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub sources: Vec<(String, String)>,
    pub files: Vec<(String, String)>,
    pub fingerprint: u64,
}

impl Unit {
    /// The unit of a main source under a host's declaration files,
    /// with the file modules it may `use`, and its program, the join
    /// startup runs.
    ///
    /// # Errors
    ///
    /// The diagnostics of a source that does not check, a native
    /// transport refusal, or unsupported resource declarations.
    pub fn new(
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
    ) -> Result<(Self, Program), String> {
        let mut unit = Self::from_sources(main, host, files);
        let program = unit.compile()?;
        unit.fingerprint = fingerprint(&program);
        Ok((unit, program))
    }

    fn from_sources(
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
    ) -> Self {
        let mut sources = vec![(String::from("main"), String::from(main))];
        sources.extend(host);
        Self {
            sources,
            files,
            fingerprint: 0,
        }
    }

    /// Check a source-owned program for native emission; the unit's
    /// fingerprint is the one of the join it emits.
    ///
    /// # Errors
    /// A source diagnostic or a located native transport refusal.
    pub fn new_checked(
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
    ) -> Result<(Self, Executable), String> {
        Self::new_in(main, host, files, None)
    }

    /// As [`Self::new_checked`], its check reusing and filling `store`,
    /// as startup reuses an executable's [`embedded`] entries.
    ///
    /// # Errors
    /// As [`Self::new_checked`].
    pub fn new_cached(
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
        store: &dyn Store,
    ) -> Result<(Self, Executable), String> {
        Self::new_in(main, host, files, Some(store))
    }

    fn new_in(
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
        store: Option<&dyn Store>,
    ) -> Result<(Self, Executable), String> {
        let mut unit = Self::from_sources(main, host, files);
        let (code, fingerprint) = unit.checked(store)?;
        unit.fingerprint = fingerprint;
        Ok((unit, code))
    }

    /// The source of a namespace: a host's, a file module's or the
    /// main's.
    #[must_use]
    pub fn source(&self, namespace: &str) -> Option<&str> {
        let mut all = self.sources.iter().chain(&self.files);
        let found = all.find(|(name, _)| name == namespace);
        found.map(|(_, text)| text.as_str())
    }

    /// The program of the sources, checked and joined as startup runs
    /// it, with tables of its own: the code's own tables are emptied
    /// when the code is dropped.
    ///
    /// # Errors
    ///
    /// The diagnostics of a source that does not check, unsupported
    /// resource declarations, or a native transport refusal.
    pub fn compile(&self) -> Result<Program, String> {
        ensure_resource_free(&self.standalone()?.into_program())?;
        self.compile_checked()?.with_native_transport(|program| {
            let tables = program.tables.borrow().clone();
            Program {
                tables: Rc::new(std::cell::RefCell::new(tables)),
                ..program.clone()
            }
        })
    }

    /// Reconstruct a native artifact and verify transport before startup effects.
    ///
    /// # Errors
    /// A source diagnostic or a located native transport refusal.
    pub fn compile_checked(&self) -> Result<Executable, String> {
        self.checked(None).map(|(code, _)| code)
    }

    /// The checked code, reusing `store`'s entries when there is one, and
    /// the fingerprint of the join it emits.
    fn checked(
        &self,
        store: Option<&dyn Store>,
    ) -> Result<(Executable, u64), String> {
        let (declarations, main) = self.declarations()?;
        let (files, options) = (self.files.clone(), check::Options::default());
        let (interface, limits) =
            (Limits::default(), ProducerLimits::default());
        let report = match store {
            Some(store) => Executable::check_script_cached(
                main,
                "",
                files,
                &declarations,
                options,
                interface,
                limits,
                store,
            ),
            None => Executable::check_script(
                main,
                "",
                files,
                &declarations,
                options,
                interface,
                limits,
            ),
        };
        let code = executable(report)?;
        let fingerprint = transported(&code, || self.standalone())?;
        Ok((code, fingerprint))
    }

    /// The same sources checked by `Standalone`, as a VM runs them: the
    /// program in source order, not the join.
    ///
    /// # Errors
    /// A source diagnostic.
    pub fn standalone(&self) -> Result<Standalone, String> {
        let (declarations, main) = self.declarations()?;
        let module = parsed("main", main)?;
        let files = parsed_files(&self.files)?;
        Standalone::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
            None,
        )
        .map_err(|errors| format!("main: {errors:?}"))
    }

    fn declarations(&self) -> Result<(Declarations, &str), String> {
        let mut declarations = Declarations::new();
        let mut main = "";
        for (name, text) in &self.sources {
            let declared = match name.as_str() {
                "main" => {
                    main = text;
                    Ok(())
                }
                "commands" => declarations.commands(text),
                _ => declarations.module(name, text),
            };
            declared.map_err(|errors| format!("{name}: {errors:?}"))?;
        }
        Ok((declarations, main))
    }

    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        number(&mut out, self.fingerprint);
        for list in [&self.sources, &self.files] {
            number(&mut out, list.len() as u64);
            for (name, text) in list {
                bytes(&mut out, name.as_bytes());
                bytes(&mut out, text.as_bytes());
            }
        }
        out
    }

    /// # Errors
    ///
    /// Bytes that are not a unit.
    pub fn decode(input: &[u8]) -> Result<Self, Error> {
        let mut input = Reader(input);
        let fingerprint = input.number()?;
        let mut list = || {
            (0..input.number()?)
                .map(|_| Ok((input.text()?, input.text()?)))
                .collect::<Result<_, Error>>()
        };
        let sources = list()?;
        let files = list()?;
        Ok(Self {
            sources,
            files,
            fingerprint,
        })
    }
}

/// The code of a checked script, or its diagnostics as `main: ...`.
fn executable(
    report: Result<
        fipe::admission::CheckedReport,
        fipe::admission::PrepareError,
    >,
) -> Result<Executable, String> {
    let report = report.map_err(|error| format!("main: {error:?}"))?;
    if !report.diagnostics().is_empty() {
        return Err(format!("main: {:?}", report.diagnostics()));
    }
    report
        .into_executable()
        .ok_or_else(|| String::from("main: no executable"))
}

fn parsed(name: &str, text: &str) -> Result<fipe::ast::Module, String> {
    parse(lex(text)).map_err(|errors| format!("{name}: {errors:?}"))
}

fn parsed_files(
    files: &[(String, String)],
) -> Result<Vec<(String, fipe::ast::Module)>, String> {
    files
        .iter()
        .map(|(stem, text)| Ok((stem.clone(), parsed(stem, text)?)))
        .collect()
}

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
    fn seal(&self, program: u64) -> u64 {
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
    fn checked(
        &self,
        store: Option<&dyn Store>,
    ) -> Result<(Executable, u64), String> {
        let (files, options) = (self.files.clone(), check::Options::default());
        let (interface, limits) =
            (Limits::default(), ProducerLimits::default());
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
pub struct Embedded<'a>(BTreeMap<&'a str, &'a [u8]>);

impl Store for Embedded<'_> {
    fn get(&self, name: &str) -> Option<Vec<u8>> {
        self.0.get(name).map(|bytes| bytes.to_vec())
    }
    fn put(&self, _: &str, _: &[u8]) {}
}

/// The bytes an executable carries with cache entries.
///
/// They are `inner`, a unit's or an envelope's encoding, after
/// [`ENTRIES_MAGIC`], then the entries `recorded` holds and the one of
/// the interface `profile`'s std host binds, by name. Startup reuses
/// them where its own check would compute the same entries, and checks
/// cold where it would not.
#[must_use]
pub fn embedded(
    inner: &[u8],
    profile: SourceProfile,
    recorded: Recorded,
) -> Vec<u8> {
    // Checked for the entry it puts.
    drop(profile.interface(Some(&recorded)));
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
fn entries(bytes: &[u8]) -> Result<(&[u8], Option<Embedded<'_>>), Error> {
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
/// It is the checked code; the join that code emits, which the
/// generated code was lowered from; the profile whose host runs it; the
/// source of each namespace a Fault may name; and the cache entries
/// the executable carries, which bound its host's interface.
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

/// The fingerprint of a program: FNV-1a over its bodies' `Debug`, so a
/// change of the compiler or of a source changes it.
#[must_use]
pub fn fingerprint(program: &Program) -> u64 {
    fnv(format!(
        "{:?}{:?}{:?}",
        program.bodies, program.receiver_adapters, program.receiver_contexts
    )
    .as_bytes())
}

/// FNV-1a, 64 bits.
#[must_use]
pub fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The value a function in a main line or a result decodes to: a
/// closure of no body, which only shows, as `<function>`.
#[must_use]
pub fn function() -> Value {
    Value::Function(Rc::new(Closure {
        body: usize::MAX,
        captures: Vec::new(),
        meanings: Vec::new(),
        filled: Vec::new(),
        guards: Vec::new(),
    }))
}

/// A frame the program writes on fd 3.
#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// A host call, with the main lines kept so far; a reply follows
    /// on fd 4.
    Call {
        request: Request,
        lines: Vec<(usize, Value)>,
    },
    /// The run ended: its result, every main line kept, and the units
    /// it charged.
    Done {
        result: Result<Value, Fault>,
        lines: Vec<(usize, Value)>,
        charged: u64,
    },
}

/// Borrowed traversal: shared immutable allocations are expanded once.
/// The private visit count makes the unique-edge work bound testable.
fn carrier_scan<'a>(
    roots: impl IntoIterator<Item = &'a Value>,
) -> (bool, usize) {
    let mut pending: Vec<_> = roots.into_iter().collect();
    let mut seen = std::collections::HashSet::new();
    let mut visited = 0;
    while let Some(value) = pending.pop() {
        visited += 1;
        if matches!(value, Value::Resource(_)) {
            return (true, visited);
        }
        let identity = match value {
            Value::Seq(parts) => {
                Some((0, Rc::as_ptr(parts).cast::<()>() as usize))
            }
            Value::Tuple(parts) => {
                Some((1, Rc::as_ptr(parts).cast::<()>() as usize))
            }
            Value::Record(record) => {
                Some((2, Rc::as_ptr(record).cast::<()>() as usize))
            }
            Value::Packed(packed) => {
                Some((3, Rc::as_ptr(packed).cast::<()>() as usize))
            }
            Value::Function(closure) => {
                Some((4, Rc::as_ptr(closure).cast::<()>() as usize))
            }
            _ => None,
        };
        if identity.is_some_and(|identity| !seen.insert(identity)) {
            continue;
        }
        match value {
            Value::Seq(parts) | Value::Tuple(parts) => {
                pending.extend(parts.iter());
            }
            Value::Record(record) => pending.extend(&record.fields),
            Value::Packed(packed) => pending.push(packed.value()),
            Value::Function(closure) => {
                pending.extend(closure.captures.iter().chain(&closure.filled));
            }
            _ => {}
        }
    }
    (false, visited)
}

fn frame_contains_resource(frame: &Frame) -> bool {
    match frame {
        Frame::Call { request, lines } => {
            let Request::Call {
                arguments,
                environment,
                ..
            } = request
            else {
                unreachable!("a program asks only for host calls")
            };
            carrier_scan(
                arguments
                    .iter()
                    .chain(environment.iter().map(|(_, value)| value))
                    .chain(lines.iter().map(|(_, value)| value)),
            )
            .0
        }
        Frame::Done { result, lines, .. } => {
            carrier_scan(
                result.iter().chain(lines.iter().map(|(_, value)| value)),
            )
            .0
        }
    }
}

impl Frame {
    /// The frame's payload, without its length.
    ///
    /// # Errors
    ///
    /// [`Error::Opaque`] for a witness in it, or a function in a
    /// request.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if frame_contains_resource(self) {
            return Err(Error::Opaque);
        }
        let mut out = Vec::new();
        let mut writer = ValueWriter::new(&mut out);
        match self {
            Self::Call { request, lines } => {
                let Request::Call {
                    declaration,
                    arguments,
                    environment,
                } = request
                else {
                    unreachable!("a program asks only for host calls")
                };
                number(writer.out, 0);
                number(writer.out, *declaration as u64);
                writer.values(arguments, false)?;
                writer.keyed(environment, false)?;
                writer.keyed(lines, true)?;
            }
            Self::Done {
                result,
                lines,
                charged,
            } => {
                number(writer.out, 1);
                match result {
                    Ok(value) => {
                        number(writer.out, 0);
                        writer.value(value, true)?;
                    }
                    Err(fault) => {
                        number(writer.out, 1);
                        fault_into(writer.out, fault);
                    }
                }
                writer.keyed(lines, true)?;
                number(writer.out, *charged);
            }
        }
        Ok(out)
    }

    /// # Errors
    ///
    /// A payload that is not a frame.
    pub fn decode(input: &[u8]) -> Result<Self, Error> {
        let mut raw = Reader(input);
        let mut input = ValueReader::new(&mut raw);
        match input.input.number()? {
            0 => Ok(Self::Call {
                request: Request::Call {
                    declaration: input.input.index()?,
                    arguments: input.values(false)?,
                    environment: input.keyed(false)?,
                },
                lines: input.keyed(true)?,
            }),
            1 => {
                let result = match input.input.number()? {
                    0 => Ok(input.value(true)?),
                    1 => Err(input.input.fault()?),
                    tag => return Err(Error::Tag(tag)),
                };
                Ok(Self::Done {
                    result,
                    lines: input.keyed(true)?,
                    charged: input.input.number()?,
                })
            }
            tag => Err(Error::Tag(tag)),
        }
    }
}

/// Maximum encoded Host reply payload, excluding its eight-byte length prefix.
pub const MAX_REPLY_BYTES: u64 = 64 * 1024 * 1024;

/// A reply's payload: the value, or the failure's message.
///
/// # Errors
///
/// [`Error::Opaque`] for a function or a witness in the value, or
/// [`Error::TooLong`] if the encoded reply exceeds [`MAX_REPLY_BYTES`].
pub fn encode_reply(reply: &Result<Value, String>) -> Result<Vec<u8>, Error> {
    if carrier_scan(reply.iter()).0 {
        return Err(Error::Opaque);
    }
    let mut out = Vec::new();
    match reply {
        Ok(value) => {
            number(&mut out, 0);
            value_into(&mut out, value, false)?;
        }
        Err(message) => {
            number(&mut out, 1);
            bytes(&mut out, message.as_bytes());
        }
    }
    let length = u64::try_from(out.len()).unwrap_or(u64::MAX);
    if length > MAX_REPLY_BYTES {
        return Err(Error::TooLong(length));
    }
    Ok(out)
}

/// # Errors
///
/// A payload that is not a reply.
pub fn decode_reply(input: &[u8]) -> Result<Result<Value, String>, Error> {
    let mut raw = Reader(input);
    let mut input = ValueReader::new(&mut raw);
    match input.input.number()? {
        0 => Ok(Ok(input.value(false)?)),
        1 => Ok(Err(input.input.text()?)),
        tag => Err(Error::Tag(tag)),
    }
}

fn number(out: &mut Vec<u8>, value: u64) {
    out.extend(value.to_le_bytes());
}

fn bytes(out: &mut Vec<u8>, value: &[u8]) {
    number(out, value.len() as u64);
    out.extend(value);
}

// Value containers are bounded independently of their descriptive Type roots.
const MAX_VALUE_DEPTH: usize = 256;
const VALUE_REFERENCE: u64 = 12;
type Allocation = (u8, usize);

#[derive(Clone, Copy)]
struct ValueProperties {
    height: usize,
    opaque_safe: bool,
}
impl ValueProperties {
    fn allowed(self, depth: usize, shown: bool) -> Result<(), Error> {
        if depth
            .checked_add(self.height)
            .is_none_or(|n| n > MAX_VALUE_DEPTH)
        {
            return Err(Error::Malformed);
        }
        if !shown && !self.opaque_safe {
            return Err(Error::Opaque);
        }
        Ok(())
    }
}
fn container_properties(
    parts: impl IntoIterator<Item = ValueProperties>,
) -> Result<ValueProperties, Error> {
    let mut height = 0;
    let mut opaque_safe = true;
    for part in parts {
        height = height.max(part.height);
        opaque_safe &= part.opaque_safe;
    }
    height += 1;
    if height > MAX_VALUE_DEPTH {
        return Err(Error::Malformed);
    }
    Ok(ValueProperties {
        height,
        opaque_safe,
    })
}
fn value_allocation(value: &Value) -> Option<Allocation> {
    match value {
        Value::Seq(p) => Some((0, Rc::as_ptr(p) as usize)),
        Value::Tuple(p) => Some((1, Rc::as_ptr(p) as usize)),
        Value::Record(p) => Some((2, Rc::as_ptr(p) as usize)),
        Value::Packed(p) => Some((3, Rc::as_ptr(p) as usize)),
        _ => None,
    }
}
enum WrittenValue {
    Visiting,
    Complete {
        index: usize,
        properties: ValueProperties,
    },
}
struct ValueWriter<'a> {
    out: &'a mut Vec<u8>,
    memo: BTreeMap<Allocation, WrittenValue>,
    completed: usize,
}
impl<'a> ValueWriter<'a> {
    const fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            memo: BTreeMap::new(),
            completed: 0,
        }
    }
    fn values(&mut self, values: &[Value], shown: bool) -> Result<(), Error> {
        number(self.out, values.len() as u64);
        for value in values {
            self.value(value, shown)?;
        }
        Ok(())
    }
    fn keyed(
        &mut self,
        values: &[(usize, Value)],
        shown: bool,
    ) -> Result<(), Error> {
        number(self.out, values.len() as u64);
        for (key, value) in values {
            number(self.out, *key as u64);
            self.value(value, shown)?;
        }
        Ok(())
    }
    fn scalar(
        &mut self,
        value: &Value,
        shown: bool,
    ) -> Result<ValueProperties, Error> {
        let opaque_safe = match value {
            Value::Unit => {
                number(self.out, 0);
                true
            }
            Value::Int(int) => {
                number(self.out, 1);
                self.out.extend(int.to_le_bytes());
                true
            }
            Value::Big(big) => {
                number(self.out, 2);
                number(self.out, u64::from(big.negative));
                bytes(self.out, big.magnitude.to_string().as_bytes());
                true
            }
            Value::F32(float) => {
                Float::F32(*float).finite().map_err(|_| Error::Malformed)?;
                number(self.out, 3);
                number(self.out, u64::from(float.to_bits()));
                true
            }
            Value::F64(float) => {
                Float::F64(*float).finite().map_err(|_| Error::Malformed)?;
                number(self.out, 4);
                number(self.out, float.to_bits());
                true
            }
            Value::Text(text) => {
                number(self.out, 5);
                bytes(self.out, text.as_bytes());
                true
            }
            Value::Function(_) if shown => {
                number(self.out, 10);
                false
            }
            Value::Resource(_) | Value::Function(_) | Value::Meaning(_) => {
                return Err(Error::Opaque)
            }
            _ => unreachable!("noncontainer value"),
        };
        Ok(ValueProperties {
            height: 0,
            opaque_safe,
        })
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn value(&mut self, value: &Value, shown: bool) -> Result<(), Error> {
        enum Job<'a> {
            Read(&'a Value, usize),
            Finish(Allocation, usize),
        }
        let mut jobs = vec![Job::Read(value, 0)];
        let mut done: Vec<ValueProperties> = Vec::new();
        while let Some(job) = jobs.pop() {
            match job {
                Job::Finish(identity, count) => {
                    let start = done
                        .len()
                        .checked_sub(count)
                        .ok_or(Error::Malformed)?;
                    let properties =
                        container_properties(done[start..].iter().copied())?;
                    done.truncate(start);
                    let index = self.completed;
                    self.completed = self
                        .completed
                        .checked_add(1)
                        .ok_or(Error::Malformed)?;
                    self.memo.insert(
                        identity,
                        WrittenValue::Complete { index, properties },
                    );
                    done.push(properties);
                }
                Job::Read(value, depth) => {
                    if depth > MAX_VALUE_DEPTH {
                        return Err(Error::Malformed);
                    }
                    if let Some(identity) = value_allocation(value) {
                        if let Some(known) = self.memo.get(&identity) {
                            let WrittenValue::Complete { index, properties } =
                                known
                            else {
                                return Err(Error::Malformed);
                            };
                            properties.allowed(depth, shown)?;
                            number(self.out, VALUE_REFERENCE);
                            number(self.out, *index as u64);
                            done.push(*properties);
                            continue;
                        }
                        if depth == MAX_VALUE_DEPTH {
                            return Err(Error::Malformed);
                        }
                        self.memo.insert(identity, WrittenValue::Visiting);
                        let children: &[Value] = match value {
                            Value::Seq(parts) | Value::Tuple(parts) => {
                                number(
                                    self.out,
                                    if matches!(value, Value::Seq(_)) {
                                        6
                                    } else {
                                        7
                                    },
                                );
                                number(self.out, parts.len() as u64);
                                parts
                            }
                            Value::Record(record) => {
                                number(self.out, 8);
                                number(self.out, record.meaning as u64);
                                number(self.out, record.constructor as u64);
                                number(self.out, record.fields.len() as u64);
                                &record.fields
                            }
                            Value::Packed(packed) => {
                                number(self.out, 11);
                                type_into(self.out, packed.source_type());
                                type_into(self.out, packed.target_type());
                                std::slice::from_ref(packed.value())
                            }
                            _ => unreachable!("container identity"),
                        };
                        jobs.push(Job::Finish(identity, children.len()));
                        jobs.extend(
                            children
                                .iter()
                                .rev()
                                .map(|child| Job::Read(child, depth + 1)),
                        );
                    } else {
                        done.push(self.scalar(value, shown)?);
                    }
                }
            }
        }
        debug_assert_eq!(done.len(), 1);
        Ok(())
    }
}

/// A standalone value starts a fresh message memo.
fn value_into(
    out: &mut Vec<u8>,
    value: &Value,
    shown: bool,
) -> Result<(), Error> {
    ValueWriter::new(out).value(value, shown)
}

#[derive(Clone)]
struct ReadValue {
    value: Value,
    properties: ValueProperties,
}
enum ValueShape {
    Seq,
    Tuple,
    Record(usize, usize),
    Packed(TypeForest),
}
struct ValueReader<'r, 'a> {
    input: &'r mut Reader<'a>,
    memo: Vec<ReadValue>,
}
impl<'r, 'a> ValueReader<'r, 'a> {
    const fn new(input: &'r mut Reader<'a>) -> Self {
        Self {
            input,
            memo: Vec::new(),
        }
    }
    fn count(&mut self, minimum: usize) -> Result<usize, Error> {
        let count = self.input.index()?;
        if count > self.input.0.len() / minimum {
            return Err(Error::Short);
        }
        Ok(count)
    }
    fn values(&mut self, shown: bool) -> Result<Vec<Value>, Error> {
        let count = self.count(8)?;
        let mut values = Vec::new();
        for _ in 0..count {
            values.push(self.value(shown)?);
        }
        Ok(values)
    }
    fn keyed(&mut self, shown: bool) -> Result<Vec<(usize, Value)>, Error> {
        let count = self.count(16)?;
        let mut values = Vec::new();
        for _ in 0..count {
            values.push((self.input.index()?, self.value(shown)?));
        }
        Ok(values)
    }
    fn finish(
        &mut self,
        shape: ValueShape,
        count: usize,
        done: &mut Vec<ReadValue>,
    ) -> Result<(), Error> {
        let start = done.len().checked_sub(count).ok_or(Error::Malformed)?;
        let parts = done.split_off(start);
        let properties =
            container_properties(parts.iter().map(|p| p.properties))?;
        let mut values: Vec<_> = parts.into_iter().map(|p| p.value).collect();
        let value = match shape {
            ValueShape::Seq => Value::seq(values),
            ValueShape::Tuple => Value::Tuple(Rc::new(values)),
            ValueShape::Record(meaning, constructor) => {
                Value::Record(Rc::new(Record {
                    meaning,
                    constructor,
                    fields: values,
                }))
            }
            ValueShape::Packed(mut roots) => {
                let target = roots.0.pop().expect("target");
                let source = roots.0.pop().expect("source");
                Value::Packed(Rc::new(
                    Packed::from_data(
                        source,
                        target,
                        &values.pop().expect("payload"),
                    )
                    .ok_or(Error::Opaque)?,
                ))
            }
        };
        let entry = ReadValue { value, properties };
        self.memo.push(entry.clone());
        done.push(entry);
        Ok(())
    }

    fn scalar(&mut self, tag: u64, shown: bool) -> Result<ReadValue, Error> {
        let value = match tag {
            0 => Value::Unit,
            1 => Value::Int(self.input.number()?.cast_signed()),
            2 => {
                let negative = self.input.number()? != 0;
                let magnitude = Magnitude::parse(&self.input.text()?, 10)
                    .ok_or(Error::Malformed)?;
                Value::Big(Rc::new(BigInt {
                    negative,
                    magnitude,
                }))
            }
            3 => Float::F32(f32::from_bits(
                u32::try_from(self.input.number()?)
                    .map_err(|_| Error::Malformed)?,
            ))
            .finite()
            .map_err(|_| Error::Malformed)?,
            4 => Float::F64(f64::from_bits(self.input.number()?))
                .finite()
                .map_err(|_| Error::Malformed)?,
            5 => Value::text(&self.input.text()?),
            10 if shown => function(),
            _ => return Err(Error::Tag(tag)),
        };
        Ok(ReadValue {
            value,
            properties: ValueProperties {
                height: 0,
                opaque_safe: tag != 10,
            },
        })
    }

    fn value(&mut self, shown: bool) -> Result<Value, Error> {
        enum Job {
            Read(usize),
            Finish(ValueShape, usize),
        }
        let mut jobs = vec![Job::Read(0)];
        let mut reads = 1_usize;
        let mut done: Vec<ReadValue> = Vec::new();
        while let Some(job) = jobs.pop() {
            match job {
                Job::Finish(shape, count) => {
                    self.finish(shape, count, &mut done)?;
                }
                Job::Read(depth) => {
                    reads -= 1;
                    if depth > MAX_VALUE_DEPTH {
                        return Err(Error::Malformed);
                    }
                    let tag = self.input.number()?;
                    if matches!(tag, 6 | 7 | 8 | 11) && depth == MAX_VALUE_DEPTH
                    {
                        return Err(Error::Malformed);
                    }
                    if tag == VALUE_REFERENCE {
                        let index = self.input.index()?;
                        let entry =
                            self.memo.get(index).ok_or(Error::Malformed)?;
                        entry.properties.allowed(depth, shown)?;
                        done.push(entry.clone());
                        continue;
                    }
                    let (shape, count) = match tag {
                        6 | 7 => (
                            if tag == 6 {
                                ValueShape::Seq
                            } else {
                                ValueShape::Tuple
                            },
                            self.count(8)?,
                        ),
                        8 => {
                            let meaning = self.input.index()?;
                            let constructor = self.input.index()?;
                            (
                                ValueShape::Record(meaning, constructor),
                                self.count(8)?,
                            )
                        }
                        11 => {
                            let mut roots =
                                TypeForest(vec![self.input.type_root()?]);
                            roots.0.push(self.input.type_root()?);
                            (ValueShape::Packed(roots), 1)
                        }
                        _ => {
                            done.push(self.scalar(tag, shown)?);
                            continue;
                        }
                    };
                    reads = reads.checked_add(count).ok_or(Error::Malformed)?;
                    if reads > self.input.0.len() / 8 {
                        return Err(Error::Short);
                    }
                    jobs.push(Job::Finish(shape, count));
                    jobs.extend((0..count).map(|_| Job::Read(depth + 1)));
                }
            }
        }
        let result = done.pop().ok_or(Error::Malformed)?;
        debug_assert!(done.is_empty());
        Ok(result.value)
    }
}

fn type_into(out: &mut Vec<u8>, ty: &ir::Type) {
    let mut work = vec![ty];
    while let Some(ty) = work.pop() {
        match ty {
            ir::Type::Unit => number(out, 0),
            ir::Type::Parameter(i) => {
                number(out, 1);
                number(out, *i as u64);
            }
            ir::Type::Session(i) => {
                number(out, 2);
                number(out, *i as u64);
            }
            ir::Type::Number(n) => {
                number(out, 3);
                bytes(out, n.to_string().as_bytes());
            }
            ir::Type::Meaning { index, arguments } => {
                number(out, 4);
                number(out, *index as u64);
                number(out, arguments.len() as u64);
                work.extend(arguments.iter().rev());
            }
            ir::Type::Tuple(p)
            | ir::Type::Packed(p)
            | ir::Type::All(p)
            | ir::Type::Sum(p) => {
                number(
                    out,
                    match ty {
                        ir::Type::Tuple(_) => 5,
                        ir::Type::Packed(_) => 8,
                        ir::Type::All(_) => 9,
                        _ => 11,
                    },
                );
                number(out, p.len() as u64);
                work.extend(p.iter().rev());
            }
            ir::Type::Array { element, length } => {
                number(out, 6);
                work.push(length);
                work.push(element);
            }
            ir::Type::Function { parameter, result } => {
                number(out, 7);
                work.push(result);
                work.push(parameter);
            }
            ir::Type::Not(inner) => {
                number(out, 10);
                work.push(inner);
            }
        }
    }
}

// Partial decode/copy roots have the same iterative last-owner behavior as Meaning.
#[derive(Default)]
struct TypeForest(Vec<ir::Type>);
impl Drop for TypeForest {
    fn drop(&mut self) {
        while let Some(ty) = self.0.pop() {
            match ty {
                ir::Type::Meaning { arguments, .. }
                | ir::Type::Tuple(arguments)
                | ir::Type::Packed(arguments)
                | ir::Type::All(arguments)
                | ir::Type::Sum(arguments) => self.0.extend(arguments),
                ir::Type::Array { element, length } => {
                    self.0.push(*element);
                    self.0.push(*length);
                }
                ir::Type::Function { parameter, result } => {
                    self.0.push(*parameter);
                    self.0.push(*result);
                }
                ir::Type::Not(inner) => self.0.push(*inner),
                ir::Type::Unit
                | ir::Type::Parameter(_)
                | ir::Type::Session(_)
                | ir::Type::Number(_) => {}
            }
        }
    }
}
#[derive(Clone, Copy)]
enum TypeShape {
    Meaning(usize),
    Tuple,
    Array,
    Function,
    Packed,
    All,
    Not,
    Sum,
}
fn finish_type(shape: TypeShape, n: usize, done: &mut TypeForest) {
    let mut p = TypeForest(done.0.split_off(done.0.len() - n));
    let ty = match shape {
        TypeShape::Meaning(index) => ir::Type::Meaning {
            index,
            arguments: std::mem::take(&mut p.0),
        },
        TypeShape::Tuple => ir::Type::Tuple(std::mem::take(&mut p.0)),
        TypeShape::Packed => ir::Type::Packed(std::mem::take(&mut p.0)),
        TypeShape::All => ir::Type::All(std::mem::take(&mut p.0)),
        TypeShape::Sum => ir::Type::Sum(std::mem::take(&mut p.0)),
        TypeShape::Array => {
            let length = Box::new(p.0.pop().unwrap());
            let element = Box::new(p.0.pop().unwrap());
            ir::Type::Array { element, length }
        }
        TypeShape::Function => {
            let result = Box::new(p.0.pop().unwrap());
            let parameter = Box::new(p.0.pop().unwrap());
            ir::Type::Function { parameter, result }
        }
        TypeShape::Not => ir::Type::Not(Box::new(p.0.pop().unwrap())),
    };
    done.0.push(ty);
}

fn fault_into(out: &mut Vec<u8>, fault: &Fault) {
    number(out, fault.span.start as u64);
    number(out, fault.span.end as u64);
    number(out, fault.namespace as u64);
    let text = |out: &mut Vec<u8>, tag, message: &str| {
        number(out, tag);
        bytes(out, message.as_bytes());
    };
    match &fault.reason {
        Reason::Budget => number(out, 0),
        Reason::DivideByZero => number(out, 1),
        Reason::NotFinite => number(out, 2),
        Reason::NotExact { value, target } => {
            text(out, 3, value);
            bytes(out, target.as_bytes());
        }
        Reason::Failed { entry, value } => {
            text(out, 4, value);
            number(out, *entry as u64);
        }
        Reason::Cast => number(out, 5),
        Reason::Unreachable => number(out, 6),
        Reason::Host(message) => text(out, 7, message),
        Reason::Message(message) => text(out, 8, message),
    }
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    const fn take(&mut self, count: usize) -> Result<&[u8], Error> {
        if self.0.len() < count {
            return Err(Error::Short);
        }
        let (taken, rest) = self.0.split_at(count);
        self.0 = rest;
        Ok(taken)
    }

    fn number(&mut self) -> Result<u64, Error> {
        let taken = self.take(8)?.try_into().expect("eight bytes");
        Ok(u64::from_le_bytes(taken))
    }

    fn index(&mut self) -> Result<usize, Error> {
        usize::try_from(self.number()?).map_err(|_| Error::Malformed)
    }

    fn text(&mut self) -> Result<String, Error> {
        let count = self.index()?;
        let taken = self.take(count)?.to_vec();
        String::from_utf8(taken).map_err(|_| Error::Malformed)
    }

    /// A count, then that many items of at least `minimum` bytes each;
    /// a count the bytes left cannot hold is refused before anything
    /// is allocated.
    fn list<T>(
        &mut self,
        minimum: usize,
        mut item: impl FnMut(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let count = self.index()?;
        if count > self.0.len() / minimum {
            return Err(Error::Short);
        }
        (0..count).map(|_| item(self)).collect()
    }

    #[cfg(test)]
    fn value(&mut self, shown: bool) -> Result<Value, Error> {
        ValueReader::new(self).value(shown)
    }

    fn type_root(&mut self) -> Result<ir::Type, Error> {
        enum Job {
            Read,
            Finish(TypeShape, usize),
        }
        let mut work = vec![Job::Read];
        let mut reads = 1_usize;
        let mut done = TypeForest::default();
        while let Some(job) = work.pop() {
            match job {
                Job::Finish(shape, n) => finish_type(shape, n, &mut done),
                Job::Read => {
                    reads -= 1;
                    let (shape, n) = match self.number()? {
                        0 => {
                            done.0.push(ir::Type::Unit);
                            continue;
                        }
                        1 => {
                            done.0.push(ir::Type::Parameter(self.index()?));
                            continue;
                        }
                        2 => {
                            done.0.push(ir::Type::Session(self.index()?));
                            continue;
                        }
                        3 => {
                            let n = Magnitude::parse(&self.text()?, 10)
                                .ok_or(Error::Malformed)?;
                            done.0.push(ir::Type::Number(n));
                            continue;
                        }
                        4 => {
                            let i = self.index()?;
                            (TypeShape::Meaning(i), self.index()?)
                        }
                        5 => (TypeShape::Tuple, self.index()?),
                        6 => (TypeShape::Array, 2),
                        7 => (TypeShape::Function, 2),
                        8 => (TypeShape::Packed, self.index()?),
                        9 => (TypeShape::All, self.index()?),
                        10 => (TypeShape::Not, 1),
                        11 => (TypeShape::Sum, self.index()?),
                        tag => return Err(Error::Tag(tag)),
                    };
                    // Each outstanding child needs at least one tag; include siblings.
                    reads = reads
                        .checked_add(n)
                        .filter(|total| *total <= self.0.len() / 8)
                        .ok_or(Error::Short)?;
                    work.push(Job::Finish(shape, n));
                    work.extend((0..n).map(|_| Job::Read));
                }
            }
        }
        Ok(done.0.pop().expect("decoded root"))
    }

    fn fault(&mut self) -> Result<Fault, Error> {
        let span = Span {
            start: self.index()?,
            end: self.index()?,
        };
        let namespace = self.index()?;
        let reason = match self.number()? {
            0 => Reason::Budget,
            1 => Reason::DivideByZero,
            2 => Reason::NotFinite,
            3 => Reason::NotExact {
                value: self.text()?,
                target: self.text()?,
            },
            4 => {
                let value = self.text()?;
                Reason::Failed {
                    entry: self.index()?,
                    value,
                }
            }
            5 => Reason::Cast,
            6 => Reason::Unreachable,
            7 => Reason::Host(self.text()?),
            8 => Reason::Message(self.text()?),
            tag => return Err(Error::Tag(tag)),
        };
        Ok(Fault {
            span,
            namespace,
            reason,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoded_reply_limit_accepts_true_boundary_and_refuses_larger_payloads() {
        let maximum = usize::try_from(MAX_REPLY_BYTES).unwrap();
        for size in [maximum - 25, maximum - 24, maximum - 23] {
            let reply = Ok(Value::Text(Rc::new("x".repeat(size))));
            let encoded = encode_reply(&reply);
            if size + 24 > maximum {
                assert_eq!(encoded, Err(Error::TooLong(MAX_REPLY_BYTES + 1)));
            } else {
                let encoded = encoded.unwrap();
                assert_eq!(encoded.len(), size + 24);
                assert_eq!(decode_reply(&encoded).unwrap(), reply);
            }
        }
    }

    #[test]
    fn resource_value_boundary_memo_counts_stored_edges_without_owned_copies() {
        let mut shared = Value::Tuple(Rc::new(vec![Value::Int(7)]));
        for _ in 0..12 {
            shared = Value::Tuple(Rc::new(vec![shared.clone(), shared]));
        }
        let (found, visits) = carrier_scan([&shared]);
        assert!(!found);
        assert!(visits <= 32, "shared graph revisited {visits} nodes");
        let Value::Tuple(parts) = &shared else {
            unreachable!()
        };
        let owners = Rc::strong_count(parts);
        assert!(!carrier_scan([&shared, &shared]).0);
        assert_eq!(Rc::strong_count(parts), owners);
        let mut declarations = Declarations::new();
        declarations
            .module("csv", "pub type resource Table\npub get: Table")
            .unwrap();
        let module = parse(lex("use csv\nf = _ => csv.get")).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let ty = fipe::value::resource::ResourceType::registered(
            &unit.tables(),
            "csv",
            "Table",
        )
        .unwrap();
        let resource = fipe::value::resource::ResourceDomain::new()
            .issue(&ty, Rc::from(&b"memo-private-entry"[..]));
        let hidden = Value::Function(Rc::new(Closure {
            body: usize::MAX,
            captures: vec![resource],
            meanings: vec![],
            filled: vec![shared],
            guards: vec![],
        }));
        let aliases =
            Value::Tuple(Rc::new(vec![hidden.clone(), hidden.clone()]));
        assert_eq!(encode_reply(&Ok(aliases.clone())), Err(Error::Opaque));
        assert_eq!(
            Frame::Done {
                result: Ok(aliases.clone()),
                lines: vec![(0, aliases)],
                charged: 0
            }
            .encode(),
            Err(Error::Opaque)
        );
        let (found, visits) = carrier_scan([&hidden]);
        assert!(found);
        assert!(visits <= 36);
        assert_eq!(
            Frame::Done {
                result: Ok(Value::Unit),
                lines: vec![(0, hidden)],
                charged: 0
            }
            .encode(),
            Err(Error::Opaque)
        );
    }
}

#[cfg(test)]
mod packed_type_wire {
    use super::*;

    #[test]
    fn every_type_form_round_trips_without_tables_or_evidence() {
        let source = ir::Type::Tuple(vec![
            ir::Type::Unit,
            ir::Type::Parameter(3),
            ir::Type::Session(4),
            ir::Type::Number(Magnitude::parse("19", 10).unwrap()),
            ir::Type::Meaning {
                index: 5,
                arguments: vec![ir::Type::Unit],
            },
            ir::Type::Array {
                element: Box::new(ir::Type::Parameter(2)),
                length: Box::new(ir::Type::Number(
                    Magnitude::parse("0", 10).unwrap(),
                )),
            },
            ir::Type::Function {
                parameter: Box::new(ir::Type::Unit),
                result: Box::new(ir::Type::Session(1)),
            },
            ir::Type::Packed(vec![ir::Type::Unit]),
            ir::Type::All(vec![ir::Type::Unit]),
            ir::Type::Not(Box::new(ir::Type::Unit)),
            ir::Type::Sum(vec![ir::Type::Unit]),
        ]);
        let value = Value::Packed(Rc::new(
            Packed::from_data(source, ir::Type::Parameter(9), &Value::Int(7))
                .unwrap(),
        ));
        let mut encoded = Vec::new();
        value_into(&mut encoded, &value, false).unwrap();
        assert_eq!(&encoded[..8], &11_u64.to_le_bytes());
        let decoded = Reader(&encoded).value(false).unwrap();
        assert_eq!(decoded, value);
        let (Value::Packed(original), Value::Packed(decoded)) =
            (&value, &decoded)
        else {
            unreachable!()
        };
        assert_eq!(original.source_type(), decoded.source_type());
        assert_eq!(original.target_type(), decoded.target_type());
        assert_eq!(decoded.value(), &Value::Int(7));
    }

    #[test]
    fn legacy_packed_tag_is_rejected_and_function_policy_is_unchanged() {
        assert_eq!(
            Reader(&9_u64.to_le_bytes()).value(false),
            Err(Error::Tag(9))
        );
        assert_eq!(
            Reader(&10_u64.to_le_bytes()).value(false),
            Err(Error::Tag(10))
        );
        assert_eq!(Reader(&10_u64.to_le_bytes()).value(true), Ok(function()));
    }

    #[test]
    fn nested_wide_headers_cannot_reuse_their_siblings_byte_quota() {
        let mut malformed = Vec::new();
        for _ in 0..2 {
            number(&mut malformed, 5);
            number(&mut malformed, 64);
        }
        for _ in 0..64 {
            number(&mut malformed, 0);
        }
        let mut reader = Reader(&malformed);
        assert!(matches!(reader.type_root(), Err(Error::Short)));
        assert_eq!(
            reader.0.len(),
            64 * 8,
            "reject at the second header before allocating its children"
        );
        let mut valid = Vec::new();
        number(&mut valid, 5);
        number(&mut valid, 64);
        for _ in 0..64 {
            number(&mut valid, 0);
        }
        let root =
            fipe::value::Meaning::new(Reader(&valid).type_root().unwrap());
        assert!(
            matches!(root.as_type(),ir::Type::Tuple(parts) if parts.len()==64)
        );
    }

    #[test]
    fn deep_complete_and_partial_type_roots_drop_iteratively() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let mut root = ir::Type::Unit;
                for _ in 0..4096 {
                    root = ir::Type::Not(Box::new(root));
                }
                let root = fipe::value::Meaning::new(root);
                let mut encoded = Vec::new();
                type_into(&mut encoded, root.as_type());
                let decoded = fipe::value::Meaning::new(
                    Reader(&encoded).type_root().unwrap(),
                );
                let mut work = vec![decoded.as_type()];
                let mut nodes = 0;
                while let Some(ty) = work.pop() {
                    nodes += 1;
                    if let ir::Type::Not(inner) = ty {
                        work.push(inner);
                    }
                }
                assert_eq!(nodes, 4097);
                // A complete deep first child must be cleaned when its sibling is short.
                let mut partial = Vec::new();
                number(&mut partial, 5);
                number(&mut partial, 2);
                partial.extend(encoded);
                number(&mut partial, 4);
                assert!(matches!(
                    Reader(&partial).type_root(),
                    Err(Error::Short)
                ));
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod value_graph_wire {
    use super::*;

    fn nested(mut value: Value, depth: usize) -> Value {
        for _ in 0..depth {
            value = Value::Tuple(Rc::new(vec![value]));
        }
        value
    }
    fn pair(value: Value) -> Value {
        Value::Tuple(Rc::new(vec![value.clone(), value]))
    }
    fn children(value: &Value) -> &[Value] {
        let Value::Tuple(parts) = value else {
            panic!("tuple")
        };
        parts
    }
    fn same_allocation(a: &Value, b: &Value) -> bool {
        value_allocation(a).is_some()
            && value_allocation(a) == value_allocation(b)
    }

    #[test]
    fn every_data_container_preserves_its_shared_identity() {
        for child in [
            Value::seq(vec![Value::Int(7)]),
            Value::Tuple(Rc::new(vec![Value::Int(7)])),
            Value::Record(Rc::new(Record {
                meaning: 4,
                constructor: 2,
                fields: vec![Value::Int(7)],
            })),
            Value::Packed(Rc::new(
                Packed::from_data(
                    ir::Type::Unit,
                    ir::Type::Parameter(3),
                    &Value::Int(7),
                )
                .unwrap(),
            )),
        ] {
            let original = pair(child);
            let bytes = encode_reply(&Ok(original.clone())).unwrap();
            let decoded = decode_reply(&bytes).unwrap().unwrap();
            assert_eq!(decoded, original);
            let parts = children(&decoded);
            assert!(same_allocation(&parts[0], &parts[1]));
        }
    }

    #[test]
    fn shared_vector_identity_keeps_sequence_and_tuple_kinds_distinct() {
        let parts = Rc::new(vec![Value::Int(7)]);
        let sequence = Value::Seq(parts.clone());
        let tuple = Value::Tuple(parts);
        let original = Value::Tuple(Rc::new(vec![
            sequence.clone(),
            tuple.clone(),
            sequence,
            tuple,
        ]));
        let decoded = decode_reply(&encode_reply(&Ok(original)).unwrap())
            .unwrap()
            .unwrap();
        let parts = children(&decoded);
        let (
            Value::Seq(first_sequence),
            Value::Tuple(first_tuple),
            Value::Seq(second_sequence),
            Value::Tuple(second_tuple),
        ) = (&parts[0], &parts[1], &parts[2], &parts[3])
        else {
            panic!("distinct kinds")
        };
        assert!(Rc::ptr_eq(first_sequence, second_sequence));
        assert!(Rc::ptr_eq(first_tuple, second_tuple));
        assert!(!Rc::ptr_eq(first_sequence, first_tuple));
    }

    #[test]
    fn message_memo_spans_arguments_environment_lines_and_result() {
        let child = Value::Tuple(Rc::new(vec![Value::Int(7)]));
        let call = Frame::Call {
            request: Request::Call {
                declaration: 2,
                arguments: vec![child.clone()],
                environment: vec![(3, child.clone())],
            },
            lines: vec![(5, child.clone())],
        };
        let Frame::Call {
            request:
                Request::Call {
                    arguments,
                    environment,
                    ..
                },
            lines,
        } = Frame::decode(&call.encode().unwrap()).unwrap()
        else {
            panic!("call")
        };
        assert!(same_allocation(&arguments[0], &environment[0].1));
        assert!(same_allocation(&arguments[0], &lines[0].1));
        let done = Frame::Done {
            result: Ok(child.clone()),
            lines: vec![(5, child)],
            charged: 9,
        };
        let Frame::Done {
            result: Ok(value),
            lines,
            ..
        } = Frame::decode(&done.encode().unwrap()).unwrap()
        else {
            panic!("done")
        };
        assert!(same_allocation(&value, &lines[0].1));
    }

    #[test]
    fn unshared_bytes_are_unchanged_and_old_tree_reader_rejects_references() {
        // Frozen old tag-dispatch behavior, for the fixture's Unit/Int/Tuple subset.
        fn legacy(input: &mut Reader<'_>) -> Result<(), Error> {
            match input.number()? {
                0 => Ok(()),
                1 => {
                    input.number()?;
                    Ok(())
                }
                7 => {
                    for _ in 0..input.number()? {
                        legacy(input)?;
                    }
                    Ok(())
                }
                tag => Err(Error::Tag(tag)),
            }
        }

        let plain = Value::Tuple(Rc::new(vec![Value::Int(7)]));
        let expected: Vec<_> = [0_u64, 7, 1, 1, 7]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        assert_eq!(encode_reply(&Ok(plain.clone())).unwrap(), expected);
        let bytes = encode_reply(&Ok(pair(plain))).unwrap();
        let mut old = Reader(&bytes);
        assert_eq!(old.number().unwrap(), 0);
        assert_eq!(legacy(&mut old), Err(Error::Tag(VALUE_REFERENCE)));
    }

    #[test]
    fn forward_cyclic_unknown_and_cross_message_references_refuse() {
        for values in [
            vec![0_u64, VALUE_REFERENCE, 0],
            vec![0, VALUE_REFERENCE, u64::MAX],
            vec![0, 7, 1, VALUE_REFERENCE, 0],
        ] {
            let bytes: Vec<_> =
                values.into_iter().flat_map(u64::to_le_bytes).collect();
            assert_eq!(decode_reply(&bytes), Err(Error::Malformed));
        }
        let complete =
            encode_reply(&Ok(Value::Tuple(Rc::new(vec![])))).unwrap();
        assert!(decode_reply(&complete).is_ok());
        let fresh_ref: Vec<_> = [0_u64, VALUE_REFERENCE, 0]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        assert_eq!(decode_reply(&fresh_ref), Err(Error::Malformed));
    }

    #[test]
    fn shown_function_containers_cannot_be_referenced_in_opaque_mode() {
        let value = Value::Tuple(Rc::new(vec![function()]));
        let mut bytes = Vec::new();
        let mut writer = ValueWriter::new(&mut bytes);
        writer.value(&value, true).unwrap();
        assert_eq!(writer.value(&value, false), Err(Error::Opaque));
        // A hostile stream can still spell the forbidden reference itself.
        number(&mut bytes, VALUE_REFERENCE);
        number(&mut bytes, 0);
        let mut raw = Reader(&bytes);
        let mut reader = ValueReader::new(&mut raw);
        assert!(reader.value(true).is_ok());
        assert_eq!(reader.value(false), Err(Error::Opaque));
        let mut bytes = Vec::new();
        let mut writer = ValueWriter::new(&mut bytes);
        writer.value(&value, true).unwrap();
        writer.value(&value, true).unwrap();
        let mut raw = Reader(&bytes);
        let mut reader = ValueReader::new(&mut raw);
        let first = reader.value(true).unwrap();
        let second = reader.value(true).unwrap();
        assert!(same_allocation(&first, &second));
    }

    #[test]
    fn depth_bound_and_partial_value_type_cleanup_are_stack_bounded() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let value = nested(Value::Unit, MAX_VALUE_DEPTH);
                let bytes = encode_reply(&Ok(value.clone())).unwrap();
                assert_eq!(decode_reply(&bytes).unwrap(), Ok(value));
                let over = nested(Value::Unit, MAX_VALUE_DEPTH + 1);
                assert_eq!(encode_reply(&Ok(over)), Err(Error::Malformed));
                let mut over_bytes = Vec::new();
                number(&mut over_bytes, 0);
                for _ in 0..=MAX_VALUE_DEPTH {
                    number(&mut over_bytes, 7);
                    number(&mut over_bytes, 1);
                }
                number(&mut over_bytes, 0);
                assert_eq!(decode_reply(&over_bytes), Err(Error::Malformed));
                let mut partial = Vec::new();
                number(&mut partial, 0);
                number(&mut partial, 7);
                number(&mut partial, 2);
                value_into(
                    &mut partial,
                    &nested(Value::Unit, MAX_VALUE_DEPTH - 1),
                    false,
                )
                .unwrap();
                number(&mut partial, 11);
                let mut ty = ir::Type::Unit;
                for _ in 0..4096 {
                    ty = ir::Type::Not(Box::new(ty));
                }
                let ty = fipe::value::Meaning::new(ty);
                type_into(&mut partial, ty.as_type());
                assert!(matches!(decode_reply(&partial), Err(Error::Short)));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn references_cannot_insert_a_completed_subtree_beyond_the_depth_bound() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| {
                let target = nested(Value::Unit, 128);
                let mut allowed = Vec::new();
                let mut writer = ValueWriter::new(&mut allowed);
                writer.value(&target, false).unwrap();
                writer.value(&nested(target.clone(), 128), false).unwrap();
                let mut raw = Reader(&allowed);
                let mut reader = ValueReader::new(&mut raw);
                assert!(reader.value(false).is_ok());
                assert!(reader.value(false).is_ok());
                let mut denied = Vec::new();
                let mut writer = ValueWriter::new(&mut denied);
                writer.value(&target, false).unwrap();
                assert_eq!(
                    writer.value(&nested(target.clone(), 129), false),
                    Err(Error::Malformed)
                );
                let mut hostile = Vec::new();
                value_into(&mut hostile, &target, false).unwrap();
                for _ in 0..129 {
                    number(&mut hostile, 7);
                    number(&mut hostile, 1);
                }
                number(&mut hostile, VALUE_REFERENCE);
                number(&mut hostile, 127);
                let mut raw = Reader(&hostile);
                let mut reader = ValueReader::new(&mut raw);
                assert!(reader.value(false).is_ok());
                assert_eq!(reader.value(false), Err(Error::Malformed));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn shared_dags_encode_compactly_and_malformed_widths_do_not_reserve() {
        let mut value = Value::Int(7);
        for _ in 0..48 {
            value = pair(value);
        }
        let encoded = encode_reply(&Ok(value)).unwrap();
        assert!(
            encoded.len() < 2048,
            "one definition and one ref per shared level"
        );
        let decoded = decode_reply(&encoded).unwrap().unwrap();
        let mut next = &decoded;
        for _ in 0..48 {
            let parts = children(next);
            assert!(
                same_allocation(&parts[0], &parts[1])
                    || matches!(
                        (&parts[0], &parts[1]),
                        (Value::Int(7), Value::Int(7))
                    )
            );
            next = &parts[0];
        }
        assert_eq!(next, &Value::Int(7));
        let mut malformed = Vec::new();
        number(&mut malformed, 0);
        for _ in 0..2 {
            number(&mut malformed, 7);
            number(&mut malformed, 64);
        }
        for _ in 0..64 {
            number(&mut malformed, 0);
        }
        let mut raw = Reader(&malformed);
        assert_eq!(raw.number().unwrap(), 0);
        let mut reader = ValueReader::new(&mut raw);
        assert_eq!(reader.value(false), Err(Error::Short));
        assert_eq!(reader.input.0.len(), 64 * 8);
        let huge: Vec<_> = [0_u64, 7, u64::MAX]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect();
        assert_eq!(decode_reply(&huge), Err(Error::Short));
        for end in 0..encoded.len() {
            assert!(decode_reply(&encoded[..end]).is_err());
        }
    }
}

#[cfg(test)]
mod finite_float_wire {
    use super::*;

    const BAD: [(u64, u64); 6] = [
        (3, 0x7fc0_0000),
        (3, 0x7f80_0000),
        (3, 0xff80_0000),
        (4, 0x7ff8_0000_0000_0000),
        (4, 0x7ff0_0000_0000_0000),
        (4, 0xfff0_0000_0000_0000),
    ];
    const FINITE: [(u64, u64); 12] = [
        (3, 0x40e0_0000),
        (3, 1),
        (3, 0x8000_0001),
        (3, 0),
        (3, 0x8000_0000),
        (3, 0x7f7f_ffff),
        (4, 0x401c_0000_0000_0000),
        (4, 1),
        (4, 0x8000_0000_0000_0001),
        (4, 0),
        (4, 0x8000_0000_0000_0000),
        (4, 0x7fef_ffff_ffff_ffff),
    ];

    fn words(values: &[u64]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    fn raw_value(tag: u64, bits: u64) -> Value {
        match tag {
            3 => Value::F32(f32::from_bits(u32::try_from(bits).unwrap())),
            4 => Value::F64(f64::from_bits(bits)),
            _ => panic!("a fixture float tag"),
        }
    }

    fn float_bits(value: &Value) -> (u64, u64) {
        match value {
            Value::F32(value) => (3, u64::from(value.to_bits())),
            Value::F64(value) => (4, value.to_bits()),
            _ => panic!("a decoded float"),
        }
    }

    const fn tuple(value: &Value) -> &Rc<Vec<Value>> {
        let Value::Tuple(parts) = value else {
            panic!("a tuple")
        };
        parts
    }

    fn data_roots(value: &Value) -> Vec<Value> {
        let shared = Value::Tuple(Rc::new(vec![value.clone()]));
        vec![
            value.clone(),
            Value::seq(vec![value.clone()]),
            Value::Tuple(Rc::new(vec![value.clone()])),
            Value::Record(Rc::new(Record {
                meaning: 4,
                constructor: 2,
                fields: vec![value.clone()],
            })),
            // Descriptive data only, matching existing packed wire fixtures.
            Value::Packed(Rc::new(
                Packed::from_data(
                    ir::Type::Unit,
                    ir::Type::Parameter(3),
                    value,
                )
                .unwrap(),
            )),
            Value::Tuple(Rc::new(vec![shared.clone(), shared])),
        ]
    }

    fn encoded_roots(tag: u64, bits: u64) -> Vec<Vec<u8>> {
        let scalar = words(&[tag, bits]);
        vec![
            scalar.clone(),
            [words(&[6, 1]), scalar.clone()].concat(),
            [words(&[7, 1]), scalar.clone()].concat(),
            [words(&[8, 4, 2, 1]), scalar.clone()].concat(),
            [words(&[11, 0, 1, 3]), scalar.clone()].concat(),
            [words(&[7, 2, 7, 1]), scalar, words(&[VALUE_REFERENCE, 0])]
                .concat(),
        ]
    }

    fn frames(value: &Value) -> Vec<Frame> {
        vec![
            Frame::Call {
                request: Request::Call {
                    declaration: 3,
                    arguments: vec![value.clone()],
                    environment: vec![],
                },
                lines: vec![],
            },
            Frame::Call {
                request: Request::Call {
                    declaration: 3,
                    arguments: vec![],
                    environment: vec![(7, value.clone())],
                },
                lines: vec![],
            },
            Frame::Call {
                request: Request::Call {
                    declaration: 3,
                    arguments: vec![],
                    environment: vec![],
                },
                lines: vec![(7, value.clone())],
            },
            Frame::Done {
                result: Ok(value.clone()),
                lines: vec![],
                charged: 0,
            },
            Frame::Done {
                result: Ok(Value::Unit),
                lines: vec![(7, value.clone())],
                charged: 0,
            },
        ]
    }

    fn encoded_frames(value: &[u8]) -> Vec<Vec<u8>> {
        vec![
            [words(&[0, 3, 1]), value.to_vec(), words(&[0, 0])].concat(),
            [words(&[0, 3, 0, 1, 7]), value.to_vec(), words(&[0])].concat(),
            [words(&[0, 3, 0, 0, 1, 7]), value.to_vec()].concat(),
            [words(&[1, 0]), value.to_vec(), words(&[0, 0])].concat(),
            [words(&[1, 0, 0, 1, 7]), value.to_vec(), words(&[0])].concat(),
        ]
    }

    #[test]
    fn nonfinite_float_bits_refuse_at_every_serialized_value_root() {
        for (tag, bits) in BAD {
            let value = raw_value(tag, bits);
            assert_eq!(Float::of(&value).finite(), Err(Reason::NotFinite));
            for root in data_roots(&value) {
                assert_eq!(
                    encode_reply(&Ok(root.clone())),
                    Err(Error::Malformed)
                );
                for frame in frames(&root) {
                    assert_eq!(frame.encode(), Err(Error::Malformed));
                }
            }
            for root in encoded_roots(tag, bits) {
                let reply = [words(&[0]), root.clone()].concat();
                assert_eq!(decode_reply(&reply), Err(Error::Malformed));
                for frame in encoded_frames(&root) {
                    assert_eq!(Frame::decode(&frame), Err(Error::Malformed));
                }
            }
        }
    }

    #[test]
    fn finite_float_bits_round_trip_without_changing_wire_bytes() {
        for (tag, bits) in FINITE {
            let value = Float::of(&raw_value(tag, bits)).finite().unwrap();
            let encoded = encode_reply(&Ok(value.clone())).unwrap();
            assert_eq!(encoded, words(&[0, tag, bits]));
            let decoded = decode_reply(&encoded).unwrap().unwrap();
            assert_eq!(float_bits(&decoded), (tag, bits));
            for (root, expected) in
                data_roots(&value).into_iter().zip(encoded_roots(tag, bits))
            {
                let reply = [words(&[0]), expected.clone()].concat();
                assert_eq!(encode_reply(&Ok(root.clone())).unwrap(), reply);
                let decoded = decode_reply(&reply).unwrap();
                assert_eq!(encode_reply(&decoded).unwrap(), reply);
                for (frame, expected) in
                    frames(&root).into_iter().zip(encoded_frames(&expected))
                {
                    assert_eq!(frame.encode().unwrap(), expected);
                    let decoded = Frame::decode(&expected).unwrap();
                    assert_eq!(decoded.encode().unwrap(), expected);
                }
            }
            let shared = Value::Tuple(Rc::new(vec![value]));
            let original = Value::Tuple(Rc::new(vec![shared.clone(), shared]));
            let encoded = encode_reply(&Ok(original)).unwrap();
            let decoded = decode_reply(&encoded).unwrap().unwrap();
            let parts = tuple(&decoded);
            assert!(Rc::ptr_eq(tuple(&parts[0]), tuple(&parts[1])));
            assert_eq!(float_bits(&tuple(&parts[0])[0]), (tag, bits));
        }
    }
}

#[cfg(test)]
mod envelope_tests {
    use super::*;

    fn word(value: u64) -> [u8; 8] {
        value.to_le_bytes()
    }

    #[test]
    fn legacy_unit_bytes_are_unchanged_and_a_magic_fingerprint_is_refused() {
        let unit = Unit {
            sources: vec![("main".into(), "42\n".into())],
            files: vec![("f".into(), "pub x = 1".into())],
            fingerprint: 0x0807_0605_0403_0201,
        };
        let golden = [
            &word(0x0807_0605_0403_0201)[..],
            &word(1),
            &word(4),
            b"main",
            &word(3),
            b"42\n",
            &word(1),
            &word(1),
            b"f",
            &word(9),
            b"pub x = 1",
        ]
        .concat();
        assert_eq!(unit.encode(), golden);
        assert_eq!(Unit::decode(&golden).as_ref(), Ok(&unit));
        let disguised = Unit {
            fingerprint: u64::from_le_bytes(ENVELOPE_MAGIC),
            ..unit
        };
        assert_eq!(
            rebuild(&disguised.encode()).err(),
            Some(Error::Malformed.to_string())
        );
    }

    #[test]
    fn envelope_round_trips_and_decode_refuses_malformed_bytes() {
        let envelope = Envelope {
            profile: SourceProfile::Standard,
            declarations: vec![("a".into(), "x".into())],
            prepared: vec![("std".into(), "t".into(), vec!["std.path".into()])],
            roots: vec!["std".into()],
            bindings: vec![("std".into(), "p".into(), "std.path".into())],
            main: "1".into(),
            files: vec![("f".into(), "y".into())],
            fingerprint: 7,
        };
        let bytes = envelope.encode();
        assert!(bytes.starts_with(&ENVELOPE_MAGIC));
        assert_eq!(Envelope::decode(&bytes).as_ref(), Ok(&envelope));
        let with = |at: usize, value: u64| {
            let mut changed = bytes.clone();
            changed[at..at + 8].copy_from_slice(&word(value));
            changed
        };
        // magic 0..8, version 8..16, profile 16..24, the declarations'
        // count 24..32, then the first name's length 32..40.
        for bad in [
            with(0, 0),
            with(8, 2),
            with(16, 0),
            with(16, 3),
            with(24, u64::MAX),
            with(24, 2),
            with(32, 1 << 40),
            [&bytes[..], &[0]].concat(),
            bytes[..bytes.len() - 1].to_vec(),
        ] {
            assert!(Envelope::decode(&bad).is_err());
        }
        for duplicated in [
            Envelope {
                declarations: vec![envelope.declarations[0].clone(); 2],
                ..envelope.clone()
            },
            Envelope {
                prepared: vec![envelope.prepared[0].clone(); 2],
                ..envelope.clone()
            },
            Envelope {
                files: vec![envelope.files[0].clone(); 2],
                ..envelope.clone()
            },
        ] {
            assert_eq!(
                Envelope::decode(&duplicated.encode()),
                Err(Error::Malformed)
            );
        }
    }
}

#[cfg(test)]
mod embedded_tests {
    use super::*;
    use std::cell::Cell;

    /// A store over `inner` that counts what a check finds, misses and
    /// puts.
    struct Counting<'a> {
        inner: &'a dyn Store,
        found: Cell<usize>,
        missed: Cell<usize>,
        put: Cell<usize>,
    }
    impl<'a> Counting<'a> {
        fn new(inner: &'a dyn Store) -> Self {
            Self {
                inner,
                found: Cell::new(0),
                missed: Cell::new(0),
                put: Cell::new(0),
            }
        }
        fn counts(&self) -> (usize, usize, usize) {
            (self.found.get(), self.missed.get(), self.put.get())
        }
    }
    impl Store for Counting<'_> {
        fn get(&self, name: &str) -> Option<Vec<u8>> {
            let got = self.inner.get(name);
            let count = if got.is_some() {
                &self.found
            } else {
                &self.missed
            };
            count.set(count.get() + 1);
            got
        }
        fn put(&self, name: &str, bytes: &[u8]) {
            self.put.set(self.put.get() + 1);
            self.inner.put(name, bytes);
        }
    }

    /// `bytes` with one byte flipped inside the payload of the entry
    /// whose name holds `kind`, past its header.
    fn flipped(bytes: &[u8], kind: &str) -> Vec<u8> {
        let label = format!("/{kind}-");
        let at = bytes
            .windows(label.len())
            .position(|window| window == label.as_bytes())
            .unwrap();
        // The name is 16 hex digits, the label and 64 hex digits; then the
        // entry's length and a header of at most 130 bytes.
        let payload = at + label.len() + 64 + 8 + 130;
        let mut flipped = bytes.to_vec();
        flipped[payload] ^= 0x40;
        flipped
    }

    fn std_sources() -> Vec<(String, String)> {
        fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect()
    }

    /// The rebuilt program's fingerprint, profile and sources.
    fn shown(rebuilt: &Rebuilt<'_>) -> (u64, SourceProfile, usize) {
        let sources = rebuilt.sources.len();
        (fingerprint(&rebuilt.program), rebuilt.profile, sources)
    }

    #[test]
    fn a_unit_reuses_its_entries_and_a_flipped_entry_checks_cold() {
        let recorded = Recorded::default();
        let main = "f: Integer -> Integer = n => n + 1\nf 2";
        let (unit, _) =
            Unit::new_cached(main, std_sources(), vec![], &recorded).unwrap();
        let bytes = embedded(&unit.encode(), SourceProfile::Legacy, recorded);
        let (inner, Some(entries)) = entries(&bytes).unwrap() else {
            panic!("embedded entries");
        };
        assert_eq!(inner, unit.encode());
        let kinds = ["producer", "context", "script", "interface"];
        assert_eq!(entries.0.len(), 4);
        for kind in kinds {
            let label = format!("/{kind}-");
            assert!(entries.0.keys().any(|name| name.contains(&label)));
        }
        // A hit: every entry is found and nothing is put.
        let counting = Counting::new(&entries);
        let (_, program) = unit.checked(Some(&counting)).unwrap();
        assert_eq!(program, unit.fingerprint);
        drop(SourceProfile::Legacy.interface(Some(&counting)));
        assert_eq!(counting.counts(), (4, 0, 0));
        let cold = rebuild(inner).unwrap();
        assert!(cold.entries.is_none());
        let warm = rebuild(&bytes).unwrap();
        assert!(warm.entries.is_some());
        assert_eq!(shown(&warm), shown(&cold));
        assert_eq!(carried_bytes(&bytes), carried_bytes(inner));
        // A flipped payload byte misses: the check is cold, puts each
        // entry again, which the executable's store drops, and gives the
        // same program.
        let flipped = flipped(&bytes, "script");
        let (_, Some(entries)) = super::entries(&flipped).unwrap() else {
            panic!("embedded entries");
        };
        let counting = Counting::new(&entries);
        let (_, program) = unit.checked(Some(&counting)).unwrap();
        assert_eq!(program, unit.fingerprint);
        assert_eq!(counting.counts(), (3, 0, 3));
        assert_eq!(shown(&rebuild(&flipped).unwrap()), shown(&cold));
    }

    #[test]
    fn a_standard_envelope_reuses_its_entries_without_preparing() {
        let recorded = Recorded::default();
        let main = "use std.env\nenv.args ()";
        let (envelope, _) = Envelope::new_cached(
            SourceProfile::Standard,
            main,
            vec![],
            &recorded,
        )
        .unwrap();
        let bytes =
            embedded(&envelope.encode(), SourceProfile::Standard, recorded);
        let (inner, Some(entries)) = entries(&bytes).unwrap() else {
            panic!("embedded entries");
        };
        assert_eq!(entries.0.len(), 4);
        // The hit returns before the library is prepared.
        let counting = Counting::new(&entries);
        let (_, program) = envelope.checked(Some(&counting)).unwrap();
        assert_eq!(envelope.seal(program), envelope.fingerprint);
        drop(SourceProfile::Standard.interface(Some(&counting)));
        assert_eq!(counting.counts(), (4, 0, 0));
        assert_eq!(
            shown(&rebuild(&bytes).unwrap()),
            shown(&rebuild(inner).unwrap())
        );
    }

    #[test]
    fn malformed_entry_framing_is_refused() {
        let unit = Unit {
            sources: vec![("main".into(), "1".into())],
            files: vec![],
            fingerprint: 0,
        };
        let framed = |entries: &[(&[u8], &[u8])], tail: &[u8]| {
            let mut out = ENTRIES_MAGIC.to_vec();
            bytes(&mut out, &unit.encode());
            number(&mut out, entries.len() as u64);
            for (name, entry) in entries {
                bytes(&mut out, name);
                bytes(&mut out, entry);
            }
            out.extend(tail);
            out
        };
        let good =
            framed(&[(&b"a"[..], &b"x"[..]), (&b"b"[..], &b"y"[..])], b"");
        let (inner, Some(entries)) = entries(&good).unwrap() else {
            panic!("embedded entries");
        };
        assert_eq!(inner, unit.encode());
        assert_eq!(entries.get("b"), Some(b"y".to_vec()));
        entries.put("c", b"z");
        assert_eq!(entries.get("c"), None);
        for bad in [
            framed(&[(&b"a"[..], &b"x"[..]), (&b"a"[..], &b"y"[..])], b""),
            framed(&[(&b"a"[..], &b"x"[..])], b"\0"),
            framed(&[(&b"\xff"[..], &b"x"[..])], b""),
            good[..good.len() - 1].to_vec(),
            ENTRIES_MAGIC.to_vec(),
        ] {
            assert!(super::entries(&bad).is_err());
            assert!(rebuild(&bad).is_err());
        }
        // A unit whose fingerprint equals the magic is refused, not misread.
        let disguised = Unit {
            fingerprint: u64::from_le_bytes(ENTRIES_MAGIC),
            ..unit
        };
        assert!(rebuild(&disguised.encode()).is_err());
    }
}
