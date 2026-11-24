//! Explicit documentation tests over the original retained file graph.
use fipe::{
    ast::{Entry, ExprKind, Module},
    check::{self, Context, ContextError},
    documentation::{self, Text},
    embed::{Outcome, Reply, Request},
    resolve::Origin,
    token::{Source, Span},
    value::{Prelude, Value},
    vm::Machine,
};
use fipe_host::{File, Graph, Host, LoadError, Policy, SourceProfile};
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
        if arg == "--host-profile" && profile.is_none() {
            profile = Some(
                args.next()
                    .and_then(|name| crate::profile_named(name.to_str()?))
                    .ok_or_else(|| {
                        format!(
                            "--host-profile takes legacy, standard or none\n\
                             {USAGE}"
                        )
                    })?,
            );
        } else if arg == "--host" {
            standard = match args.next().and_then(|s| s.to_str()) {
                Some("none") => false,
                Some("standard") => true,
                _ => {
                    return Err(format!(
                        "--host takes none or standard\n{USAGE}"
                    ))
                }
            };
        } else if arg == "--budget" || arg == "--compile-budget" {
            let value = args
                .next()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| {
                    format!(
                        "{} takes a nonnegative integer\n{USAGE}",
                        arg.display()
                    )
                })?;
            if arg == "--budget" {
                budget = value;
            } else {
                compile_budget = value;
            }
        } else if arg.as_encoded_bytes().starts_with(b"-") || file.is_some() {
            return Err(USAGE.into());
        } else {
            file = Some(PathBuf::from(arg));
        }
    }
    Ok(Options {
        file: file.ok_or(USAGE)?,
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
            eprintln!("{message}");
            return 2;
        }
    };
    let graph = match Graph::read_in(&options.file, options.profile) {
        Ok(graph) => graph,
        Err(error) => {
            eprintln!("{error}");
            return if matches!(error, LoadError::Check(_)) {
                1
            } else {
                2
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
                    code_start: example.code_span.start,
                    code: example.code,
                };
                let site = case.doc_site(example.span.start);
                let result = if example.closed {
                    case.execute(&options)
                } else {
                    Err("unclosed test fence".into())
                };
                match result {
                    Ok(()) => {
                        passed += 1;
                        println!("ok {site}");
                    }
                    Err(error) => {
                        failed += 1;
                        exit = exit.max(error.code);
                        eprintln!("FAIL {site}\n{}", error.message);
                    }
                }
            }
        }
    }
    println!(
        "{passed} passed; {failed} failed; {} tests",
        passed + failed
    );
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
impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}
impl From<fipe_host::LoadError> for Failure {
    fn from(error: fipe_host::LoadError) -> Self {
        Self {
            code: if matches!(error, LoadError::Read { .. }) {
                2
            } else {
                1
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
    code_start: usize,
    code: &'a str,
}

impl Case<'_> {
    fn doc_site(&self, offset: usize) -> String {
        self.text.source_offset(offset).map_or_else(
            || {
                format!(
                    "{}: unavailable documentation source map",
                    self.file.path().display()
                )
            },
            |offset| site(self.file.path(), self.file.text(), offset),
        )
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
                self.code
                    .get(start..end)
                    .ok_or("fragment span outside source")?;
                let map = |offset| {
                    let offset = if offset == self.code.len()
                        && self.code.ends_with('\n')
                    {
                        offset - 1
                    } else {
                        offset
                    };
                    self.text
                        .source_offset(self.code_start + offset)
                        .ok_or("unavailable documentation source map")
                };
                let offset = map(start)?;
                let end = map(end)?;
                self.file
                    .text()
                    .get(offset..end)
                    .ok_or("documentation map outside original source")?;
                Ok(site(self.file.path(), self.file.text(), offset))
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
                let source = fipe::decl::prelude_source();
                source
                    .get(span.start..span.end)
                    .ok_or("builtin span outside source")?;
                Ok(site(Path::new("<builtin prelude>"), source, span.start))
            }
            Origin::Commands | Origin::Host(_) => {
                let name = match origin {
                    Origin::Host(name) => name.as_str(),
                    _ => "commands",
                };
                let (_, source) = graph
                    .profile()
                    .declaration_sources()
                    .iter()
                    .find(|(key, _)| *key == name)
                    .ok_or_else(|| {
                        format!("missing declaration source map for {name}")
                    })?;
                source
                    .get(span.start..span.end)
                    .ok_or("Host span outside source")?;
                Ok(site(
                    Path::new(&format!("<host {name}>")),
                    source,
                    span.start,
                ))
            }
            Origin::Line(line) => {
                Err(format!("unexpected session source {line}"))
            }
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
                "source mapping error: {error}; {origin:?} {span:?}: {message}"
            ),
        }
    }

    fn diagnostic(
        &self,
        graph: &Graph,
        error: &check::Error,
        boundary: Option<usize>,
    ) -> String {
        let (origin, span, message) = match error {
            check::Error::Syntax(error) => {
                (Origin::This, error.span, error.reason.to_string())
            }
            check::Error::Resolve(error) => {
                (Origin::This, error.span, error.reason.to_string())
            }
            check::Error::Type(error) => {
                (Origin::This, error.span, error.reason.to_string())
            }
            check::Error::File { stem, error } => (
                Origin::File(stem.clone()),
                error.span,
                error.reason.to_string(),
            ),
            check::Error::FileResolve { stem, error } => (
                Origin::File(stem.clone()),
                error.span,
                error.reason.to_string(),
            ),
            check::Error::FileType { stem, error } => (
                Origin::File(stem.clone()),
                error.span,
                error.reason.to_string(),
            ),
            check::Error::Compile {
                origin,
                span,
                what,
                reason,
            } => (origin.clone(), *span, what.describe(reason)),
        };
        self.message(graph, &origin, span, boundary, &message)
    }

    fn execute(&self, options: &Options) -> Result<(), Failure> {
        let fragment = fipe::parse::parse(fipe::lex::lex(self.code)).map_err(
            |errors| {
                errors
                    .iter()
                    .map(|error| {
                        self.message(
                            self.graph,
                            &Origin::This,
                            error.span,
                            None,
                            &format!("syntax: {}", error.reason),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        )?;
        let final_span = final_expression(&fragment)
            .ok_or("test needs a final expression (empty or setup only)")?;
        self.location(
            self.graph,
            &Origin::This,
            Span {
                start: 0,
                end: self.code.len(),
            },
            None,
        )
        .map_err(|message| Failure {
            code: 2,
            message: format!("source mapping error: {message}"),
        })?;
        let graph = self.graph.with_imports(self.owner, &fragment)?;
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
            combined = fipe::parse::parse(fipe::lex::lex(&source)).map_err(
                |errors| {
                    errors
                        .iter()
                        .map(|error| {
                            self.message(
                                &graph,
                                &Origin::This,
                                error.span,
                                Some(boundary),
                                &format!("syntax: {}", error.reason),
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                },
            )?;
            (
                Context::Entry {
                    module: &combined,
                    fragment_start: boundary,
                    home: Some(self.file.stem()),
                },
                Some(boundary),
            )
        };
        let checked = check_fragment(&graph, context, options.compile_budget)
            .map_err(|error| match error {
            ContextError::Diagnostics(errors) => errors
                .iter()
                .map(|error| self.diagnostic(&graph, error, boundary))
                .collect::<Vec<_>>()
                .join("\n"),
            error => format!("invalid test context: {error:?}"),
        })?;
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
        let program = fipe::compile::compile(&checked.unit);
        let cwd = if options.standard {
            Some(Directory::new().map_err(|error| Failure {
                code: 2,
                message: format!("cannot create case directory: {error}"),
            })?)
        } else {
            None
        };
        let mut host = cwd
            .as_ref()
            .map(|cwd| Policy::new(&cwd.0, &[]).map(Host::new))
            .transpose()
            .map_err(|error| Failure {
                code: 2,
                message: format!("case policy: {error}"),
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
                        Request::File { stem } => return Err(Failure { code: 2, message: format!("unexpected runtime File({stem}) request; original graph already loaded") }),
                        request @ Request::Call { .. } => match &mut host {
                            Some(host) => {
                                let tables = program.tables.borrow();
                                host.sink.lines(machine.lines(), &tables);
                                host.answer(&request, &tables)
                            }
                            None => Reply::Value(Err("Host request refused (--host none)".into())),
                        }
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
        result: Result<Value, fipe::vm::Fault>,
        final_span: Span,
        boundary: Option<usize>,
        tables: &fipe::ir::Tables,
    ) -> Result<(), Failure> {
        match result {
            Ok(value) if Prelude::new(tables).is_true(&value) => Ok(()),
            Ok(value) => {
                let prelude = Prelude::new(tables);
                let reason = if matches!(&value, Value::Record(record) if Some(record.meaning) == prelude.bool)
                {
                    "test returned Bool false"
                } else {
                    "test returned a non-Bool value"
                };
                let span = Span {
                    start: final_span.start + boundary.unwrap_or(0),
                    end: final_span.end + boundary.unwrap_or(0),
                };
                Err(self
                    .message(graph, &Origin::This, span, boundary, reason)
                    .into())
            }
            Err(fault) => {
                let origin =
                    checked.origins.get(fault.namespace).ok_or_else(|| {
                        Failure {
                            code: 2,
                            message: format!(
                                "missing runtime source origin {}",
                                fault.namespace
                            ),
                        }
                    })?;
                Err(self
                    .message(
                        graph,
                        origin,
                        fault.span,
                        boundary,
                        &format!("runtime: {}", fault.reason),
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
        _ => None,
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
        .flat_map(fipe::library::Prepared::sources)
        .find(|(name, _)| *name == stem)
        .ok_or_else(|| format!("missing source map for File({stem})"))?;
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
    format!("{}:{line}:{column}", path.display())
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
            eprintln!(
                "cannot remove case directory {}: {error}",
                self.0.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapping_rejects_missing_origins_invalid_spans_and_the_real_entry_barrier(
    ) {
        let directory = Directory::new().unwrap();
        let path = directory.0.join("entry.fipe");
        let source = "## ```fipe test\n## True\n## ```\n";
        fs::write(&path, source).unwrap();
        let graph = Graph::read(&path).unwrap();
        let blocks = graph.entry().1.logical_documentation_blocks();
        let text = &blocks[0].text;
        let example = &documentation::parse_body(text).examples[0];
        let case = Case {
            graph: &graph,
            owner: None,
            file: graph.entry().0,
            text,
            code_start: example.code_span.start,
            code: example.code,
        };
        let eof = Span {
            start: example.code.len(),
            end: example.code.len(),
        };
        assert_eq!(
            case.location(&graph, &Origin::This, eof, None).unwrap(),
            format!("{}:2:8", path.display())
        );
        let barrier = Span {
            start: source.len(),
            end: source.len() + 1,
        };
        assert!(case
            .location(&graph, &Origin::This, barrier, Some(source.len() + 2))
            .is_err());
        assert!(case
            .location(
                &graph,
                &Origin::File("missing".into()),
                Span { start: 0, end: 0 },
                None
            )
            .is_err());
        let missing = Text {
            text: text.text.clone(),
            lines: Vec::new(),
        };
        let missing_case = Case {
            text: &missing,
            ..case
        };
        assert!(missing_case
            .location(&graph, &Origin::This, Span { start: 0, end: 1 }, None)
            .is_err());
        let error = missing_case
            .execute(&Options {
                file: path,
                budget: 1000,
                compile_budget: 1000,
                standard: false,
                profile: SourceProfile::Legacy,
            })
            .err()
            .unwrap();
        assert_eq!(error.code, 2);
        assert!(error.message.contains("source mapping error"));
    }
}
