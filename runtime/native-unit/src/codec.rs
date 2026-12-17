//! The byte formats the backend shares with its runtime: the unit an
//! executable carries, and the frames of the host pipe.
//!
//! An integer is eight bytes little-endian; text and a list are their
//! length, then their contents.
//!
//! A function crosses only where the host shows it, in a main line or
//! the run's result, as the placeholder [`function`], which shows as
//! `<function>`. Encoding a function in a call argument or reply gives
//! [`Error::Opaque`]. Reading its tag there gives [`Error::Tag`].
//!
//! ```
//! use fipe_native::codec::{decode_reply, Error};
//! assert_eq!(decode_reply(&[]), Err(Error::Short));
//! ```
//!
//! The build commands, native runtime and code generator tests use
//! these formats.
mod catalogue;
mod embedded;
mod envelope;
mod types;
mod values;

pub use embedded::{
    carried_bytes, embedded, rebuild, Embedded, Rebuilt, Recorded,
    ENTRIES_MAGIC,
};
pub use envelope::{Envelope, ENVELOPE_MAGIC};
use fipe_admit::admit::{self, Executable, Limits, Store};
use fipe_ast::ast;
use fipe_base::{
    error::{hst, nat},
    token::{Source, Span},
};
use fipe_check::check::{self, NativeRoute, Standalone};
use fipe_embed::embed::Request;
pub use fipe_host::SourceProfile;
use fipe_lex::lex::lex;
use fipe_mir::mir::{self, Program};
use fipe_parse::parse::parse;
use fipe_semantic::{
    decl::{self, Declarations},
    resolve::Origin,
};
use fipe_value::value::Value;
use fipe_vm::vm::Fault;
use std::{fmt, rc::Rc};
use types::fault_into;
pub use values::function;
use values::{value_into, ValueReader, ValueWriter};

#[cfg(test)]
use embedded::entries;
#[cfg(test)]
use fipe_base::token::Magnitude;
#[cfg(test)]
use fipe_hir::hir;
#[cfg(test)]
use fipe_value::value::{self, float::Float, Packed, Reason, Record};
#[cfg(test)]
use types::type_into;
#[cfg(test)]
use values::{value_allocation, MAX_VALUE_DEPTH, VALUE_REFERENCE};

/// Why native encoding or decoding stopped. Repeated names retain
/// their original text and identify the list in which they occurred.
///
/// ```
/// use fipe_native::codec::Error;
/// let error = Error::RepeatedHost("commands".into());
/// assert_eq!(error.entry().id, "NAT006");
/// assert_eq!(Error::RepeatedFile("math".into()).entry().id, "NAT007");
/// assert_eq!(Error::RepeatedPrepared("std".into()).entry().id, "LIB002");
/// assert_eq!(Error::RepeatedEntry("row".into()).entry().id, "NAT008");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The bytes end inside an item.
    Short,
    /// An encoded reply exceeds [`MAX_REPLY_BYTES`].
    TooLong(u64),
    /// A tag not allowed for this item or position.
    Tag(u64),
    /// An invalid format, text, number, reference or value depth.
    Malformed,
    /// A function, witness or resource in a position that requires data.
    Opaque,
    /// A repeated host source, including commands.
    RepeatedHost(String),
    /// A repeated file module.
    RepeatedFile(String),
    /// A repeated prepared library source.
    RepeatedPrepared(String),
    /// A repeated embedded cache entry.
    RepeatedEntry(String),
}

#[deny(clippy::wildcard_enum_match_arm)]
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut repeated = |row: &str, name: &str| {
            write!(f, "repeated {row} '{}'", name.escape_debug())
        };
        match self {
            Self::Short => f.write_str("the native bytes end inside an item"),
            Self::TooLong(length) => write!(f,
                "a reply of {length} bytes exceeds the {MAX_REPLY_BYTES} byte limit"),
            Self::Tag(tag) => write!(f, "tag {tag} is not valid here"),
            Self::Malformed => f.write_str("the data does not fit the native encoding"),
            Self::Opaque => f.write_str(
                "a function, witness or resource cannot cross the host pipe here",
            ),
            Self::RepeatedHost(name) => repeated("host source", name),
            Self::RepeatedFile(name) => repeated("file module", name),
            Self::RepeatedPrepared(name) => repeated("library source", name),
            Self::RepeatedEntry(name) => repeated("embedded cache entry", name),
        }
    }
}

impl std::error::Error for Error {}

/// Reject a program whose complete Host declaration set contains resources.
///
/// # Errors
/// The raw MIR route refuses even unused resource declarations.
///
/// ```
/// use fipe_native::codec::{Unit, ensure_resource_free};
/// let (_, program) = Unit::new("42", vec![], vec![]).unwrap();
/// assert!(ensure_resource_free(&program).is_ok());
/// ```
pub fn ensure_resource_free(program: &Program) -> Result<(), String> {
    if program.tables.borrow().has_resources {
        return Err(format!(
            "{}: raw native input cannot use resource declarations",
            nat::RAW_RESOURCES.label()
        ));
    }
    Ok(())
}

mod sealed {
    use super::{admit, check, mir};
    pub trait Input {}
    impl Input for mir::Program {}
    impl Input for check::Standalone {}
    impl Input for admit::Executable {}
}

/// A backend can emit raw legacy MIR or a compiler-owned checked artifact.
///
/// ```
/// use fipe_native::codec::{NativeInput, Unit};
/// fn accepts(input: &impl NativeInput) -> bool {
///     input.with_native_transport(|_| ()).is_ok()
/// }
/// let (_, code) = Unit::new_checked("1", vec![], vec![]).unwrap();
/// assert!(accepts(&code));
/// ```
pub trait NativeInput: sealed::Input {
    /// Borrow the program while its native transport proof is valid.
    ///
    /// # Errors
    /// A labelled transport refusal, located for checked input.
    ///
    /// ```
    /// use fipe_native::codec::{NativeInput, Unit, fingerprint};
    /// let (unit, code) = Unit::new_checked("1", vec![], vec![]).unwrap();
    /// assert_eq!(code.with_native_transport(fingerprint), Ok(unit.fingerprint));
    /// ```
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
/// The join a [`admit::CheckedMachine`] installs for the code,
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
        "{}: native execution cannot carry this program's values at {} bytes {}..{}",
        nat::TRANSPORT.label(),
        decl::visible(source),
        span.start,
        span.end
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
        Self::new_in(main, host, files, None, None)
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
        Self::new_in(main, host, files, None, Some(store))
    }

    fn new_in(
        main: &str,
        host: Vec<(String, String)>,
        files: Vec<(String, String)>,
        home: Option<&str>,
        store: Option<&dyn Store>,
    ) -> Result<(Self, Executable), String> {
        let mut unit = Self::from_sources(main, host, files);
        let (code, fingerprint) = unit.checked(home, store)?;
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
        self.checked(None, None).map(|(code, _)| code)
    }

    /// The checked code, reusing `store`'s entries when there is one, and
    /// the fingerprint of the join it emits.
    fn checked(
        &self,
        home: Option<&str>,
        store: Option<&dyn Store>,
    ) -> Result<(Executable, u64), String> {
        let (declarations, sources) = self.declarations()?;
        let (files, options) = (self.files.clone(), check::Options::default());
        let (interface, limits) =
            (Limits::default(), admit::ProducerLimits::default());
        let report = match store {
            Some(store) => Executable::check_script_cached(
                sources.main,
                home.unwrap_or_default(),
                files,
                &declarations,
                options,
                interface,
                limits,
                store,
            ),
            None => Executable::check_script(
                sources.main,
                home.unwrap_or_default(),
                files,
                &declarations,
                options,
                interface,
                limits,
            ),
        };
        let code = sources.executable(report)?;
        let fingerprint = transported(&code, || self.standalone_at(home))?;
        Ok((code, fingerprint))
    }

    /// The same sources checked by `Standalone`, as a VM runs them: the
    /// program in source order, not the join.
    ///
    /// # Errors
    /// A source diagnostic.
    pub fn standalone(&self) -> Result<Standalone, String> {
        self.standalone_at(None)
    }

    fn standalone_at(&self, home: Option<&str>) -> Result<Standalone, String> {
        let (declarations, sources) = self.declarations()?;
        let module = parsed("main", sources.main)?;
        let files = parsed_files(&self.files)?;
        Standalone::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
            home,
        )
        .map_err(|errors| sources.diagnostics(&errors))
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    fn check_names(
        host: &[(String, String)],
        files: &[(String, String)],
    ) -> Result<(), String> {
        if host.iter().any(|(name, _)| name == "main") {
            return Err(format!(
                "{}: host file main.fipe conflicts with the program entry",
                hst::HOST_MAIN.label()
            ));
        }
        distinct_sources(host, files)
            .map_err(|error| error.diagnostic().to_string())
    }

    fn declarations(&self) -> Result<(Declarations, CheckSources<'_>), String> {
        let ((_, main), host) = self
            .sources
            .split_first()
            .filter(|((name, _), _)| name == "main")
            .ok_or_else(|| {
                format!("{}: missing program entry", nat::MISSING_MAIN.label())
            })?;
        Self::check_names(host, &self.files)?;
        let sources = CheckSources {
            main,
            host,
            files: &self.files,
            prepared: &[],
        };
        Ok((sources.declarations()?, sources))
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
    /// Bytes that are not a unit. The source names are checked later,
    /// when compiling the unit.
    ///
    /// ```
    /// use fipe_native::codec::Unit;
    /// let unit = Unit { sources: vec![], files: vec![], fingerprint: 0 };
    /// let read = Unit::decode(&unit.encode()).unwrap();
    /// assert!(read.compile_checked().err().unwrap().contains("NAT011"));
    /// ```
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

/// Diagnostics identify a source by its origin and name alone.
fn distinct_sources(
    host: &[(String, String)],
    files: &[(String, String)],
) -> Result<(), Error> {
    envelope::distinct(host.iter().map(|row| &row.0), Error::RepeatedHost)?;
    envelope::distinct(files.iter().map(|row| &row.0), Error::RepeatedFile)
}

/// The source map for a check, keeping file and host namespaces distinct.
struct CheckSources<'a> {
    main: &'a str,
    host: &'a [(String, String)],
    files: &'a [(String, String)],
    prepared: &'a [(String, String, Vec<String>)],
}

impl CheckSources<'_> {
    fn declarations(&self) -> Result<Declarations, String> {
        let mut declarations = Declarations::new();
        for (name, text) in self.host {
            let declared = if name == "commands" {
                declarations.commands(text)
            } else {
                declarations.module(name, text)
            };
            declared
                .map_err(|errors| decl::diagnostics(name, text, &errors))?;
        }
        Ok(declarations)
    }

    fn executable(
        &self,
        report: Result<admit::CheckedReport, admit::PrepareError>,
    ) -> Result<Executable, String> {
        let report = report.map_err(|error| {
            format!("main: {}", decl::visible(&error.diagnostic().to_string()))
        })?;
        if !report.diagnostics().is_empty() {
            return Err(self.diagnostics(report.diagnostics()));
        }
        report.into_executable().ok_or_else(|| {
            format!("main: {}: no executable", nat::DEFECT.label())
        })
    }

    fn diagnostics(&self, errors: &[check::Error]) -> String {
        errors
            .iter()
            .map(|error| {
                let (origin, span, message) = error.diagnostic();
                let (name, text) = self.source(&origin);
                located(name, text, span, &message)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn source<'a>(&self, origin: &'a Origin) -> (&'a str, Option<&str>) {
        let host = |key: &str| {
            self.host
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, text)| text.as_str())
        };
        match origin {
            Origin::This | Origin::Line(_) => ("main", Some(self.main)),
            Origin::Prelude => ("prelude", Some(decl::prelude_source())),
            Origin::Commands => ("commands", host("commands")),
            Origin::Host(name) => (name, host(name)),
            Origin::File(stem) => {
                let text = self
                    .files
                    .iter()
                    .find(|(name, _)| name == stem)
                    .map(|(_, text)| text)
                    .or_else(|| {
                        self.prepared
                            .iter()
                            .find(|(name, _, _)| name == stem)
                            .map(|(_, text, _)| text)
                    });
                (stem, text.map(String::as_str))
            }
        }
    }
}

fn located(
    name: &str,
    text: Option<&str>,
    span: Span,
    message: &str,
) -> String {
    let name = decl::visible(name);
    let message = decl::visible(message);
    let Some(text) = text else {
        return format!("{name}: {message}");
    };
    let (line, column) = Source::new(text).line_col(span.start);
    format!("{name}:{line}:{column}: {message}")
}

fn parsed(name: &str, text: &str) -> Result<ast::Module, String> {
    parse(lex(text)).map_err(|errors| {
        errors
            .into_iter()
            .map(|e| {
                let (_, span, message) = check::Error::Syntax(e).diagnostic();
                located(name, Some(text), span, &message)
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn parsed_files(
    files: &[(String, String)],
) -> Result<Vec<(String, ast::Module)>, String> {
    files
        .iter()
        .map(|(stem, text)| Ok((stem.clone(), parsed(stem, text)?)))
        .collect()
}

/// FNV-1a over the `Debug` text of the program's bodies, receiver
/// adapters and receiver contexts, in that order.
///
/// ```
/// use fipe_native::codec::{Unit, fingerprint};
/// let (unit, program) = Unit::new("42", vec![], vec![]).unwrap();
/// assert_eq!(fingerprint(&program), unit.fingerprint);
/// ```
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

/// A frame the program writes on fd 3. Both ends need the same Fipe
/// revision. A frame has no version, so a mismatch may go undetected.
///
/// ```
/// use fipe_native::codec::Frame;
/// use fipe_value::value::Value;
/// let done = Frame::Done { result: Ok(Value::Int(3)), lines: vec![], charged: 2 };
/// assert_eq!(Frame::decode(&done.encode().unwrap()).unwrap(), done);
/// ```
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
}

#[cfg(test)]
#[path = "codec_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "codec_packed_type_wire_tests.rs"]
mod packed_type_wire;

#[cfg(test)]
#[path = "codec_value_graph_wire_tests.rs"]
mod value_graph_wire;

#[cfg(test)]
#[path = "codec_finite_float_wire_tests.rs"]
mod finite_float_wire;

#[cfg(test)]
#[path = "codec_envelope_tests.rs"]
mod envelope_tests;

#[cfg(test)]
#[path = "codec_embedded_tests.rs"]
mod embedded_tests;
