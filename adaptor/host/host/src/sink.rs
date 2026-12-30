//! The sink policy: main lines, writes to `out` and Faults as bytes on
//! the success and error output.
use fipe_base::{
    error::{needs_field_escape, Entry},
    token::Source,
};
use fipe_embed::embed::run::Fault;
use fipe_hir::hir::Tables;
use fipe_semantic::decl;
use fipe_value::value::{structural, Prelude, Record, Value};
use std::{borrow::Cow, path::Path};

/// The success and error output of one run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sink {
    pub success: Vec<u8>,
    pub error: Vec<u8>,
    /// How many of the run's main lines are written.
    lines: usize,
}

impl Sink {
    /// No output yet.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            success: Vec::new(),
            error: Vec::new(),
            lines: 0,
        }
    }

    /// Write the main lines kept since the last call
    /// (`vm::Machine::lines`): a `String` as its text, another value as
    /// the language spells it, each with a line feed; `Ok v` and
    /// `Just v` write `v`, `()` and `Nothing` nothing, `Err e` writes
    /// `e` to the error output, a host module's `Error` as its message.
    pub fn lines(&mut self, kept: &[(usize, Value)], tables: &Tables) {
        for (_, value) in kept.get(self.lines..).unwrap_or_default() {
            self.value(value, tables);
        }
        self.lines = kept.len();
    }

    /// Write the run's final value when it is an `Err` no main line
    /// holds: a pattern binding that failed ends the main body with
    /// its failure, which exit 1 alone would leave unsaid.
    pub fn ending(
        &mut self,
        value: &Value,
        kept: &[(usize, Value)],
        tables: &Tables,
    ) {
        let prelude = Prelude::new(tables);
        let failed = matches!(value, Value::Record(record)
            if Some(record.meaning) == prelude.result
                && record.constructor != 0);
        if failed && kept.last().is_none_or(|(_, last)| last != value) {
            self.value(value, tables);
        }
    }

    /// Write one value by the sink policy.
    fn value(&mut self, value: &Value, tables: &Tables) {
        let prelude = Prelude::new(tables);
        {
            let (error, value) = match value {
                Value::Record(record)
                    if Some(record.meaning) == prelude.maybe =>
                {
                    let Some(value) = record.fields.first() else {
                        return;
                    };
                    (false, value)
                }
                Value::Record(record)
                    if Some(record.meaning) == prelude.result =>
                {
                    (record.constructor != 0, &record.fields[0])
                }
                value => (false, value),
            };
            let out = if error {
                &mut self.error
            } else {
                &mut self.success
            };
            match value {
                Value::Unit => return,
                Value::Text(text) => out.extend(text.as_bytes()),
                Value::Record(record) => {
                    let shown = host_error(record, tables).map_or_else(
                        || structural::show(value, tables),
                        String::from,
                    );
                    out.extend(shown.as_bytes());
                }
                value => {
                    out.extend(structural::show(value, tables).as_bytes());
                }
            }
            out.push(b'\n');
        }
    }

    /// Write a Fault to the error output, located in the source its
    /// namespace names: `fault in <namespace> at <line>:<column>:
    /// error[<ID>] <code>: <reason>`. See [`located`] for the order
    /// of the sources.
    pub fn fault(
        &mut self,
        fault: &Fault,
        tables: &Tables,
        sources: &[(String, String)],
    ) {
        self.error
            .extend(located(fault, tables, sources).as_bytes());
        self.error.push(b'\n');
    }
}

/// Show a path on one diagnostic line. Keep the original path for lookup.
///
/// Leave printable text, including spaces, as written. Escape controls
/// and line separators, and write each byte outside UTF-8 as `\xNN`.
/// A backslash is written once where it separates names, as on Windows,
/// and doubled where it is part of a name.
///
/// ```
/// use fipe_host::display_path;
/// use std::path::Path;
/// assert_eq!(display_path(Path::new("a b\ncafé")), r"a b\ncafé");
/// let shown = display_path(Path::new(r"a\b.fipe"));
/// if std::path::is_separator('\\') {
///     assert_eq!(shown, r"a\b.fipe");
/// } else {
///     assert_eq!(shown, r"a\\b.fipe");
/// }
/// # #[cfg(unix)] {
/// use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
/// assert_eq!(display_path(Path::new(OsStr::from_bytes(b"a\xff"))), r"a\xff");
/// assert_eq!(display_path(Path::new(r"a\xff")), r"a\\xff");
/// # }
/// ```
#[must_use]
pub fn display_path(path: &Path) -> Cow<'_, str> {
    shown_path(path, std::path::is_separator('\\'))
}

/// [`display_path`], told whether a backslash separates names.
fn shown_path(path: &Path, separates: bool) -> Cow<'_, str> {
    let doubled = |ch: char| ch == '\\' && !separates;
    if let Some(text) = path.to_str().filter(|text| !text.contains(doubled)) {
        return decl::visible(text);
    }
    let mut shown = String::new();
    for chunk in path.as_os_str().as_encoded_bytes().utf8_chunks() {
        for ch in chunk.valid().chars() {
            if doubled(ch) || needs_field_escape(ch) {
                shown.extend(ch.escape_default());
            } else {
                shown.push(ch);
            }
        }
        shown.extend(chunk.invalid().escape_ascii().map(char::from));
    }
    Cow::Owned(shown)
}

/// Locate a fault in its namespace's source.
///
/// Supply the entry first, whatever its name, then any host declarations,
/// then file modules. File names are distinct from one another but may
/// match the entry or a host declaration. The prelude supplies its own text.
/// For omitted host declarations, use the standard host's text.
/// Use empty text only when no source is available.
///
/// ```
/// use fipe_base::token::Span;
/// use fipe_embed::embed::run::Fault;
/// use fipe_hir::hir::{Module, Tables};
/// use fipe_value::value::Reason;
/// let tables = Tables {
///     namespaces: vec!["main".into(), "main".into()],
///     entry_namespace: Some(0),
///     modules: vec![Module { namespace: 1, label: "main".into(), lines: vec![] }],
///     ..Tables::default()
/// };
/// let sources = [("main".into(), "use main".into()), ("main".into(), "\n(1).div 0".into())];
/// let fault = Fault { namespace: 1, span: Span { start: 1, end: 10 },
///                     reason: Reason::DivideByZero };
/// assert_eq!(fipe_host::located(&fault, &tables, &sources),
///            "fault in main at 2:1: error[RUN002] run.divide-by-zero: division by zero");
/// ```
#[must_use]
pub fn located(
    fault: &Fault,
    tables: &Tables,
    sources: &[(String, String)],
) -> String {
    located_message(fault, tables, sources, &fault.reason.labelled(tables))
}

/// Locate a host refusal before the run as [`located`] locates a fault.
/// The host supplies the reader's own entry and the original host fault.
///
/// ```
/// use fipe_base::error::hst;
/// use fipe_embed::embed::run::Fault;
/// use fipe_hir::hir::Tables;
/// use fipe_value::value::Reason;
/// let tables = Tables { namespaces: vec!["main".into()], entry_namespace: Some(0), ..Tables::default() };
/// let sources = [("main".into(), "size".into())];
/// let fault = Fault { namespace: 0, span: Default::default(),
///                     reason: Reason::Host("cannot read the input: busy".into()) };
/// assert_eq!(fipe_host::located_refusal(&fault, &tables, &sources, &hst::INPUT_READ),
///     "fault in main at 1:1: error[HST007] host.input-read: host: cannot read the input: busy");
/// ```
#[must_use]
pub fn located_refusal(
    fault: &Fault,
    tables: &Tables,
    sources: &[(String, String)],
    entry: &Entry,
) -> String {
    let detail = fault.reason.to_string();
    let message = format!("{}: {}", entry.label(), decl::visible(&detail));
    located_message(fault, tables, sources, &message)
}

fn located_message(
    fault: &Fault,
    tables: &Tables,
    sources: &[(String, String)],
    message: &str,
) -> String {
    let namespace = &tables.namespaces[fault.namespace];
    let text = if Some(fault.namespace) == tables.prelude_namespace {
        decl::prelude_source()
    } else {
        // The entry is the first row, whatever its name, and is known by
        // its mark, so a host or file module may share its name. After it
        // come any host declarations, then the files: of two rows with
        // one name the first is the host's and the last the file's.
        let mut supplied =
            sources.iter().skip(1).filter(|(name, _)| name == namespace);
        if tables.is_entry_namespace(fault.namespace) {
            sources.first().map_or("", |(_, text)| text)
        } else if tables.is_file_namespace(fault.namespace) {
            supplied.next_back().map_or("", |(_, text)| text)
        } else {
            let first = supplied.next();
            // The std runner omits host declarations. A lone file
            // with the host's name must not stand in for its source.
            let file_only = supplied.next().is_none()
                && tables
                    .modules
                    .iter()
                    .any(|module| module.label == *namespace);
            first
                .filter(|_| !file_only)
                .map(|(_, text)| text.as_str())
                .or_else(|| {
                    crate::sources()
                        .iter()
                        .find(|(name, _)| *name == namespace)
                        .map(|(_, text)| *text)
                })
                .unwrap_or_default()
        }
    };
    let (line, column) = Source::new(text).line_col(fault.span.start);
    let namespace = decl::visible(namespace);
    format!("fault in {namespace} at {line}:{column}: {message}")
}

/// The message of a host module's `Error` record.
fn host_error<'r>(record: &'r Record, tables: &Tables) -> Option<&'r str> {
    let meaning = &tables.meanings[record.meaning];
    let host = crate::sources()
        .iter()
        .any(|(name, _)| tables.namespaces[meaning.namespace] == *name);
    match record.fields.as_slice() {
        [Value::Text(message)] if host && meaning.label == "Error" => {
            Some(message.as_str())
        }
        _ => None,
    }
}

#[cfg(test)]
#[path = "sink_tests.rs"]
mod tests;
