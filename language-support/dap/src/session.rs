//! The session: one program, launched, run, stopped, stepped and
//! inspected.
//!
//! States: waiting for `launch`, launched, then the program's own
//! phase (running, stopped, faulted, ended) until `disconnect`.
#![deny(clippy::wildcard_enum_match_arm)]

use crate::{
    debuggee::{Debuggee, Phase, THREAD},
    lines::Files,
    protocol::{diagnostic, Outgoing},
    replay::Replay,
    run::Host,
};
use fipe_admit::admit::{
    AcquireError, CheckedDeclarations, CheckedReport, Executable, Limits,
    PrepareError, ProducerLimits, RunError,
};
use fipe_ast::ast;
use fipe_base::{
    error::{cli, hst, Entry},
    token::Source,
};
use fipe_check::check;
use fipe_host::{display_path, Environment, SourceProfile, TimeGroups};
use fipe_host_runner::{Graph, PrepareProfile};
use fipe_lex::lex::lex;
use fipe_parse::parse::parse_partial;
use fipe_semantic::{
    decl::{self, Declarations},
    resolve,
    resolve::Origin,
};
use serde_json::{json, Value};
use std::{
    collections::{btree_map, BTreeMap},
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
    /// References issued by stackTrace for this launch, by namespace.
    sources: BTreeMap<usize, i32>,
    /// A new launch must never reuse a reference from an earlier frame.
    last_source: i32,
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
    ///
    /// ```
    /// use fipe_dap::session::Session;
    /// use serde_json::json;
    /// let mut session = Session::default();
    /// session.handle(&json!({"seq": 9, "type": "request", "command": "stackTrace"}));
    /// let response = &session.out.messages[0];
    /// assert_eq!(response["request_seq"], 9);
    /// assert_eq!(response["message"], "error[CLI091] cli.dap.launch: no program is launched");
    /// ```
    pub fn handle(&mut self, request: &Value) -> Control {
        if !request.is_object() || request["type"] != "request" {
            self.malformed(&diagnostic(
                &cli::DAP_REQUEST,
                "a message the adapter reads is a request object",
            ));
            return Control::Continue;
        }
        let Some(command) = request["command"].as_str() else {
            self.out.respond(
                request,
                Err(diagnostic(&cli::DAP_COMMAND, "a request needs a command")),
            );
            return Control::Continue;
        };
        self.request(request, command)
    }

    /// Dispatch a request with a command and answer under its original id.
    fn request(&mut self, request: &Value, command: &str) -> Control {
        let arguments = &self.incoming(command, &request["arguments"]);
        let result = match command {
            "initialize" => Ok(self.initialize(arguments)),
            "launch" => match launch(arguments) {
                Ok(debuggee) => {
                    self.debuggee = Some(Box::new(debuggee));
                    self.sources.clear();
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
            "stepBack" | "reverseContinue" => self
                .with(|debuggee| debuggee.back(command).map(|()| Value::Null)),
            "pause" => self.with(|debuggee| {
                if debuggee.running() {
                    debuggee.pause();
                    Ok(Value::Null)
                } else {
                    Err(diagnostic(
                        &cli::DAP_NOT_RUNNING,
                        "the program is not running",
                    ))
                }
            }),
            "stackTrace" => self.stack_trace(),
            "source" => self.source(arguments),
            "scopes" | "variables" | "evaluate" | "exceptionInfo" => {
                self.inspect(command, arguments)
            }
            "terminate" => match self.debuggee.as_mut() {
                // The run ends; the session stays for `disconnect`.
                Some(debuggee) => {
                    self.out.respond(request, Ok(Value::Null));
                    debuggee.terminate(&mut self.out);
                    return Control::Continue;
                }
                None => Err(no_program()),
            },
            "disconnect" => {
                self.out.respond(request, Ok(Value::Null));
                self.debuggee = None;
                self.sources.clear();
                return Control::Exit;
            }
            _ => Err(diagnostic(
                &cli::DAP_UNSUPPORTED,
                format_args!("unsupported: {command}"),
            )),
        };
        let result = result.map(|mut body| {
            self.outgoing(command, &mut body);
            body
        });
        self.out.respond(request, result);
        Control::Continue
    }

    /// Note how the client counts; what the adapter supports.
    fn initialize(&mut self, arguments: &Value) -> Value {
        self.lines_from_zero =
            arguments["linesStartAt1"].as_bool() == Some(false);
        self.columns_from_zero =
            arguments["columnsStartAt1"].as_bool() == Some(false);
        json!({
            "supportsConfigurationDoneRequest": true,
            "supportsBreakpointLocationsRequest": true,
            "supportsExceptionInfoRequest": true,
            "supportsTerminateRequest": true,
            "supportsStepBack": true,
        })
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

    fn stack_trace(&mut self) -> Result<Value, String> {
        let debuggee = self.debuggee.as_ref().ok_or_else(no_program)?;
        let mut frames = Vec::new();
        for (namespace, mut frame) in debuggee.stack_sites() {
            if debuggee.recorded(namespace).is_some() {
                let reference = match self.sources.entry(namespace) {
                    btree_map::Entry::Occupied(entry) => *entry.get(),
                    btree_map::Entry::Vacant(entry) => {
                        let Some(id) = self.last_source.checked_add(1) else {
                            return Err(diagnostic(
                                &cli::DAP_SOURCE_LIMIT,
                                "no source references remain in this session",
                            ));
                        };
                        self.last_source = id;
                        *entry.insert(self.last_source)
                    }
                };
                frame["source"]["sourceReference"] = json!(reference);
            }
            frames.push(frame);
        }
        Ok(json!({ "totalFrames": frames.len(), "stackFrames": frames }))
    }

    fn source(&self, arguments: &Value) -> Result<Value, String> {
        let debuggee = self.debuggee.as_ref().ok_or_else(no_program)?;
        let reference = &arguments["sourceReference"];
        let text = self
            .sources
            .iter()
            .find(|(_, id)| Some(i64::from(**id)) == reference.as_i64())
            .and_then(|(&namespace, _)| debuggee.recorded(namespace))
            .ok_or_else(|| {
                diagnostic(
                    &cli::DAP_SOURCE,
                    format_args!("no text for sourceReference {reference}"),
                )
            })?;
        Ok(json!({ "content": text }))
    }

    /// Answer a request for `scopes`, `variables`, `evaluate` or `exceptionInfo`.
    fn inspect(
        &mut self,
        command: &str,
        arguments: &Value,
    ) -> Result<Value, String> {
        match command {
            "scopes" => {
                let frame = frame(arguments).ok_or_else(|| {
                    diagnostic(&cli::DAP_FRAME_ID, "scopes needs a frameId")
                })?;
                self.with(|debuggee| {
                    debuggee.frame(frame)?;
                    Ok(json!({ "scopes": debuggee.scopes(frame) }))
                })
            }
            "variables" => {
                let reference =
                    arguments["variablesReference"].as_u64().unwrap_or(0);
                self.with(|debuggee| {
                    debuggee.variables(reference).ok_or_else(|| {
                        diagnostic(
                            &cli::DAP_VARIABLES,
                            format_args!("no variables behind {reference}"),
                        )
                    })
                })
            }
            "evaluate" => {
                let expression =
                    arguments["expression"].as_str().unwrap_or_default();
                let frame = if arguments["frameId"].is_null() {
                    0
                } else {
                    frame(arguments).ok_or_else(|| {
                        diagnostic(&cli::DAP_FRAME_ID, "frameId is not a frame")
                    })?
                };
                self.with(|debuggee| {
                    debuggee.frame(frame)?;
                    debuggee.evaluate(expression, frame)
                })
            }
            "exceptionInfo" => self.with(|debuggee| {
                debuggee.exception().ok_or_else(|| {
                    diagnostic(
                        &cli::DAP_NO_FAULT,
                        "the program did not stop on a Fault",
                    )
                })
            }),
            _ => unreachable!("not an inspection: {command}"),
        }
    }

    /// Report a frame the adapter could not read and continue the session.
    ///
    /// ```
    /// use fipe_dap::session::Session;
    /// use fipe_dap::protocol::{read_with_entry, Incoming};
    /// let mut session = Session::default();
    /// let mut input = &b"X: 0\n\n"[..];
    /// if let Some(Incoming::Malformed(why)) = read_with_entry(&mut input).unwrap() {
    ///     session.malformed(&why);
    /// }
    /// assert_eq!(session.out.messages[0]["body"]["category"], "important");
    /// ```
    pub fn malformed(&mut self, why: &str) {
        self.out.event(
            "output",
            json!({
                "category": "important",
                "output": format!("ignored a malformed message: {}\n", decl::visible(why)),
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
                    if let Some(Value::Array(all)) =
                        arguments.get_mut("breakpoints")
                    {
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

    /// Run the program on until it stops, Faults or ends, waiting on
    /// a parked host call rather than polling it.
    pub fn settle(&mut self) {
        while self.running() {
            self.advance(usize::MAX);
            if let Some(debuggee) = self.debuggee.as_ref() {
                debuggee.wait();
            }
        }
    }

    /// For tests: checkpoints of the program at its first and every `each`th
    /// arrival at a line, whatever the clock says.
    #[doc(hidden)]
    pub fn checkpoint_each(&mut self, each: usize) {
        if let Some(debuggee) = self.debuggee.as_mut() {
            debuggee.checkpoint_each(each);
        }
    }

    /// How long the request loop may wait for a request before
    /// advancing a running program whose host call is parked; `None`
    /// when it is not running or not parked.
    #[must_use]
    pub fn park_timeout(&self) -> Option<std::time::Duration> {
        self.debuggee
            .as_ref()
            .filter(|debuggee| debuggee.running())
            .and_then(|debuggee| debuggee.park_timeout())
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
        self.debuggee
            .as_mut()
            .map_or_else(|| Err(no_program()), |debuggee| act(debuggee))
    }
}

fn no_program() -> String {
    diagnostic(&cli::DAP_LAUNCH, "no program is launched")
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
            // Keep zero for a client position that cannot be shifted.
            value[key] = json!(number.checked_add(by).unwrap_or(0).max(0));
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

fn launch_error(entry: &Entry, detail: impl std::fmt::Display) -> String {
    format!("launch: {}", diagnostic(entry, detail))
}

/// Check the program `launch` names and admit and begin its run on the
/// checked machine; a refusal fails the launch before any effect, in
/// `fipe run`'s words. Arguments: `program`
/// (a path), `hostProfile` (`legacy`, the default, `standard` or
/// `none`: which host declarations and library the program is checked
/// against, as `fipe run --host-profile` selects them), `host` (Legacy
/// only: a directory of host declaration files: `commands.fipe` is the
/// command namespace, every other file a module by its stem; the std
/// host's own without one), `trace` (a trace fixture to replay; without
/// one the std host answers live, under `cwd`, `allowWrite`, `args` and
/// `input`), `budget` (units; without one the run is unbounded) and
/// `stopOnEntry`.
fn launch(arguments: &Value) -> Result<Debuggee, String> {
    let budget = match &arguments["budget"] {
        Value::Null => None,
        budget @ (Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_)
        | Value::Object(_)) => Some(budget.as_u64().ok_or_else(|| {
            launch_error(
                &cli::DAP_BUDGET,
                format_args!(
                    "the budget is a natural number of units, not {budget}"
                ),
            )
        })?),
    };
    let profile = match &arguments["hostProfile"] {
        Value::Null => SourceProfile::Legacy,
        Value::String(name) if name == "legacy" => SourceProfile::Legacy,
        Value::String(name) if name == "standard" => SourceProfile::Standard,
        Value::String(name) if name == "none" => SourceProfile::None,
        other @ (Value::Bool(_)
        | Value::Number(_)
        | Value::String(_)
        | Value::Array(_)
        | Value::Object(_)) => {
            return Err(launch_error(
                &cli::DAP_SOURCES,
                format_args!(
                    "hostProfile is legacy, standard or none, not {other}"
                ),
            ))
        }
    };
    if !arguments["hostProfile"].is_null() && !arguments["host"].is_null() {
        return Err(launch_error(
            &cli::DAP_HOST_SOURCES,
            "host and hostProfile are not accepted together",
        ));
    }
    let path = arguments["program"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| launch_error(&cli::DAP_PROGRAM, "no program"))?;
    let (report, files, declarations) = if profile == SourceProfile::Legacy {
        check_legacy(arguments, &path)?
    } else {
        check_in(&path, profile)?
    };
    let report = report.map_err(|error| {
        format!(
            "{} is refused by the checker: {}",
            display_path(&path),
            error.diagnostic()
        )
    })?;
    let errors = report.diagnostics();
    if let Some(first) = errors.first() {
        return Err(format!(
            "{} does not check: {} diagnostic{}, the first {}",
            display_path(&path),
            errors.len(),
            if errors.len() == 1 { "" } else { "s" },
            describe(first, &files)
        ));
    }
    let code = report.into_executable().ok_or_else(|| {
        launch_error(
            &cli::DAP_DEFECT,
            "a report without diagnostics has no executable",
        )
    })?;
    let (host, input) = if let Some(trace) = arguments["trace"].as_str() {
        let replay =
            Replay::parse(&read(Path::new(trace), &cli::DAP_TRACE_READ)?)?;
        (
            Host::Replay(replay, checked_declarations(&declarations)?),
            None,
        )
    } else {
        let (host, input) = live(arguments, profile)?;
        // Legacy always binds the std host's own checked declarations.
        // Other profiles bind the declarations used to check the program.
        let checked_declarations = if profile == SourceProfile::Legacy {
            fipe_host::checked_declarations()
        } else {
            checked_declarations(&declarations)?
        };
        (Host::Live(Box::new(host), checked_declarations), input)
    };
    Debuggee::new(&code, files, host, input, budget).map_err(
        |error| match error {
            AcquireError::Refused(error) => not_admitted(&path, &error),
            AcquireError::Reader(reason) => {
                format!("launch: {}: {reason}", reason.entry().label())
            }
        },
    )
}

/// What the checker made of a launched program, its sources and the
/// host declarations it was checked against.
type Checked = (Result<CheckedReport, PrepareError>, Files, Declarations);

/// Check `path` under Legacy: the std host's declarations or `host`'s,
/// and the file modules it uses beside it.
fn check_legacy(arguments: &Value, path: &Path) -> Result<Checked, String> {
    let text = read(path, &hst::READ)?;
    let mut files = Files::default();
    files.push_origin(Origin::This, Some(path.to_path_buf()), text.clone());
    let mut declarations = Declarations::new();
    if let Some(host) = arguments["host"].as_str() {
        load_host(Path::new(host), &mut declarations, &mut files)?;
    } else {
        declarations = fipe_host::declarations();
        push_declarations(&mut files, fipe_host::sources());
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
        path,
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
    );
    Ok((report, files, declarations))
}

/// Check `path` under a profile with a library, as `fipe run` does: its
/// file modules discovered by [`Graph::read_in`], checked over the
/// profile's prepared `std`.
fn check_in(path: &Path, profile: SourceProfile) -> Result<Checked, String> {
    let graph =
        Graph::read_in(path, profile).map_err(|error| error.to_string())?;
    let prepared = profile.prepared().ok_or_else(|| {
        launch_error(&cli::DAP_DEFECT, "a host profile without a library")
    })?;
    let (entry, _) = graph.entry();
    let mut files = Files::default();
    files.push_origin(
        Origin::This,
        Some(entry.path().to_path_buf()),
        entry.text().to_string(),
    );
    push_declarations(&mut files, profile.declaration_sources());
    let mut modules = Vec::new();
    for (file, _) in graph.files() {
        modules.push((file.stem().to_string(), file.text().to_string()));
        files.push_origin(
            Origin::File(file.stem().to_string()),
            Some(file.path().to_path_buf()),
            file.text().to_string(),
        );
    }
    for (name, text) in prepared.sources() {
        files.push_origin(
            Origin::File(String::from(name)),
            None,
            String::from(text),
        );
    }
    let report = Executable::check_prepared_script(
        entry.text(),
        entry.stem(),
        modules,
        &prepared,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    );
    Ok((report, files, profile.declarations()))
}

/// Add host declaration files by namespace, `commands` the command
/// namespace.
fn push_declarations(files: &mut Files, sources: &[(&str, &str)]) {
    for (name, text) in sources {
        let origin = if *name == "commands" {
            Origin::Commands
        } else {
            Origin::Host(String::from(*name))
        };
        files.push_origin(origin, None, String::from(*text));
    }
}

/// Check `declarations` before building the host's offers.
fn checked_declarations(
    declarations: &Declarations,
) -> Result<CheckedDeclarations, String> {
    CheckedDeclarations::check(declarations, &[], Limits::default()).map_err(
        |error| {
            format!("launch: the host declarations: {}", error.diagnostic())
        },
    )
}

/// The std host live and the host input `input` holds. Legacy runs
/// under `launch`'s `cwd` and `allowWrite` with `args` as `cli.args`.
/// Standard and None build the host as `fipe run` does: no write roots;
/// Standard supplies and grants `args` to `env.args` and grants every
/// clock, and None takes no arguments.
fn live(
    arguments: &Value,
    profile: SourceProfile,
) -> Result<(fipe_host::Host, Option<String>), String> {
    let strings = |key: &str| -> Result<Vec<String>, String> {
        match &arguments[key] {
            Value::Null => Ok(Vec::new()),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.as_str().map(String::from).ok_or_else(|| {
                        launch_error(
                            &cli::DAP_ITEM,
                            format_args!("{key} holds strings, not {item}"),
                        )
                    })
                })
                .collect(),
            other @ (Value::Bool(_)
            | Value::Number(_)
            | Value::String(_)
            | Value::Object(_)) => Err(launch_error(
                &cli::DAP_LIST,
                format_args!("{key} is a list, not {other}"),
            )),
        }
    };
    let allow: Vec<PathBuf> = strings("allowWrite")?
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let refused = |entry: &Entry, what: &str| {
        let name = if profile == SourceProfile::Standard {
            "standard"
        } else {
            "none"
        };
        Err(launch_error(
            entry,
            format_args!("{what} with hostProfile {name}"),
        ))
    };
    let host = match profile {
        SourceProfile::Legacy => {
            let cwd = arguments["cwd"].as_str().unwrap_or(".");
            let policy = fipe_host::Policy::new(Path::new(cwd), &allow)
                .map_err(|error| {
                    launch_error(
                        &cli::DAP_WRITE_ROOTS,
                        format_args!("the write roots: {error}"),
                    )
                })?;
            fipe_host::Host::new(policy).with_args(strings("args")?)
        }
        SourceProfile::Standard | SourceProfile::None if !allow.is_empty() => {
            return refused(
                &cli::DAP_ALLOW_WRITE,
                "allowWrite is not accepted",
            );
        }
        SourceProfile::Standard => {
            let mut environment = Environment::new()
                .with_args(strings("args")?)
                .map_err(|error| {
                    format!(
                        "launch: the script's arguments: {}",
                        error.diagnostic()
                    )
                })?;
            environment.grants.args = true;
            fipe_host::Host::new(fipe_host::Policy::none())
                .with_environment(environment)
                .with_time(STANDARD_TIME)
        }
        SourceProfile::None => {
            if !strings("args")?.is_empty() {
                return refused(
                    &cli::DAP_ARGUMENTS,
                    "script arguments are not accepted",
                );
            }
            fipe_host::Host::new(fipe_host::Policy::none())
        }
    };
    let input = match &arguments["input"] {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other @ (Value::Bool(_)
        | Value::Number(_)
        | Value::Array(_)
        | Value::Object(_)) => {
            return Err(launch_error(
                &cli::DAP_INPUT,
                format_args!("input is text, not {other}"),
            ))
        }
    };
    Ok((host, input))
}

/// The clocks `fipe run` grants under Standard.
const STANDARD_TIME: TimeGroups = TimeGroups {
    monotonic: true,
    wall: true,
    timer: true,
};

/// A run Core's gate refused, with the program path as run context.
fn not_admitted(path: &Path, error: &RunError) -> String {
    // Core's locator does not prove which source file contains the span.
    format!(
        "the run is not admitted for {}: {}",
        display_path(path),
        error.diagnostic()
    )
}

/// A check error in words: where it is and the pipeline crates' own words
/// for what it is.
fn describe(error: &check::Error, files: &Files) -> String {
    let (origin, span, message) = error.diagnostic();
    let message = decl::visible(&message);
    let Some((name, text)) = files.source(&origin) else {
        return format!("diagnostic source unavailable: {message}");
    };
    let (line, column) = Source::new(text).line_col(span.start);
    if origin == Origin::This {
        format!("at {line}:{column}: {message}")
    } else {
        format!("in {} at {line}:{column}: {message}", decl::visible(name))
    }
}

fn read(path: &Path, entry: &Entry) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| {
        format!(
            "{}: {}",
            display_path(path),
            diagnostic(entry, format_args!("cannot read: {error}"))
        )
    })
}

fn declaration_errors(errors: &[decl::Error], text: &str) -> String {
    let count = errors.len();
    let Some(first) = errors.first() else {
        return format!("{count} errors");
    };
    let (site, message) = first.diagnostic(text);
    let at = site.map_or_else(String::new, |span| {
        let (line, column) = Source::new(text).line_col(span.start);
        format!(" at {line}:{column}")
    });
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} error{plural}, the first{at}: {message}")
}

fn load_host(
    dir: &Path,
    declarations: &mut Declarations,
    files: &mut Files,
) -> Result<(), String> {
    let commands = dir.join("commands.fipe");
    let mut modules = Vec::new();
    let entries = fs::read_dir(dir).map_err(|error| {
        format!(
            "{}: {}",
            display_path(dir),
            diagnostic(&cli::DAP_HOST_DIRECTORY, error)
        )
    })?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "fipe") && path != commands
        {
            let stem = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_string();
            let text = read(&path, &cli::DAP_HOST_READ)?;
            modules.push((stem, path, text));
        }
    }
    // A module the command namespace uses must be declared first.
    modules.sort();
    for (stem, path, text) in modules {
        declarations.module(&stem, &text).map_err(|errors| {
            format!(
                "host module {}: {}",
                decl::visible(&stem),
                declaration_errors(&errors, &text)
            )
        })?;
        files.push_origin(Origin::Host(stem), Some(path.clone()), text);
    }
    if commands.exists() {
        let text = read(&commands, &cli::DAP_HOST_READ)?;
        declarations.commands(&text).map_err(|errors| {
            format!("host commands: {}", declaration_errors(&errors, &text))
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
    module: &ast::Module,
    modules: &mut Vec<(String, String)>,
    files: &mut Files,
    declarations: &Declarations,
) -> Result<(), String> {
    for (stem, _) in resolve::imported_modules(module) {
        if !stem.starts_with("self.")
            && declarations.get_module(&stem).is_some()
        {
            continue;
        }
        let path = stem.strip_prefix("self.").map_or_else(
            || directory.join(format!("{stem}.fipe")),
            |child| owner_path.with_extension("").join(format!("{child}.fipe")),
        );
        let Some(stem) = resolve::module_key(Some(home), &stem) else {
            continue;
        };
        if !path.exists() {
            continue;
        }
        if modules.iter().any(|(loaded, _)| loaded == &stem) {
            continue;
        }
        let text = read(&path, &hst::READ)?;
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

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
