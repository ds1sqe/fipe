//! Explicit documentation tests over the original retained file graph.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    doc::arguments,
    output::{stderr, stdout},
};
use fipe_ast::{
    ast::{Entry, ExprKind, Module},
    documentation::{self, Text},
};
use fipe_base::{
    error::{self, cli},
    token::{Source, Span},
};
use fipe_check::check::{self, Context, ContextError};
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_hir::hir;
use fipe_host::{display_path, Host, Policy, SourceProfile};
use fipe_host_runner::{File, Graph, LoadError, PrepareProfile};
use fipe_lex::lex;
use fipe_library::library;
use fipe_native::display_argument;
use fipe_parse::parse;
use fipe_semantic::{decl, resolve::Origin};
use fipe_value::value::{Prelude, Value};
use fipe_vm::vm::{self, Machine};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

const USAGE: &str = "usage: fipe test FILE [--budget N] [--compile-budget N] [--host none|standard] [--host-profile legacy|standard|none]";

struct Options {
    file: PathBuf,
    budget: u64,
    compile_budget: u64,
    /// Who answers a test's Host calls (`--host`).
    standard: bool,
    /// Which library the graph is read and checked under.
    profile: SourceProfile,
}

fn options(args: &[OsString]) -> Result<Options, String> {
    let mut file = None;
    let mut budget = 1 << 20;
    let mut compile_budget = check::COMPILE_BUDGET;
    let mut standard = false;
    let mut profile = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "--host-profile" {
            arguments::profile(&mut args, &mut profile)?;
        } else if arg == "--host" {
            let name = arguments::value(&mut args, arg)?;
            standard = match name.to_str() {
                Some("none") => false,
                Some("standard") => true,
                _ => {
                    return Err(format!(
                        "{}: --host takes none or standard, got {}",
                        cli::TEST_HOST.label(),
                        display_argument(name)
                    ))
                }
            };
        } else if arg == "--budget" || arg == "--compile-budget" {
            let number = arguments::value(&mut args, arg)?;
            let value = number
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    format!(
                        "{}: {} takes a nonnegative integer, got {}",
                        cli::BUDGET.label(),
                        display_argument(arg),
                        display_argument(number)
                    )
                })?;
            if arg == "--budget" {
                budget = value;
            } else {
                compile_budget = value;
            }
        } else {
            arguments::source(arg, true, &mut file)?;
        }
    }
    Ok(Options {
        file: file.ok_or_else(arguments::missing_source)?,
        budget,
        compile_budget,
        standard,
        profile: profile.unwrap_or_default(),
    })
}

pub fn run(args: &[OsString]) -> u8 {
    let options = match options(args) {
        Ok(options) => options,
        Err(message) => {
            stderr(format_args!("{message}\n{USAGE}\n"));
            return 2;
        }
    };
    let graph = match Graph::read_in(&options.file, options.profile) {
        Ok(graph) => graph,
        Err(error) => {
            stderr(format_args!("{error}\n"));
            return match error {
                LoadError::Check(_) => 1,
                LoadError::Read { .. }
                | LoadError::MissingOwner { .. }
                | LoadError::Prepare(_) => 2,
            };
        }
    };
    let mut passed = 0;
    let mut failed = 0;
    let mut exit = 0;
    for (owner, file, module) in
        std::iter::once((None, graph.entry().0, graph.entry().1)).chain(
            graph
                .files()
                .map(|(file, module)| (Some(file.stem()), file, module)),
        )
    {
        for block in module.logical_documentation_blocks() {
            for example in documentation::parse_body(&block.text).examples {
                if !example.is_test() {
                    continue;
                }
                let case = Case {
                    graph: &graph,
                    owner,
                    file,
                    text: &block.text,
                    fence_start: example.span.start,
                    code_start: example.code_span.start,
                    code: example.code,
                };
                let result = if example.closed {
                    case.execute(&options)
                } else {
                    Err(format!(
                        "{}: unclosed test fence",
                        cli::TEST_FENCE.label()
                    )
                    .into())
                };
                let site = case.doc_site(example.span.start, result.is_ok());
                match result {
                    Ok(()) => {
                        passed += 1;
                        stdout(format_args!("ok {site}\n"));
                    }
                    Err(error) => {
                        failed += 1;
                        exit = exit.max(error.code);
                        stderr(format_args!(
                            "FAIL {site}\n{}\n",
                            error.message
                        ));
                    }
                }
            }
        }
    }
    stdout(format_args!(
        "{passed} passed; {failed} failed; {} tests\n",
        passed + failed
    ));
    exit
}

struct Failure {
    code: u8,
    message: String,
}
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self { code: 1, message }
    }
}
impl Failure {
    fn setup(entry: &error::Entry, detail: impl std::fmt::Display) -> Self {
        Self {
            code: 2,
            message: format!(
                "{}: {}",
                entry.label(),
                decl::visible(&detail.to_string())
            ),
        }
    }
}
impl From<LoadError> for Failure {
    fn from(error: LoadError) -> Self {
        Self {
            code: match error {
                LoadError::Read { .. } | LoadError::MissingOwner { .. } => 2,
                LoadError::Check(_) | LoadError::Prepare(_) => 1,
            },
            message: error.to_string(),
        }
    }
}

struct Case<'a> {
    graph: &'a Graph,
    owner: Option<&'a str>,
    file: &'a File,
    text: &'a Text,
    fence_start: usize,
    code_start: usize,
    code: &'a str,
}

impl Case<'_> {
    fn doc_site(&self, offset: usize, passed: bool) -> String {
        // The ok line is ordinary output, including the original spelling
        // of a path that contains a line ending.
        let path = if passed {
            self.file.path().to_string_lossy()
        } else {
            display_path(self.file.path())
        };
        self.text.source_offset(offset).map_or_else(
            || {
                format!(
                    "{path}: {}: unavailable documentation source map",
                    cli::TEST_DEFECT.label()
                )
            },
            |offset| {
                let (line, column) =
                    Source::new(self.file.text()).line_col(offset);
                format!("{path}:{line}:{column}")
            },
        )
    }

    fn fragment_span(&self, span: Span) -> Result<Span, &'static str> {
        self.code
            .get(span.start..span.end)
            .ok_or("fragment span outside source")?;
        // EOF belongs to the last line of code, before the closing fence.
        let offset = |at| {
            let at = if at == self.code.len() && self.code.ends_with('\n') {
                at - 1
            } else {
                at
            };
            self.code_start
                .checked_add(at)
                .ok_or("invalid fragment offset")
        };
        let mapped = self
            .text
            .source_span(Span {
                start: offset(span.start)?,
                end: offset(span.end)?,
            })
            .ok_or("unavailable documentation source map")?;
        self.file
            .text()
            .get(mapped.start..mapped.end)
            .ok_or("documentation map outside original source")?;
        Ok(mapped)
    }

    fn location(
        &self,
        graph: &Graph,
        origin: &Origin,
        span: Span,
        boundary: Option<usize>,
    ) -> Result<String, String> {
        match origin {
            Origin::This => {
                if let Some(boundary) = boundary {
                    if span.end <= boundary && span.start < boundary {
                        self.file
                            .text()
                            .get(span.start..span.end)
                            .ok_or("source span lies in the entry barrier")?;
                        return Ok(site(
                            self.file.path(),
                            self.file.text(),
                            span.start,
                        ));
                    }
                    if span.start < boundary {
                        return Err(
                            "source span crosses fragment boundary".into()
                        );
                    }
                }
                let start = span
                    .start
                    .checked_sub(boundary.unwrap_or(0))
                    .ok_or("invalid fragment offset")?;
                let end = span
                    .end
                    .checked_sub(boundary.unwrap_or(0))
                    .ok_or("invalid fragment end")?;
                let mapped = self.fragment_span(Span { start, end })?;
                Ok(site(self.file.path(), self.file.text(), mapped.start))
            }
            Origin::File(stem) => {
                let Some(file) = graph.file(stem) else {
                    return library_site(graph, stem, span);
                };
                file.text()
                    .get(span.start..span.end)
                    .ok_or("file span outside source")?;
                Ok(site(file.path(), file.text(), span.start))
            }
            Origin::Prelude => {
                let source = decl::prelude_source();
                source
                    .get(span.start..span.end)
                    .ok_or("builtin span outside source")?;
                Ok(site(Path::new("<builtin prelude>"), source, span.start))
            }
            Origin::Commands | Origin::Host(_) => {
                let name = if let Origin::Host(name) = origin {
                    name.as_str()
                } else {
                    "commands"
                };
                let (_, source) = graph
                    .profile()
                    .declaration_sources()
                    .iter()
                    .find(|(key, _)| *key == name)
                    .ok_or("missing declaration source map")?;
                source
                    .get(span.start..span.end)
                    .ok_or("Host span outside source")?;
                Ok(site(
                    Path::new(&format!("<host {name}>")),
                    source,
                    span.start,
                ))
            }
            Origin::Line(_) => Err("unexpected session source".into()),
        }
    }

    fn message(
        &self,
        graph: &Graph,
        origin: &Origin,
        span: Span,
        boundary: Option<usize>,
        message: &str,
    ) -> String {
        match self.location(graph, origin, span, boundary) {
            Ok(site) => format!("{site}: {message}"),
            Err(error) => format!(
                "{}: source mapping error: {} in {} at bytes {}..{}\n\
                 {message}",
                cli::TEST_DEFECT.label(),
                decl::visible(&error),
                source_name(origin),
                span.start,
                span.end
            ),
        }
    }

    fn diagnostics(
        &self,
        graph: &Graph,
        errors: impl IntoIterator<Item = check::Error>,
        boundary: Option<usize>,
    ) -> String {
        errors
            .into_iter()
            .map(|error| {
                let (origin, span, message) = error.diagnostic();
                self.message(
                    graph,
                    &origin,
                    span,
                    boundary,
                    &decl::visible(&message),
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn context_error(
        &self,
        graph: &Graph,
        error: ContextError,
        boundary: Option<usize>,
    ) -> String {
        let detail = match error {
            ContextError::Diagnostics(errors) => {
                return self.diagnostics(graph, errors, boundary);
            }
            ContextError::MissingOwner(ref stem) => {
                format!("missing fragment owner '{}'", decl::visible(stem))
            }
            ContextError::Boundary => {
                "fragment starts inside a top-level item or expression".into()
            }
        };
        let entry = error.entry().expect("a context request has an entry");
        format!("invalid test context: {}: {detail}", entry.label())
    }

    fn execute(&self, options: &Options) -> Result<(), Failure> {
        let fragment = parse::parse(lex::lex(self.code)).map_err(|errors| {
            self.diagnostics(
                self.graph,
                errors.into_iter().map(check::Error::Syntax),
                None,
            )
        })?;
        let final_span = final_expression(&fragment).ok_or_else(|| {
            format!(
                "{}: {}: test needs a final expression (empty or setup only)",
                self.doc_site(self.fence_start, false),
                cli::TEST_EXPRESSION.label()
            )
        })?;
        self.fragment_span(Span {
            start: 0,
            end: self.code.len(),
        })
        .map_err(|message| {
            Failure::setup(
                &cli::TEST_DEFECT,
                format_args!("source mapping error: {message}"),
            )
        })?;
        let graph = self
            .graph
            .with_mapped_imports(self.owner, &fragment, &|span| {
                self.fragment_span(span).ok()
            })?
            .ok_or_else(|| {
                Failure::setup(
                    &cli::TEST_DEFECT,
                    "source mapping error: cannot locate fragment import",
                )
            })?;
        let combined;
        let (context, boundary) = if let Some(stem) = self.owner {
            (
                Context::File {
                    stem,
                    fragment: &fragment,
                },
                None,
            )
        } else {
            let source = format!("{}\n\n{}", self.file.text(), self.code);
            let boundary = self.file.text().len() + 2;
            combined = parse::parse(lex::lex(&source)).map_err(|errors| {
                self.diagnostics(
                    &graph,
                    errors.into_iter().map(check::Error::Syntax),
                    Some(boundary),
                )
            })?;
            (
                Context::Entry {
                    module: &combined,
                    fragment_start: boundary,
                    home: Some(self.file.stem()),
                },
                Some(boundary),
            )
        };
        let checked =
            check_fragment(&graph, context, options.compile_budget)
                .map_err(|error| self.context_error(&graph, error, boundary))?;
        self.drive(&graph, &checked, final_span, boundary, options)
    }

    fn drive(
        &self,
        graph: &Graph,
        checked: &check::ContextUnit,
        final_span: Span,
        boundary: Option<usize>,
        options: &Options,
    ) -> Result<(), Failure> {
        let program = check::program(&checked.unit);
        let cwd = if options.standard {
            Some(Directory::new().map_err(|error| {
                Failure::setup(
                    &cli::TEST_CREATE,
                    format_args!("cannot create case directory: {error}"),
                )
            })?)
        } else {
            None
        };
        let mut host = cwd
            .as_ref()
            .map(|cwd| Policy::new(&cwd.0, &[]).map(Host::new))
            .transpose()
            .map_err(|error| {
                Failure::setup(
                    &cli::TEST_DIRECTORY,
                    format_args!("case policy: {error}"),
                )
            })?;
        let mut machine = Machine::new(Some(options.budget));
        let mut outcome = machine.run(&program);
        loop {
            match outcome {
                Outcome::Done(result) => {
                    let tables = program.tables.borrow();
                    let mut result = self.ending(
                        graph, checked, result, final_span, boundary, &tables,
                    );
                    if let (Err(error), Some(host)) = (&mut result, &mut host) {
                        host.sink.lines(machine.lines(), &tables);
                        if !host.sink.success.is_empty()
                            || !host.sink.error.is_empty()
                        {
                            use std::fmt::Write as _;
                            let _ = write!(
                                error.message,
                                "\ncaptured output:\n{}{}",
                                String::from_utf8_lossy(&host.sink.success),
                                String::from_utf8_lossy(&host.sink.error)
                            );
                        }
                    }
                    return result;
                }
                Outcome::Request(request) => {
                    let reply = match request {
                        Request::File { stem } => {
                            return Err(Failure::setup(
                                &cli::TEST_DEFECT,
                                format_args!(
                                    "unexpected runtime file request for \
                                     {stem} after loading the source graph"
                                ),
                            ));
                        }
                        request @ Request::Call { .. } => match &mut host {
                            Some(host) => {
                                let tables = program.tables.borrow();
                                host.sink.lines(machine.lines(), &tables);
                                host.answer(&request, &tables)
                            }
                            None => Reply::Value(Err(
                                "Host request refused (--host none)".into(),
                            )),
                        },
                    };
                    outcome = machine.reply(&program, reply);
                }
            }
        }
    }
    fn ending(
        &self,
        graph: &Graph,
        checked: &check::ContextUnit,
        result: Result<Value, vm::Fault>,
        final_span: Span,
        boundary: Option<usize>,
        tables: &hir::Tables,
    ) -> Result<(), Failure> {
        match result {
            Ok(value) if Prelude::new(tables).is_true(&value) => Ok(()),
            Ok(value) => {
                let prelude = Prelude::new(tables);
                let (entry, reason) = if matches!(&value, Value::Record(record) if Some(record.meaning) == prelude.bool)
                {
                    (&cli::TEST_FALSE, "test returned Bool false")
                } else {
                    (&cli::TEST_VALUE, "test returned a non-Bool value")
                };
                let span = Span {
                    start: final_span.start + boundary.unwrap_or(0),
                    end: final_span.end + boundary.unwrap_or(0),
                };
                Err(self
                    .message(
                        graph,
                        &Origin::This,
                        span,
                        boundary,
                        &format!("{}: {reason}", entry.label()),
                    )
                    .into())
            }
            Err(fault) => {
                let origin =
                    checked.origins.get(fault.namespace).ok_or_else(|| {
                        Failure::setup(
                            &cli::TEST_DEFECT,
                            format_args!(
                                "missing runtime source origin {}",
                                fault.namespace
                            ),
                        )
                    })?;
                Err(self
                    .message(
                        graph,
                        origin,
                        fault.span,
                        boundary,
                        &format!("runtime: {}", fault.reason.labelled(tables)),
                    )
                    .into())
            }
        }
    }
}

fn final_expression(module: &Module) -> Option<Span> {
    match module.entries.last()? {
        Entry::Line(id)
            if !matches!(module.expr(*id)?.kind, ExprKind::Bind { .. }) =>
        {
            Some(module.expr(*id)?.span)
        }
        Entry::Item(_) | Entry::Line(_) => None,
    }
}

/// Check a fragment over the graph's profile: Legacy against the std
/// host's declarations, a library profile over its prepared library.
fn check_fragment(
    graph: &Graph,
    context: Context<'_>,
    compile_budget: u64,
) -> Result<check::ContextUnit, ContextError> {
    let options = check::Options {
        compile_budget,
        ..check::Options::default()
    };
    graph.profile().prepared().map_or_else(
        || {
            check::check_context(
                context,
                &fipe_host::declarations(),
                graph.modules(),
                options,
            )
        },
        |prepared| {
            check::check_context_prepared(
                context,
                &prepared,
                graph.modules(),
                options,
            )
        },
    )
}

/// The site of a span in a source of the graph profile's library.
fn library_site(
    graph: &Graph,
    stem: &str,
    span: Span,
) -> Result<String, String> {
    let prepared = graph.profile().prepared();
    let (_, source) = prepared
        .iter()
        .flat_map(library::Prepared::sources)
        .find(|(name, _)| *name == stem)
        .ok_or("missing library source map")?;
    source
        .get(span.start..span.end)
        .ok_or("library span outside source")?;
    Ok(site(
        Path::new(&format!("<library {stem}>")),
        source,
        span.start,
    ))
}

fn site(path: &Path, text: &str, offset: usize) -> String {
    let (line, column) = Source::new(text).line_col(offset);
    format!("{}:{line}:{column}", display_path(path))
}

fn source_name(origin: &Origin) -> String {
    match origin {
        Origin::This => "the test source".into(),
        Origin::File(stem) => format!("file {}", decl::visible(stem)),
        Origin::Prelude => "the prelude".into(),
        Origin::Commands => "the commands".into(),
        Origin::Host(name) => format!("host module {}", decl::visible(name)),
        Origin::Line(line) => format!("session line {line}"),
    }
}

struct Directory(PathBuf);
impl Directory {
    fn new() -> std::io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "fipe-doctest-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error)
                    if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            stderr(format_args!(
                "{}: cannot remove case directory {}: {}\n",
                cli::TEST_REMOVE.label(),
                display_path(&self.0),
                decl::visible(&error.to_string())
            ));
        }
    }
}

#[cfg(test)]
#[path = "doctest_tests.rs"]
mod tests;
