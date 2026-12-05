//! A launched program under the adapter: its machine, the stops it
//! takes, breakpoints, stepping and what each stop shows.
//!
//! Every stop is one the checked machine took
//! (`CheckedMachine::next_stop`) after Core admitted the run; the
//! adapter only decides which of them the client sees. Its host calls
//! are dispatched to the entries of a [`Host`]'s profile: a trace
//! replayed, or the std host live.
use crate::{
    inspect::{self, Item, References},
    lines::{self, Files, Pipe},
    protocol::Outgoing,
    run::{self, Called, Host, Run},
};
use fipe_admit::admit::{self, AcquireError, Executable, RunView};
use fipe_embed::embed::Request;
use fipe_hir::hir::{Kind, Tables};
use fipe_host_runner::exit_code;
use fipe_value::value::{structural::show, Prelude, Value};
use fipe_vm::vm::{self, Fault, Frame, Stop};
use serde_json::{json, Value as Json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
    time::Duration,
};

/// The one thread a run has.
pub const THREAD: u64 = 1;

/// How the run goes on when resumed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// To a breakpoint or the end; `entry` stops at the first stop.
    Continue { entry: bool },
    /// To the next stage or line in this frame or a caller.
    Next(Place),
    /// As `Next`, or into a callee's body.
    StepIn(Place),
    /// Back into the caller.
    StepOut { depth: usize },
}

/// Where a step started: its frame depth, line and pipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Place {
    depth: usize,
    line: Option<(usize, usize)>,
    pipe: Option<usize>,
}

/// Where the program is.
#[derive(Debug)]
pub enum Phase {
    /// Launched, not yet configured.
    Idle,
    Running,
    /// At a stop the client sees.
    Stopped,
    /// On a Fault; the machine has ended the run.
    Faulted(Fault),
    Ended,
}

/// Named items a scope shows.
type Named = Vec<(String, Item)>;

/// A breakpoint: on a line, or on the mark of one pipe.
#[derive(Clone, Debug)]
struct Breakpoint {
    id: u64,
    namespace: String,
    line: usize,
    pipe: Option<usize>,
}

/// What the run last did at each pipe: the value it fed the pipe, the
/// value the pipe gave, and whether that value is the latest.
#[derive(Debug, Default)]
struct PipeState {
    input: Option<Value>,
    output: Option<Value>,
    locked: bool,
    done: bool,
}

/// What the adapter follows of one body frame: which frame it is, the
/// line and pipe it is at, and where it has stopped.
///
/// A line is arrived at once per frame each time the frame moves onto
/// it: a node announced again (a compound node at its join, after its
/// body ran) is not an arrival.
#[derive(Debug)]
struct Track {
    body: usize,
    /// The positions it stopped before. Control in a body only goes
    /// forward, so a position seen again is a new frame of that body.
    positions: BTreeSet<(usize, usize)>,
    /// The nodes it stopped at.
    nodes: BTreeSet<usize>,
    line: Option<(usize, usize)>,
    pipe: Option<usize>,
}

impl Track {
    const fn new(body: usize, line: Option<(usize, usize)>) -> Self {
        Self {
            body,
            positions: BTreeSet::new(),
            nodes: BTreeSet::new(),
            line,
            pipe: None,
        }
    }
}

/// An admitted program and its run.
pub struct Debuggee {
    files: Files,
    /// The begun run on its checked machine, with its host.
    run: Box<dyn Run>,
    /// Whether the std host answers live: its bytes are the output.
    live: bool,
    pipes: Vec<Pipe>,
    pub phase: Phase,
    mode: Mode,
    pause: bool,
    /// The trace line of the host call the host parked, waiting for
    /// its reply.
    parked: Option<String>,
    breakpoints: Vec<Breakpoint>,
    next_id: u64,
    /// The trace so far: one line per host call with its reply.
    effects: Vec<String>,
    /// The last value written under each node.
    seen: BTreeMap<usize, Value>,
    states: BTreeMap<usize, PipeState>,
    /// Each body frame's line and pipe, outermost first.
    tracks: Vec<Track>,
    /// The node of the stop the client sees.
    current: Option<usize>,
    /// How many of the machine's main-line values were sent.
    sent_lines: usize,
    references: References,
}

impl std::fmt::Debug for Debuggee {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Debuggee")
            .field("live", &self.live)
            .field("phase", &self.phase)
            .finish_non_exhaustive()
    }
}

impl Debuggee {
    /// A program admitted and begun under a budget, its host calls
    /// answered by `host`'s profile, its last line applied to `input`
    /// when it takes text or bytes. Nothing runs before
    /// [`Debuggee::start`].
    ///
    /// # Errors
    /// Core's refusal of the run, or input its spot cannot take, before
    /// any effect.
    pub fn new(
        code: &Executable,
        files: Files,
        host: Host,
        input: Option<String>,
        budget: Option<u64>,
    ) -> Result<Self, AcquireError<String>> {
        let live = matches!(host, Host::Live(..));
        let run = run::begin(code, host, input, budget)?;
        let pipes = {
            let view = installed(run.machine());
            lines::pipes(view.tables(), &files)
        };
        Ok(Self {
            files,
            run,
            live,
            pipes,
            phase: Phase::Idle,
            mode: Mode::Continue { entry: false },
            pause: false,
            parked: None,
            breakpoints: Vec::new(),
            next_id: 0,
            effects: Vec::new(),
            seen: BTreeMap::new(),
            states: BTreeMap::new(),
            tracks: Vec::new(),
            current: None,
            sent_lines: 0,
            references: References::default(),
        })
    }

    /// The installed code's tables and bodies.
    fn view(&self) -> RunView<'_> {
        installed(self.run.machine())
    }

    /// Start the run: to a breakpoint, or to the first stop when
    /// `entry`.
    pub fn start(&mut self, entry: bool) {
        self.mode = Mode::Continue { entry };
        self.phase = Phase::Running;
    }

    /// Whether the run goes on without the client.
    #[must_use]
    pub const fn running(&self) -> bool {
        matches!(self.phase, Phase::Running)
    }

    /// Ask a running program to stop at its next stop.
    pub const fn pause(&mut self) {
        self.pause = true;
    }

    /// How long the adapter may wait for requests before advancing a
    /// run whose host call is parked; `None` when none is.
    #[must_use]
    pub fn park_timeout(&self) -> Option<Duration> {
        self.run.park_timeout()
    }

    /// Block until a parked host call may be ready; at once when none
    /// is parked.
    pub fn wait(&self) {
        self.run.wait();
    }

    /// End the run at the client's request: abandon the owed call, stop
    /// and join the host's work, then `exited` (code 1) and
    /// `terminated`. An ended run stays ended.
    pub fn terminate(&mut self, out: &mut Outgoing) {
        if matches!(self.phase, Phase::Ended) {
            return;
        }
        self.parked = None;
        self.run.terminate();
        self.send_sink(out);
        self.end(out);
    }

    /// The live host's running engine jobs; zero under a replay.
    #[cfg(test)]
    pub(crate) fn physical(&mut self) -> usize {
        self.run.live().map_or(0, |(host, _)| host.physical())
    }

    /// Resume a stopped run by `command`: `continue`, `next`, `stepIn`
    /// or `stepOut`.
    ///
    /// # Errors
    /// When the run is not stopped at a stop it can leave.
    pub fn resume(&mut self, command: &str) -> Result<(), String> {
        if !matches!(self.phase, Phase::Stopped) {
            return Err(String::from("the program is not stopped"));
        }
        let place = self.place();
        self.mode = match command {
            "continue" => Mode::Continue { entry: false },
            "next" => Mode::Next(place),
            "stepIn" => Mode::StepIn(place),
            _ => Mode::StepOut { depth: place.depth },
        };
        self.references.clear();
        self.phase = Phase::Running;
        Ok(())
    }

    /// Where the client sees the run: its depth, line and pipe.
    fn place(&self) -> Place {
        let depth = self.depth();
        let track = depth.checked_sub(1).and_then(|at| self.tracks.get(at));
        Place {
            depth,
            line: track.and_then(|track| track.line),
            pipe: track.and_then(|track| track.pipe),
        }
    }

    /// How many body frames the run has.
    fn depth(&self) -> usize {
        self.visible_bodies().count()
    }

    /// Run on for at most `stops` stops, sending what the client sees.
    ///
    /// Output events: `stdout` and `stderr` carry the program's output,
    /// each top-level line's value by the conformance host's policy
    /// (`tests/fixtures/host/commands.fipe`) under a replay, or the
    /// std host's bytes live; `console` carries the trace's lines, each
    /// host call with its reply and then the run's value or Fault, as
    /// `tests/fixtures/traces/README.md` states them.
    ///
    /// A parked host call is polled once: not ready, the run stays
    /// running and this returns; a pause asked meanwhile stops the run
    /// first, and the reply waits for the resume.
    pub fn advance(&mut self, stops: usize, out: &mut Outgoing) {
        for _ in 0..stops {
            if !self.running() {
                return;
            }
            if self.pause {
                self.pause = false;
                self.stopped("pause", &[], out);
                return;
            }
            if self.parked.is_some() {
                let Some(reply) = self.run.poll() else {
                    return;
                };
                let line = self.parked.take().unwrap_or_default();
                self.called(line, reply, out);
                continue;
            }
            let stop = match self.run.next_stop() {
                Ok(stop) => stop,
                Err(error) => {
                    self.defect(&error, out);
                    return;
                }
            };
            self.send_lines(out);
            match stop {
                Stop::Before(node) => self.at(node, None, out),
                Stop::After(node, value) => self.at(node, Some(value), out),
                Stop::Request(request) => self.call(&request, out),
                Stop::Done(Ok(value)) => {
                    let line = {
                        let view = self.view();
                        format!("value {}\n", show(&value, view.tables()))
                    };
                    let code = match self.run.live() {
                        None => 0,
                        Some((host, machine)) => {
                            let view = installed(machine);
                            host.sink.ending(
                                &value,
                                machine.lines(),
                                view.tables(),
                            );
                            exit_code(&Ok(value), view.tables())
                        }
                    };
                    self.send_sink(out);
                    output(out, "console", &line);
                    out.event("exited", json!({ "exitCode": code }));
                    out.event("terminated", Json::Null);
                    self.phase = Phase::Ended;
                }
                Stop::Done(Err(fault)) => {
                    let description = self.located(&fault);
                    // The conformance host writes a Fault to the error
                    // output; the trace ends with it.
                    output(out, "console", &format!("{description}\n"));
                    output(out, "stderr", &format!("{description}\n"));
                    out.event(
                        "stopped",
                        json!({
                            "reason": "exception",
                            "description": description,
                            "text": fault.reason.describe(self.view().tables()),
                            "threadId": THREAD,
                            "allThreadsStopped": true,
                        }),
                    );
                    self.phase = Phase::Faulted(fault);
                }
            }
        }
    }

    /// Send the values of the top-level lines that ended since the last
    /// stop: `()` and `Nothing` write nothing, `Just v` and `Ok v` write
    /// `v` and `Err e` writes `e` to `stderr`, anything else itself.
    fn send_lines(&mut self, out: &mut Outgoing) {
        let count = self.run.machine().lines().len();
        if count <= self.sent_lines {
            return;
        }
        if let Some((host, machine)) = self.run.live() {
            let view = installed(machine);
            host.sink.lines(machine.lines(), view.tables());
            drop(view);
            self.sent_lines = count;
            self.send_sink(out);
            return;
        }
        let machine = self.run.machine();
        let view = installed(machine);
        let tables = view.tables();
        let prelude = Prelude::new(tables);
        for (_, value) in &machine.lines()[self.sent_lines..] {
            let (category, value) = match value {
                Value::Record(record)
                    if Some(record.meaning) == prelude.maybe =>
                {
                    match record.fields.first() {
                        Some(value) => ("stdout", value),
                        None => continue,
                    }
                }
                Value::Record(record)
                    if Some(record.meaning) == prelude.result =>
                {
                    let category = if record.constructor == 0 {
                        "stdout"
                    } else {
                        "stderr"
                    };
                    (category, &record.fields[0])
                }
                value => ("stdout", value),
            };
            if *value != Value::Unit {
                output(out, category, &format!("{}\n", show(value, tables)));
            }
        }
        drop(view);
        self.sent_lines = count;
    }

    /// End a run that stopped on a Fault: it cannot go on.
    pub fn end(&mut self, out: &mut Outgoing) {
        out.event("exited", json!({ "exitCode": 1 }));
        out.event("terminated", Json::Null);
        self.phase = Phase::Ended;
    }

    /// Whether `frame` is a frame of the stop the client sees.
    ///
    /// # Errors
    /// When it is not.
    pub fn frame(&self, frame: usize) -> Result<(), String> {
        let count = if matches!(self.phase, Phase::Faulted(_)) {
            1
        } else {
            self.body_frames().len()
        };
        if frame < count {
            Ok(())
        } else {
            Err(format!("no frame {frame}"))
        }
    }

    /// Dispatch a host call to its profile entry, deliver the reply
    /// and send its trace line; a call the host parks sends its line
    /// when [`Debuggee::advance`] delivers the reply.
    fn call(&mut self, request: &Request, out: &mut Outgoing) {
        let line = call_line(request, self.view().tables());
        match self.run.call() {
            Ok(Called::Now(reply)) => self.called(line, Ok(reply), out),
            Ok(Called::Parked) => self.parked = Some(line),
            Err(error) => self.called(line, Err(error), out),
        }
    }

    /// Send a host call's trace `line` with the reply delivered, or end
    /// the run on the machine's refusal.
    fn called(
        &mut self,
        mut line: String,
        reply: Result<Result<Value, String>, admit::RunError>,
        out: &mut Outgoing,
    ) {
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.send_sink(out);
                self.defect(&error, out);
                return;
            }
        };
        {
            let view = self.view();
            match &reply {
                Ok(value) => {
                    write!(line, " -> {}", show(value, view.tables())).unwrap();
                }
                Err(message) => {
                    write!(line, " -> failure {message:?}").unwrap();
                }
            }
        }
        self.send_sink(out);
        output(out, "console", &format!("{line}\n"));
        self.effects.push(line);
    }

    /// End a run the machine refused to go on with after admission (a
    /// host reply or call it cannot take): a defect, not the program's
    /// Fault, so the run ends with it on `stderr`.
    fn defect(&mut self, error: &admit::RunError, out: &mut Outgoing) {
        output(
            out,
            "stderr",
            &format!("the run cannot continue: {error:?}\n"),
        );
        self.end(out);
    }

    /// Send the live host's output since the last stop as `stdout` and
    /// `stderr` events.
    fn send_sink(&mut self, out: &mut Outgoing) {
        let Some((host, _)) = self.run.live() else {
            return;
        };
        for (category, bytes) in [
            ("stdout", &mut host.sink.success),
            ("stderr", &mut host.sink.error),
        ] {
            if !bytes.is_empty() {
                output(out, category, &String::from_utf8_lossy(bytes));
                bytes.clear();
            }
        }
    }

    /// Record a stop before or after `node` and stop there when a
    /// breakpoint or the step asks to.
    fn at(&mut self, node: usize, value: Option<Value>, out: &mut Outgoing) {
        // Adapter nodes belong to their first creation site, not to a
        // new source arrival. Do not let them overwrite source/pipe state.
        if self
            .run
            .machine()
            .frames()
            .iter()
            .rev()
            .find_map(|frame| match frame {
                Frame::Body(frame) => {
                    Some(self.receiver_adapter_body(frame.body))
                }
                Frame::Native(_) => None,
            })
            .unwrap_or(false)
        {
            return;
        }
        let depth = self.depth();
        self.tracks.truncate(depth);
        let before = value.is_none();
        if let Some(value) = value {
            self.wrote(node, value);
        } else {
            self.entered(node);
        }
        let view = self.view();
        let tables = view.tables();
        let entry = &tables.nodes[node];
        // A node of another module run in this frame (a parameter's
        // default, say) is part of the line that called it.
        if self
            .frame_namespace(tables)
            .is_some_and(|at| at != entry.namespace)
        {
            return;
        }
        let name = &tables.namespaces[entry.namespace];
        let line = Some((
            entry.namespace,
            self.files.position(name, entry.span.start).0,
        ));
        let pipe =
            lines::pipe_of(node, tables, &self.pipes).map(|pipe| pipe.node);
        drop(view);
        let (line_entered, pipe_entered) =
            self.arrive(node, before, line, pipe);
        let hits: Vec<u64> = self
            .breakpoints
            .iter()
            .filter(|breakpoint| {
                breakpoint.pipe.map_or_else(
                    || {
                        line_entered
                            && line.is_some_and(|(namespace, line)| {
                                line == breakpoint.line
                                    && self.namespace(namespace)
                                        == breakpoint.namespace
                            })
                    },
                    |at| pipe_entered && pipe == Some(at),
                )
            })
            .map(|breakpoint| breakpoint.id)
            .collect();
        let step = match self.mode {
            Mode::Continue { entry } => entry.then_some("entry"),
            Mode::Next(place) => stepped(
                place,
                depth,
                before,
                line,
                pipe,
                line_entered,
                pipe_entered,
            )
            .then_some("step"),
            Mode::StepIn(place) => ((depth > place.depth && before)
                || stepped(
                    place,
                    depth,
                    before,
                    line,
                    pipe,
                    line_entered,
                    pipe_entered,
                ))
            .then_some("step"),
            Mode::StepOut { depth: from } => (depth < from).then_some("step"),
        };
        let reason = if hits.is_empty() {
            step
        } else {
            Some("breakpoint")
        };
        if let Some(reason) = reason {
            self.current = Some(node);
            self.stopped(reason, &hits, out);
        }
    }

    /// Follow the top body frame to a stop at `node` on `line` and
    /// `pipe`; whether the stop arrives at the line and at the pipe.
    fn arrive(
        &mut self,
        node: usize,
        before: bool,
        line: Option<(usize, usize)>,
        pipe: Option<usize>,
    ) -> (bool, bool) {
        let Some(&&vm::BodyFrame {
            body,
            block,
            statement,
            ..
        }) = self.body_frames().last()
        else {
            return (false, false);
        };
        let index = self.depth() - 1;
        let position = (block, statement);
        let new = self.tracks.get(index).is_none_or(|track| {
            track.body != body
                || (before && track.positions.contains(&position))
        });
        if new {
            // A function called from a line it is written on (a stage's
            // closure) runs as part of that line; a recursive call
            // arrives anew.
            let caller =
                index.checked_sub(1).and_then(|at| self.tracks.get(at));
            let inherited = caller
                .filter(|caller| caller.body != body)
                .and_then(|caller| caller.line);
            // A caller that never stopped here gets a track of no body.
            self.tracks
                .resize_with(index, || Track::new(usize::MAX, None));
            self.tracks.push(Track::new(body, inherited));
        }
        let track = &mut self.tracks[index];
        if before {
            track.positions.insert(position);
        }
        let fresh = track.nodes.insert(node);
        let line_entered = before && fresh && track.line != line;
        let pipe_entered = fresh && pipe.is_some() && track.pipe != pipe;
        // A node outside every pipe (a stage's piped value, say) leaves
        // the frame at its pipe; a new line leaves it.
        if line_entered {
            track.line = line;
            track.pipe = pipe;
        } else if pipe.is_some() {
            track.pipe = pipe;
        }
        (line_entered, pipe_entered)
    }

    /// A value written under `node`: the latest value there, a pipe's
    /// output, or a new input to the pipes it feeds.
    fn wrote(&mut self, node: usize, value: Value) {
        for pipe in self.pipes.iter().filter(|pipe| pipe.left == node) {
            let state = self.states.entry(pipe.node).or_default();
            if state.done {
                *state = PipeState::default();
            }
        }
        if self.pipes.iter().any(|pipe| pipe.node == node) {
            let state = self.states.entry(node).or_default();
            state.output = Some(value.clone());
            state.done = true;
        }
        self.seen.insert(node, value);
    }

    /// The run is about to run `node`: a pipe takes its input once.
    fn entered(&mut self, node: usize) {
        let Some(pipe) = self.pipes.iter().find(|pipe| pipe.node == node)
        else {
            return;
        };
        let input = self.seen.get(&pipe.left).cloned();
        let state = self.states.entry(node).or_default();
        if !state.locked {
            state.input = input;
            state.locked = true;
        }
    }

    fn stopped(&mut self, reason: &str, hits: &[u64], out: &mut Outgoing) {
        self.phase = Phase::Stopped;
        self.references.clear();
        let mut body = json!({
            "reason": reason,
            "threadId": THREAD,
            "allThreadsStopped": true,
        });
        if !hits.is_empty() {
            body["hitBreakpointIds"] = json!(hits);
        }
        out.event("stopped", body);
    }

    fn namespace(&self, index: usize) -> String {
        self.view().tables().namespaces[index].clone()
    }

    /// Replace the breakpoints of one source: a line, or a line and the
    /// column of a pipe mark on it. Returns each breakpoint's answer.
    pub fn set_breakpoints(
        &mut self,
        path: &Path,
        requested: &[Json],
    ) -> Vec<Json> {
        let Some(namespace) = self.files.named(path).map(str::to_string) else {
            return requested
                .iter()
                .map(|_| json!({ "verified": false, "message": "not a source of this program" }))
                .collect();
        };
        self.breakpoints
            .retain(|breakpoint| breakpoint.namespace != namespace);
        requested
            .iter()
            .map(|breakpoint| {
                let line = count(&breakpoint["line"]);
                let column = breakpoint["column"]
                    .is_u64()
                    .then(|| count(&breakpoint["column"]));
                self.breakpoint(&namespace, line, column)
            })
            .collect()
    }

    /// One breakpoint of a namespace: on the pipe mark at `line:column`,
    /// or on `line`; its answer.
    fn breakpoint(
        &mut self,
        namespace: &str,
        line: usize,
        column: Option<usize>,
    ) -> Json {
        self.next_id += 1;
        let id = self.next_id;
        if let Some(column) = column {
            let Some(pipe) = self.mark_at(namespace, line, column) else {
                return json!({
                    "id": id, "verified": false, "line": line,
                    "message": format!("no pipe mark at {line}:{column}"),
                });
            };
            self.breakpoints.push(Breakpoint {
                id,
                namespace: namespace.to_string(),
                line,
                pipe: Some(pipe.node),
            });
            return json!({
                "id": id, "verified": true,
                "line": pipe.line, "column": pipe.column,
            });
        }
        if !self.has_line(namespace, line) {
            return json!({
                "id": id, "verified": false, "line": line,
                "message": format!("nothing runs on line {line}"),
            });
        }
        self.breakpoints.push(Breakpoint {
            id,
            namespace: namespace.to_string(),
            line,
            pipe: None,
        });
        json!({ "id": id, "verified": true, "line": line })
    }

    /// The pipe whose mark covers `line:column` in a namespace.
    fn mark_at(
        &self,
        namespace: &str,
        line: usize,
        column: usize,
    ) -> Option<Pipe> {
        let view = self.view();
        let tables = view.tables();
        self.pipes
            .iter()
            .find(|pipe| {
                tables.namespaces[pipe.namespace] == namespace
                    && pipe.line == line
                    && (pipe.column..pipe.column + pipe.mark.len())
                        .contains(&column)
            })
            .cloned()
    }

    /// Whether some node of a namespace starts on `line`.
    fn has_line(&self, namespace: &str, line: usize) -> bool {
        let view = self.view();
        let tables = view.tables();
        tables.nodes.iter().any(|node| {
            tables.namespaces[node.namespace] == namespace
                && self.files.position(namespace, node.span.start).0 == line
        })
    }

    /// The pipe marks of lines `from` to `to` of a source, as stage
    /// breakpoint locations.
    #[must_use]
    pub fn locations(&self, path: &Path, from: usize, to: usize) -> Vec<Json> {
        let Some(namespace) = self.files.named(path) else {
            return Vec::new();
        };
        let view = self.view();
        let tables = view.tables();
        let mut marks: Vec<(usize, usize)> = self
            .pipes
            .iter()
            .filter(|pipe| {
                tables.namespaces[pipe.namespace] == namespace
                    && (from..=to).contains(&pipe.line)
            })
            .map(|pipe| (pipe.line, pipe.column))
            .collect();
        marks.sort_unstable();
        marks.dedup();
        marks
            .into_iter()
            .map(|(line, column)| json!({ "line": line, "column": column }))
            .collect()
    }

    /// The body frames, innermost first, as stack frames; on a Fault the
    /// one frame where it happened.
    #[must_use]
    pub fn stack(&self) -> Vec<Json> {
        let view = self.view();
        let tables = view.tables();
        if let Phase::Faulted(fault) = &self.phase {
            let name = &tables.namespaces[fault.namespace];
            let (line, column) = self.files.position(name, fault.span.start);
            return vec![json!({
                "id": 0, "name": "fault", "line": line, "column": column,
                "source": self.source(name),
            })];
        }
        let bodies: Vec<_> = self.body_frames();
        bodies
            .iter()
            .rev()
            .enumerate()
            .map(|(id, frame)| {
                let body = &view.bodies()[frame.body];
                let node = if id == 0 {
                    self.current.unwrap_or(body.node)
                } else {
                    let block = &body.blocks[frame.block];
                    block
                        .nodes
                        .get(frame.statement)
                        .or_else(|| block.nodes.last())
                        .copied()
                        .unwrap_or(body.node)
                };
                let (name, line, column) = self.position(node, tables);
                json!({
                    "id": id,
                    "name": self.frame_name(body.node, tables),
                    "line": line,
                    "column": column,
                    "source": self.source(&name),
                })
            })
            .collect()
    }

    /// The namespace of the innermost body frame's definition.
    fn frame_namespace(&self, tables: &Tables) -> Option<usize> {
        let frame = self.body_frames().pop()?;
        Some(tables.nodes[self.view().bodies()[frame.body].node].namespace)
    }

    fn receiver_adapter_body(&self, body: usize) -> bool {
        self.view()
            .receiver_contexts()
            .get(body)
            .is_some_and(Option::is_some)
    }

    fn visible_bodies(
        &self,
    ) -> impl DoubleEndedIterator<Item = &vm::BodyFrame> {
        self.run
            .machine()
            .frames()
            .iter()
            .filter_map(|frame| match frame {
                Frame::Body(body) if !self.receiver_adapter_body(body.body) => {
                    Some(body)
                }
                Frame::Body(_) | Frame::Native(_) => None,
            })
    }

    fn body_frames(&self) -> Vec<&vm::BodyFrame> {
        self.visible_bodies().collect()
    }

    /// A node's namespace, line and column; a pipe's mark for the pipe
    /// itself.
    fn position(&self, node: usize, tables: &Tables) -> (String, usize, usize) {
        let entry = &tables.nodes[node];
        let name = tables.namespaces[entry.namespace].clone();
        if let Some(pipe) = self.pipes.iter().find(|pipe| pipe.node == node) {
            return (name, pipe.line, pipe.column);
        }
        let (line, column) = self.files.position(&name, entry.span.start);
        (name, line, column)
    }

    /// A frame's name: its definition's label, `main` or a module's init,
    /// or the arm a closure runs.
    fn frame_name(&self, node: usize, tables: &Tables) -> String {
        if let Some(definition) =
            tables.definitions.iter().find(|d| d.body == node)
        {
            return definition.label.clone();
        }
        let entry = &tables.nodes[node];
        let name = &tables.namespaces[entry.namespace];
        if matches!(entry.kind, Kind::Function { .. }) {
            let (line, column) = self.files.position(name, entry.span.start);
            return format!("arm at {line}:{column}");
        }
        if name == "main" {
            String::from("main")
        } else {
            format!("{name} (init)")
        }
    }

    fn source(&self, name: &str) -> Json {
        self.files
            .get(name)
            .and_then(|file| file.path.as_ref())
            .map_or_else(
                || json!({ "name": name }),
                |path| json!({ "name": name, "path": path }),
            )
    }

    /// The scopes of a frame: Locals, Captures, Globals, the Pipe of the
    /// top frame's stop, Effects and Budget.
    pub fn scopes(&mut self, frame: usize) -> Vec<Json> {
        let view = installed(self.run.machine());
        let tables = view.tables();
        let mut scopes = Vec::new();
        let (locals, captures) = self.frame_values(frame, tables);
        if !matches!(self.phase, Phase::Faulted(_)) {
            let reference = self.references.add(locals);
            scopes.push(scope("Locals", reference));
            if !captures.is_empty() {
                let reference = self.references.add(captures);
                scopes.push(scope("Captures", reference));
            }
        }
        let globals = self.globals(tables);
        if !globals.is_empty() {
            let reference = self.references.add(globals);
            scopes.push(scope("Globals", reference));
        }
        if frame == 0 {
            if let Some(items) = self.pipe_items(tables) {
                let reference = self.references.add(items);
                scopes.push(scope("Pipe", reference));
            }
        }
        let effects = self
            .effects
            .iter()
            .enumerate()
            .map(|(index, line)| {
                ((index + 1).to_string(), Item::Text(line.clone()))
            })
            .collect();
        let reference = self.references.add(effects);
        scopes.push(scope("Effects", reference));
        let reference = self.references.add(self.budget_items());
        scopes.push(scope("Budget", reference));
        scopes
    }

    /// The named locals and the captures of the frame `frame` from the
    /// top, each named by the slot it holds.
    fn frame_values(&self, frame: usize, tables: &Tables) -> (Named, Named) {
        let frames = self.body_frames();
        let Some(frame) = frames.iter().rev().nth(frame) else {
            return (Vec::new(), Vec::new());
        };
        let view = self.view();
        let body = &view.bodies()[frame.body];
        let locals = body
            .locals
            .iter()
            .zip(&frame.locals)
            .filter_map(|(local, value)| {
                let name = self.slot_name(local.slot?, tables)?;
                Some((name, Item::Value(value.clone())))
            })
            .collect();
        let slots = match &tables.nodes[body.node].kind {
            Kind::Function { captures, .. } => captures.as_slice(),
            _ => &[],
        };
        let captures = frame
            .captures
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let name = slots
                    .get(index)
                    .and_then(|slot| self.slot_name(*slot, tables))
                    .unwrap_or_else(|| format!("capture {index}"));
                (name, Item::Value(value.clone()))
            })
            .collect();
        (locals, captures)
    }

    /// The name the source binds a slot to.
    fn slot_name(&self, slot: usize, tables: &Tables) -> Option<String> {
        let (namespace, span) = tables.slots.get(slot)?.name?;
        self.files
            .slice(&tables.namespaces[namespace], span)
            .map(str::to_string)
    }

    /// The module-level values the runs so far stored, of the program
    /// and the file modules it loaded, by name.
    fn globals(&self, tables: &Tables) -> Named {
        self.run
            .machine()
            .globals()
            .filter_map(|(definition, value)| {
                let definition = &tables.definitions[definition];
                let namespace = &tables.namespaces[definition.namespace];
                self.files
                    .get(namespace)
                    .is_some_and(|file| file.path.is_some())
                    .then(|| {
                        (definition.label.clone(), Item::Value(value.clone()))
                    })
            })
            .collect()
    }

    /// The pipe the stop is at: its mark, the value fed to it, the side
    /// that value is on, whether the stage runs, and the value it gave.
    fn pipe_items(&self, tables: &Tables) -> Option<Vec<(String, Item)>> {
        let node = self.current?;
        let pipe = lines::pipe_of(node, tables, &self.pipes)?;
        let state = self.states.get(&pipe.node);
        let input = state.and_then(|state| state.input.clone());
        let output = state
            .filter(|state| state.done)
            .and_then(|state| state.output.clone());
        let side = input
            .as_ref()
            .and_then(|value| inspect::side(value, tables));
        let mut items =
            vec![(String::from("mark"), Item::Text(pipe.mark.to_string()))];
        items.push((
            String::from("in"),
            input.map_or_else(
                || Item::Text(String::from("not reached")),
                Item::Value,
            ),
        ));
        items.push((
            String::from("side"),
            Item::Text(String::from(match (side, pipe.mark) {
                (Some(true), "||" | "&&") if input_is_bool(state, tables) => {
                    "true"
                }
                (Some(false), "||" | "&&") if input_is_bool(state, tables) => {
                    "false"
                }
                (Some(true), _) => "good",
                (Some(false), _) => "bad",
                (None, _) => "value",
            })),
        ));
        items.push((
            String::from("stage"),
            Item::Text(String::from(match side {
                _ if pipe.mark == "|" => "runs",
                Some(good) if pipe.runs(good) => "runs",
                Some(_) => "skipped",
                None if state.and_then(|s| s.input.as_ref()).is_some() => {
                    "runs"
                }
                None => "not reached",
            })),
        ));
        items.push((
            String::from("out"),
            output.map_or_else(
                || Item::Text(String::from("not yet")),
                Item::Value,
            ),
        ));
        Some(items)
    }

    fn budget_items(&self) -> Vec<(String, Item)> {
        let charged = self.run.machine().charged();
        let mut items = Vec::new();
        match self.run.machine().budget() {
            Some(budget) => {
                items.push((
                    String::from("remaining"),
                    Item::Text(budget.saturating_sub(charged).to_string()),
                ));
                items.push((
                    String::from("budget"),
                    Item::Text(budget.to_string()),
                ));
            }
            None => items.push((
                String::from("remaining"),
                Item::Text(String::from("unbounded")),
            )),
        }
        items.push((String::from("charged"), Item::Text(charged.to_string())));
        items
    }

    /// The variables behind a reference.
    pub fn variables(&mut self, reference: u64) -> Option<Json> {
        let view = installed(self.run.machine());
        let tables = view.tables();
        self.references.variables(reference, tables)
    }

    /// The value of a name bound in a frame: its latest local of that
    /// name, else a capture, else a module-level value.
    ///
    /// # Errors
    /// When `expression` is not a name, or names nothing in the frame.
    pub fn evaluate(
        &mut self,
        expression: &str,
        frame: usize,
    ) -> Result<Json, String> {
        let name = expression.trim();
        if !is_name(name) {
            return Err(String::from(
                "evaluate takes a name bound in the frame, not an expression",
            ));
        }
        let view = installed(self.run.machine());
        let tables = view.tables();
        let (locals, captures) = self.frame_values(frame, tables);
        let found = locals
            .into_iter()
            .rev()
            .chain(captures)
            .chain(self.globals(tables))
            .find(|(bound, _)| bound == name);
        let Some((_, item)) = found else {
            return Err(format!("{name} is not bound in this frame"));
        };
        let variable = self.references.variable(name, &item, tables);
        Ok(json!({
            "result": variable["value"],
            "variablesReference": variable["variablesReference"],
        }))
    }

    /// The Fault a run stopped on, for `exceptionInfo`.
    #[must_use]
    pub fn exception(&self) -> Option<Json> {
        let Phase::Faulted(fault) = &self.phase else {
            return None;
        };
        Some(json!({
            "exceptionId": "fault",
            "description": self.located(fault),
            "breakMode": "always",
            "details": {
                "message": fault.reason.describe(self.view().tables()),
                "typeName": "Fault",
            },
        }))
    }

    /// A Fault located as `fault in <source> at line:column: <reason>`.
    #[must_use]
    pub fn located(&self, fault: &Fault) -> String {
        let view = self.view();
        let tables = view.tables();
        let name = &tables.namespaces[fault.namespace];
        let (line, column) = self.files.position(name, fault.span.start);
        format!(
            "fault in {name} at {line}:{column}: {}",
            fault.reason.describe(tables)
        )
    }
}

/// The code a begun run installed: [`Debuggee::new`] begins the run, so
/// a debuggee's machine always has it.
fn installed(machine: &dyn run::Observe) -> RunView<'_> {
    machine.view().expect("a begun run is installed")
}

/// Whether a step from `place` ends at this stop: back in a caller, or
/// in its own frame at another pipe or on another line.
fn stepped(
    place: Place,
    depth: usize,
    before: bool,
    line: Option<(usize, usize)>,
    pipe: Option<usize>,
    line_entered: bool,
    pipe_entered: bool,
) -> bool {
    if depth < place.depth {
        return true;
    }
    depth == place.depth
        && ((pipe_entered && pipe.is_some() && pipe != place.pipe)
            || (before && line_entered && line != place.line))
}

/// Whether a text is one name: a letter or `_`, then letters, digits and
/// `_`.
fn is_name(text: &str) -> bool {
    text.chars()
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && text.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
}

fn input_is_bool(state: Option<&PipeState>, tables: &Tables) -> bool {
    let Some(Value::Record(record)) =
        state.and_then(|state| state.input.as_ref())
    else {
        return false;
    };
    tables
        .meanings
        .get(record.meaning)
        .is_some_and(|meaning| meaning.label == "Bool")
}

/// A request's number argument as a `usize`, zero when absent.
fn count(value: &Json) -> usize {
    value
        .as_u64()
        .and_then(|number| usize::try_from(number).ok())
        .unwrap_or(0)
}

/// An output event of `category`.
fn output(out: &mut Outgoing, category: &str, text: &str) {
    out.event("output", json!({ "category": category, "output": text }));
}

fn scope(name: &str, reference: u64) -> Json {
    json!({ "name": name, "variablesReference": reference, "expensive": false })
}

/// A host call's trace line up to the reply.
fn call_line(request: &Request, tables: &Tables) -> String {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        unreachable!("a run asks only for host calls")
    };
    let declared = &tables.declarations[*declaration];
    let callee = format!(
        "{}.{}",
        tables.namespaces[declared.namespace], declared.label
    );
    let arguments: Vec<String> =
        arguments.iter().map(|value| show(value, tables)).collect();
    let mut line = format!("call {callee} ({})", arguments.join(", "));
    for (key, value) in environment {
        write!(line, " with {} {}", tables.keys[*key], show(value, tables))
            .unwrap();
    }
    line
}
