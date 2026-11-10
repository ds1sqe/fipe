//! The session: one program, launched, run, stopped, stepped and
//! inspected.
//!
//! States: waiting for `launch`, launched, then the program's own
//! phase (running, stopped, faulted, ended) until `disconnect`.
use crate::{
    debuggee::{Debuggee, Phase, THREAD},
    lines::Files,
    protocol::Outgoing,
    replay::Replay,
    run::Host,
};
use fipe::{
    admission::{
        AcquireError, Executable, Interface, Limits, ProducerLimits, RunBound,
        RunError,
    },
    ast::Entry,
    check,
    decl::Declarations,
    lex::lex,
    parse::parse_partial,
    resolve::Origin,
    token::{Source, Span},
};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// What the request loop does after a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Control {
    Continue,
    Exit,
}

/// A debug session over one program.
#[derive(Debug, Default)]
pub struct Session {
    debuggee: Option<Box<Debuggee>>,
    /// Whether `launch` asked to stop at the first stop.
    entry: bool,
    /// Whether the client counts lines, and columns, from zero
    /// (`linesStartAt1` / `columnsStartAt1` false); the adapter counts
    /// from one inside and converts at the wire.
    lines_from_zero: bool,
    columns_from_zero: bool,
    /// The messages to send.
    pub out: Outgoing,
}

impl Session {
    /// Handle one request, queueing its response and any events. A
    /// request that resumes the program leaves it running: the loop
    /// calls [`Session::advance`] until it stops.
    pub fn handle(&mut self, request: &Value) -> Control {
        if !request.is_object() || request["type"] != "request" {
            self.malformed("a message the adapter reads is a request object");
            return Control::Continue;
        }
        let Some(command) = request["command"].as_str() else {
            self.out.respond(
                request,
                Err(String::from("a request needs a command")),
            );
            return Control::Continue;
        };
        let arguments = &self.incoming(command, &request["arguments"]);
        let result = match command {
            "initialize" => {
                self.lines_from_zero =
                    arguments["linesStartAt1"].as_bool() == Some(false);
                self.columns_from_zero =
                    arguments["columnsStartAt1"].as_bool() == Some(false);
                Ok(json!({
                    "supportsConfigurationDoneRequest": true,
                    "supportsBreakpointLocationsRequest": true,
                    "supportsExceptionInfoRequest": true,
                }))
            }
            "launch" => match launch(arguments) {
                Ok(debuggee) => {
                    self.debuggee = Some(Box::new(debuggee));
                    self.entry =
                        arguments["stopOnEntry"].as_bool() == Some(true);
                    self.out.respond(request, Ok(Value::Null));
                    self.out.event("initialized", Value::Null);
                    return Control::Continue;
                }
                Err(message) => Err(message),
            },
            "configurationDone" => {
                let entry = self.entry;
                self.with(|debuggee| {
                    if matches!(debuggee.phase, Phase::Idle) {
                        debuggee.start(entry);
                    }
                    Ok(Value::Null)
                })
            }
            "threads" => {
                Ok(json!({ "threads": [{ "id": THREAD, "name": "main" }] }))
            }
            "setBreakpoints" | "breakpointLocations" => {
                self.breakpoints(command, arguments)
            }
            "continue" | "next" | "stepIn" | "stepOut" if self.stopped() => {
                // A Faulted run cannot go on: resuming it ends it.
                self.out.respond(request, Ok(Value::Null));
                if let Some(debuggee) = self.debuggee.as_mut() {
                    debuggee.end(&mut self.out);
                }
                return Control::Continue;
            }
            "continue" | "next" | "stepIn" | "stepOut" => {
                self.with(|debuggee| {
                    debuggee.resume(command)?;
                    Ok(if command == "continue" {
                        json!({ "allThreadsContinued": true })
                    } else {
                        Value::Null
                    })
                })
            }
            "pause" => self.with(|debuggee| {
                if debuggee.running() {
                    debuggee.pause();
                    Ok(Value::Null)
                } else {
                    Err(String::from("the program is not running"))
                }
            }),
            "stackTrace" | "scopes" | "variables" | "evaluate"
            | "exceptionInfo" => self.inspect(command, arguments),
            "disconnect" => {
                self.out.respond(request, Ok(Value::Null));
                self.debuggee = None;
                return Control::Exit;
            }
            _ => Err(format!("unsupported: {command}")),
        };
        let result = result.map(|mut body| {
            self.outgoing(command, &mut body);
            body
        });
        self.out.respond(request, result);
        Control::Continue
    }

    /// Answer `setBreakpoints` or `breakpointLocations`.
    fn breakpoints(
        &mut self,
        command: &str,
        arguments: &Value,
    ) -> Result<Value, String> {
        match command {
            "setBreakpoints" => {
                let path = PathBuf::from(
                    arguments["source"]["path"].as_str().unwrap_or_default(),
                );
                let requested = arguments["breakpoints"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                self.with(|debuggee| {
                    Ok(json!({ "breakpoints": debuggee.set_breakpoints(&path, &requested) }))
                })
            }
            "breakpointLocations" => {
                let path = PathBuf::from(
                    arguments["source"]["path"].as_str().unwrap_or_default(),
                );
                let from = number(&arguments["line"]);
                let to = if arguments["endLine"].is_u64() {
                    number(&arguments["endLine"])
                } else {
                    from
                };
                self.with(|debuggee| {
                    Ok(json!({ "breakpoints": debuggee.locations(&path, from, to) }))
                })
            }
            _ => unreachable!("not a breakpoint request: {command}"),
        }
    }

    /// Answer a request that reads the stopped run: `stackTrace`,
    /// `scopes`, `variables`, `evaluate` or `exceptionInfo`.
    fn inspect(
        &mut self,
        command: &str,
        arguments: &Value,
    ) -> Result<Value, String> {
        match command {
            "stackTrace" => self.with(|debuggee| {
                let frames = debuggee.stack();
                Ok(json!({ "totalFrames": frames.len(), "stackFrames": frames }))
            }),
            "scopes" => frame(arguments).map_or_else(
                || Err(String::from("scopes needs a frameId")),
                |frame| {
                    self.with(|debuggee| {
                        debuggee.frame(frame)?;
                        Ok(json!({ "scopes": debuggee.scopes(frame) }))
                    })
                },
            ),
            "variables" => {
                let reference = arguments["variablesReference"].as_u64().unwrap_or(0);
                self.with(|debuggee| {
                    debuggee
                        .variables(reference)
                        .ok_or_else(|| format!("no variables behind {reference}"))
                })
            }
            "evaluate" => {
                let expression = arguments["expression"].as_str().unwrap_or_default().to_string();
                let frame = if arguments["frameId"].is_null() {
                    Some(0)
                } else {
                    frame(arguments)
                };
                frame.map_or_else(
                    || Err(String::from("frameId is not a frame")),
                    |frame| {
                        self.with(|debuggee| {
                            debuggee.frame(frame)?;
                            debuggee.evaluate(&expression, frame)
                        })
                    },
                )
            }
            "exceptionInfo" => self.with(|debuggee| {
                debuggee
                    .exception()
                    .ok_or_else(|| String::from("the program did not stop on a Fault"))
            }),
            _ => unreachable!("not an inspection: {command}"),
        }
    }

    /// Tell the client a frame on the input could not be read; the
    /// session goes on.
    pub fn malformed(&mut self, why: &str) {
        self.out.event(
            "output",
            json!({
                "category": "important",
                "output": format!("ignored a malformed message: {why}\n"),
            }),
        );
    }

    /// A request's arguments with the client's line and column numbers
    /// counted from one, as the adapter counts.
    fn incoming(&self, command: &str, arguments: &Value) -> Value {
        let mut arguments = arguments.clone();
        let (lines, columns) = (self.lines_from_zero, self.columns_from_zero);
        if lines || columns {
            match command {
                "setBreakpoints" => {
                    if let Some(all) = arguments["breakpoints"].as_array_mut() {
                        for breakpoint in all {
                            shift(breakpoint, lines, columns, 1);
                        }
                    }
                }
                "breakpointLocations" => {
                    shift(&mut arguments, lines, columns, 1);
                }
                _ => {}
            }
        }
        arguments
    }

    /// A response body with line and column numbers counted as the
    /// client counts.
    fn outgoing(&self, command: &str, body: &mut Value) {
        let (lines, columns) = (self.lines_from_zero, self.columns_from_zero);
        if !(lines || columns) {
            return;
        }
        let key = match command {
            "setBreakpoints" | "breakpointLocations" => "breakpoints",
            "stackTrace" => "stackFrames",
            _ => return,
        };
        if let Some(all) = body[key].as_array_mut() {
            for item in all {
                shift(item, lines, columns, -1);
            }
        }
    }

    /// Run the program on for at most `stops` stops.
    pub fn advance(&mut self, stops: usize) {
        if let Some(debuggee) = self.debuggee.as_mut() {
            debuggee.advance(stops, &mut self.out);
        }
    }

    /// Run the program on until it stops, Faults or ends.
    pub fn settle(&mut self) {
        while self.running() {
            self.advance(usize::MAX);
        }
    }

    /// Whether the program runs without the client.
    #[must_use]
    pub fn running(&self) -> bool {
        self.debuggee
            .as_ref()
            .is_some_and(|debuggee| debuggee.running())
    }

    /// Whether the run stopped on a Fault.
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.debuggee
            .as_ref()
            .is_some_and(|debuggee| matches!(debuggee.phase, Phase::Faulted(_)))
    }

    fn with(
        &mut self,
        act: impl FnOnce(&mut Debuggee) -> Result<Value, String>,
    ) -> Result<Value, String> {
        self.debuggee.as_mut().map_or_else(
            || Err(String::from("no program is launched")),
            |debuggee| act(debuggee),
        )
    }
}

/// Move the line fields (`line`, `endLine`) and column fields
/// (`column`, `endColumn`) of `value` by `by`, those of each kind only
/// when the client counts it from zero.
fn shift(value: &mut Value, lines: bool, columns: bool, by: i64) {
    for (key, moved) in [
        ("line", lines),
        ("endLine", lines),
        ("column", columns),
        ("endColumn", columns),
    ] {
        if !moved {
            continue;
        }
        if let Some(number) = value[key].as_i64() {
            value[key] = json!((number + by).max(0));
        }
    }
}

/// A request's `frameId` as a frame index, when it is one.
fn frame(arguments: &Value) -> Option<usize> {
    arguments["frameId"]
        .as_u64()
        .and_then(|frame| usize::try_from(frame).ok())
}

fn number(value: &Value) -> usize {
    value
        .as_u64()
        .map_or(0, |number| usize::try_from(number).unwrap_or(0))
}

/// Check the program `launch` names and admit and begin its run on the
/// checked machine; a refusal fails the launch before any effect, in
/// `fipe run`'s words. Arguments: `program`
/// (a path), `host` (a directory of host declaration files:
/// `commands.fipe` is the command namespace, every other file a module
/// by its stem; the std host's own without one), `trace` (a trace
/// fixture to replay; without one the std host answers live, under
/// `cwd`, `allowWrite`, `args` and `input`), `budget` (units; without
/// one the run is unbounded) and `stopOnEntry`.
fn launch(arguments: &Value) -> Result<Debuggee, String> {
    let budget = match &arguments["budget"] {
        Value::Null => None,
        budget => Some(budget.as_u64().ok_or_else(|| {
            format!(
                "launch: the budget is a natural number of units, not {budget}"
            )
        })?),
    };
    let path = arguments["program"]
        .as_str()
        .map(PathBuf::from)
        .ok_or("launch: no program")?;
    let text = read(&path)?;
    let mut files = Files::default();
    files.push_origin(Origin::This, Some(path.clone()), text.clone());
    let mut declarations = Declarations::new();
    if let Some(host) = arguments["host"].as_str() {
        load_host(Path::new(host), &mut declarations, &mut files)?;
    } else {
        declarations = fipe_host::declarations();
        for (name, text) in fipe_host::sources() {
            let origin = if *name == "commands" {
                Origin::Commands
            } else {
                Origin::Host(String::from(*name))
            };
            files.push_origin(origin, None, String::from(*text));
        }
    }
    let module = parse_partial(lex(&text));
    let home = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let mut modules = Vec::new();
    load_uses(
        path.parent().unwrap_or_else(|| Path::new(".")),
        &path,
        &home,
        &module,
        &mut modules,
        &mut files,
        &declarations,
    )?;
    let report = Executable::check_script(
        &text,
        &home,
        modules,
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .map_err(|error| {
        format!("{} is refused by the checker: {error:?}", path.display())
    })?;
    let errors = report.diagnostics();
    if let Some(first) = errors.first() {
        return Err(format!(
            "{} does not check: {} diagnostic{}, the first {}",
            path.display(),
            errors.len(),
            if errors.len() == 1 { "" } else { "s" },
            describe(first, &files)
        ));
    }
    let code = report
        .into_executable()
        .ok_or("launch: a report without diagnostics has no executable")?;
    let (host, input) = if let Some(trace) = arguments["trace"].as_str() {
        let replay = Replay::parse(&read(Path::new(trace))?)?;
        let interface = Interface::check(&declarations, &[], Limits::default())
            .map_err(|error| {
                format!("launch: the host declarations: {error:?}")
            })?;
        (Host::Replay(replay, interface), None)
    } else {
        live(arguments)?
    };
    Debuggee::new(&code, files, host, input, budget).map_err(
        |error| match error {
            AcquireError::Refused(error) => {
                not_admitted(&path, &text, &module, &error)
            }
            AcquireError::Reader(reason) => format!("launch: {reason}"),
        },
    )
}

/// The std host live, under `launch`'s `cwd`, `allowWrite` and `args`,
/// and the host input `input` holds.
fn live(arguments: &Value) -> Result<(Host, Option<String>), String> {
    let strings = |key: &str| -> Result<Vec<String>, String> {
        match &arguments[key] {
            Value::Null => Ok(Vec::new()),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.as_str().map(String::from).ok_or_else(|| {
                        format!("launch: {key} holds strings, not {item}")
                    })
                })
                .collect(),
            other => Err(format!("launch: {key} is a list, not {other}")),
        }
    };
    let cwd = arguments["cwd"].as_str().unwrap_or(".");
    let allow: Vec<PathBuf> = strings("allowWrite")?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let policy = fipe_host::Policy::new(Path::new(cwd), &allow)
        .map_err(|error| format!("launch: the write roots: {error}"))?;
    let host = fipe_host::Host::new(policy).with_args(strings("args")?);
    let input = match &arguments["input"] {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => return Err(format!("launch: input is text, not {other}")),
    };
    Ok((Host::Live(host), input))
}

/// A run Core's gate refused, as `fipe run` reports it:
/// `<path>:<line>:<column>: the run is not admitted: <why>`, then the
/// refused construct's first source line. Without a site it is located
/// at the program's last line.
fn not_admitted(
    path: &Path,
    text: &str,
    module: &fipe::ast::Module,
    error: &RunError,
) -> String {
    let (why, at) = admission_words(error);
    // ponytail: a `Locator` names no file, so its span is read against
    // the entry; a site in a used module would show the entry's text.
    // Locate by source once Core's `Locator` carries one.
    let site = at
        .map(|at| at.span)
        .filter(|span| span.end > span.start)
        .and_then(|span| Some((span, text.get(span.start..span.end)?)));
    let Some((span, construct)) = site else {
        let last = module.entries.iter().rev().find_map(|entry| match entry {
            Entry::Line(line) => module.expr(*line).map(|expr| expr.span),
            Entry::Item(_) => None,
        });
        let (line, column) =
            Source::new(text).line_col(last.map_or(0, |span| span.start));
        return format!(
            "{}:{line}:{column}: the run is not admitted: {why}",
            path.display()
        );
    };
    let (line, column) = Source::new(text).line_col(span.start);
    let first = construct.lines().next().unwrap_or_default();
    let more = if first.len() < construct.trim_end().len() {
        " ..."
    } else {
        ""
    };
    format!(
        "{}:{line}:{column}: the run is not admitted: {why}\n    {first}{more}",
        path.display()
    )
}

/// What a gate refusal means to a program's author, and its site.
fn admission_words(
    error: &RunError,
) -> (String, Option<&fipe::admission::Locator>) {
    match error {
        RunError::Incomplete { at } => (
            "admission cannot follow every host call this code may make".into(),
            Some(at),
        ),
        RunError::MissingMember { at, .. } => {
            ("the host does not implement this member".into(), Some(at))
        }
        RunError::IncompatibleInterface { at, .. } => (
            "the host's handler does not fit this member's declaration".into(),
            Some(at),
        ),
        RunError::UnsupportedTransport { at, .. } => (
            "the host cannot carry this member's values".into(),
            Some(at),
        ),
        RunError::MissingIntrinsic { at, .. }
        | RunError::IncompatibleIntrinsic { at, .. } => (
            "this runtime lacks an intrinsic the code uses".into(),
            Some(at),
        ),
        RunError::InputMismatch { at }
        | RunError::InvalidInputReference { at } => (
            "the input does not fit the program's input spot".into(),
            Some(at),
        ),
        RunError::LimitExceeded { bound, at } => {
            let bound = match bound {
                RunBound::Nodes => "nodes",
                RunBound::Edges => "edges",
                RunBound::Members => "members",
                RunBound::Work => "work",
            };
            (
                format!("the run exceeds the admission limit on {bound}"),
                Some(at),
            )
        }
        RunError::InputArity { spots } => {
            (fipe::vm::InputError { spots: *spots }.to_string(), None)
        }
        // A defect of a profile or of admission itself: named by its
        // variant, located at the last line.
        error => {
            let debug = format!("{error:?}");
            let name = debug.split([' ', '{']).next().unwrap_or_default();
            (format!("an internal admission error ({name})"), None)
        }
    }
}

/// A check error in words: where it is and the crate's own words for
/// what it is.
fn describe(error: &check::Error, files: &Files) -> String {
    let at = |origin: &Origin, span: Span| {
        let Some((name, text)) = files.source(origin) else {
            return String::from("diagnostic source unavailable");
        };
        let (line, column) = Source::new(text).line_col(span.start);
        if *origin == Origin::This {
            format!("at {line}:{column}")
        } else {
            format!("in {name} at {line}:{column}")
        }
    };
    match error {
        check::Error::Syntax(error) => {
            format!("{}: {}", at(&Origin::This, error.span), error.reason)
        }
        check::Error::Resolve(error) => {
            format!("{}: {}", at(&Origin::This, error.span), error.reason)
        }
        check::Error::Type(error) => {
            format!("{}: {}", at(&Origin::This, error.span), error.reason)
        }
        check::Error::File { stem, error } => {
            format!(
                "{}: {}",
                at(&Origin::File(stem.clone()), error.span),
                error.reason
            )
        }
        check::Error::FileResolve { stem, error } => {
            format!(
                "{}: {}",
                at(&Origin::File(stem.clone()), error.span),
                error.reason
            )
        }
        check::Error::FileType { stem, error } => {
            format!(
                "{}: {}",
                at(&Origin::File(stem.clone()), error.span),
                error.reason
            )
        }
        check::Error::Compile {
            origin,
            span,
            what,
            reason,
        } => {
            format!("{}: {}", at(origin, *span), what.describe(reason))
        }
    }
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path)
        .map_err(|error| format!("{}: {error}", path.display()))
}

fn load_host(
    dir: &Path,
    declarations: &mut Declarations,
    files: &mut Files,
) -> Result<(), String> {
    let commands = dir.join("commands.fipe");
    let mut modules = Vec::new();
    let entries = fs::read_dir(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "fipe") && path != commands
        {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string();
            let text = read(&path)?;
            modules.push((stem, path, text));
        }
    }
    // A module the command namespace uses must be declared first.
    modules.sort();
    for (stem, path, text) in modules {
        declarations.module(&stem, &text).map_err(|errors| {
            format!("host module {stem}: {} errors", errors.len())
        })?;
        files.push_origin(Origin::Host(stem), Some(path.clone()), text);
    }
    if commands.exists() {
        let text = read(&commands)?;
        declarations.commands(&text).map_err(|errors| {
            format!("host commands: {} errors", errors.len())
        })?;
        files.push_origin(Origin::Commands, Some(commands), text);
    }
    Ok(())
}

/// Bare roots beside the program and explicit children beside each owner.
fn load_uses(
    directory: &Path,
    owner_path: &Path,
    home: &str,
    module: &fipe::ast::Module,
    modules: &mut Vec<(String, String)>,
    files: &mut Files,
    declarations: &Declarations,
) -> Result<(), String> {
    for (stem, _) in fipe::resolve::imported_modules(module) {
        if !stem.starts_with("self.")
            && declarations.get_module(&stem).is_some()
        {
            continue;
        }
        let path = stem.strip_prefix("self.").map_or_else(
            || directory.join(format!("{stem}.fipe")),
            |child| owner_path.with_extension("").join(format!("{child}.fipe")),
        );
        let Some(stem) = fipe::resolve::module_key(Some(home), &stem) else {
            continue;
        };
        if !path.exists() {
            continue;
        }
        if modules.iter().any(|(loaded, _)| loaded == &stem) {
            continue;
        }
        let text = read(&path)?;
        let file = parse_partial(lex(&text));
        modules.push((stem.clone(), text.clone()));
        files.push_origin(Origin::File(stem.clone()), Some(path.clone()), text);
        load_uses(
            directory,
            &path,
            &stem,
            &file,
            modules,
            files,
            declarations,
        )?;
    }
    Ok(())
}
