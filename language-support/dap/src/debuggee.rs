//! A launched program under the adapter: its machine, the stops it
//! takes, breakpoints, stepping and what each stop shows.
//!
//! Every stop is one the checked machine took
//! (`CheckedMachine::next_stop`) after Core admitted the run; the
//! adapter only decides which of them the client sees. Its host calls
//! go to the handlers offered by a [`Host`], either a replayed trace
//! or the live std host.
#![deny(clippy::wildcard_enum_match_arm)]
mod breakpoints;
mod frames;
mod moments;
mod stops;
mod variables;

use crate::{
    inspect::References,
    lines::{self, Files, Pipe},
    protocol::{diagnostic, Outgoing},
    run::{self, Host, Run},
};
use breakpoints::Breakpoint;
use fipe_admit::admit::{AcquireError, Executable, RunView};
use fipe_base::error::cli;
use fipe_host_runner::exit_code;
use fipe_host_runner::Refusal;
use fipe_value::value::{structural::show, Value};
use fipe_vm::vm::{Fault, Stop};
use moments::Moment;
use serde_json::{json, Value as Json};
use std::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
    time::{Duration, Instant},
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
    /// After going back, without a word: to the arrival `to`.
    Back { to: usize },
    /// The same, from arrival `from` to `last`, for the last one of them on
    /// a line with a breakpoint.
    Seek {
        from: usize,
        last: usize,
        found: Option<usize>,
    },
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

/// A value the adapter keeps, perhaps longer than the run does. It is let go
/// by [`Value::release`], as a list of itself needs.
#[derive(Clone, Debug)]
struct Held(Value);

impl Drop for Held {
    fn drop(&mut self) {
        std::mem::replace(&mut self.0, Value::Unit).release();
    }
}

/// What the run last did at each pipe: the value it fed the pipe, the
/// value the pipe gave, and whether that value is the latest.
#[derive(Clone, Debug, Default)]
struct PipeState {
    input: Option<Held>,
    output: Option<Held>,
    locked: bool,
    done: bool,
}

/// What the adapter follows of one body frame: which frame it is, the
/// line and pipe it is at, and where it has stopped.
///
/// A line is arrived at once per frame each time the frame moves onto
/// it: a node announced again (a compound node at its join, after its
/// body ran) is not an arrival.
#[derive(Clone, Debug)]
struct Track {
    body: usize,
    /// The positions it stopped before. Control in a body only goes
    /// forward, so a position seen again is a new frame of that body.
    positions: BTreeSet<(usize, usize)>,
    /// The nodes it stopped at.
    nodes: BTreeSet<usize>,
    /// The number of its last arrival at each line.
    arrived: BTreeMap<Option<(usize, usize)>, usize>,
    line: Option<(usize, usize)>,
    pipe: Option<usize>,
}

impl Track {
    const fn new(body: usize, line: Option<(usize, usize)>) -> Self {
        Self {
            body,
            positions: BTreeSet::new(),
            nodes: BTreeSet::new(),
            arrived: BTreeMap::new(),
            line,
            pipe: None,
        }
    }
}

/// A host call the run made.
struct Effect {
    /// Its trace line, with the reply.
    line: String,
    /// The reply, for when the run goes back and comes here again.
    reply: Result<Value, String>,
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
    /// Every host call made, also those the run went back before.
    effects: Vec<Effect>,
    /// How many of `effects` come before the place where the run is.
    calls: usize,
    /// The last value written under each node on the left of a pipe.
    seen: BTreeMap<usize, Held>,
    states: BTreeMap<usize, PipeState>,
    /// Each body frame's line and pipe, outermost first. A stop changes
    /// the innermost only, so the kept moments share the others.
    tracks: Vec<Rc<Track>>,
    /// The node of the last stop or the Fault. `None` when it belongs to a
    /// frame the client does not see, or to a default of another module: then
    /// the innermost frame the client sees is at its own statement. Read it
    /// by [`Debuggee::top_node`].
    current: Option<usize>,
    /// The number of the last arrival at a line, before where the run is.
    arrivals: usize,
    /// Checkpoints at some of the arrivals, in their order.
    moments: Vec<Moment>,
    /// How long the run worked up to `since`: the time spent in `advance`, so
    /// no wait for the client or for a sleep. It goes back with the run.
    worked: Duration,
    /// When `worked` was noted last, or `advance` began. Within `advance`,
    /// [`Debuggee::worked_now`] reads both.
    since: Instant,
    /// How long the run has worked when the next checkpoint is due. The time
    /// decides only which arrivals have one: going back to any of them gives
    /// the same.
    due: Duration,
    /// For tests, in place of `due`: how many arrivals apart they are.
    each: Option<usize>,
    /// How many of the machine's main-line values were sent. It stays when
    /// the run goes back, as does `sent_fault`: what was sent once is not
    /// sent again.
    sent_lines: usize,
    /// Whether the Fault's description was sent as output.
    sent_fault: bool,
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
    /// answered by `host`'s handlers and its last line applied to `input`
    /// when it takes text or bytes. Nothing runs before
    /// [`Debuggee::start`].
    ///
    /// ```
    /// use fipe_dap::{debuggee::Debuggee, lines::Files, run::Host};
    /// use fipe_admit::admit::{AcquireError, Executable};
    /// use fipe_host::{Host as StdHost, Policy};
    /// use fipe_host_runner::Refusal;
    /// let code = Executable::check_script("n => n + 1", "owner", vec![],
    ///     &fipe_host::declarations(), Default::default(), Default::default(),
    ///     Default::default()).unwrap().into_executable().unwrap();
    /// let host = Host::Live(Box::new(StdHost::new(Policy::none())),
    ///     fipe_host::checked_declarations());
    /// let error = Debuggee::new(&code, Files::default(), host, Some("1".into()), None).unwrap_err();
    /// assert_eq!(error, AcquireError::Reader(Refusal::InputSpot));
    /// ```
    ///
    /// # Errors
    /// Core's refusal of the run, or input its spot cannot take, before
    /// any effect.
    pub fn new(
        code: &Executable,
        mut files: Files,
        host: Host,
        input: Option<String>,
        budget: Option<u64>,
    ) -> Result<Self, AcquireError<Refusal>> {
        let live = matches!(host, Host::Live(..));
        let run = run::begin(code, host, input, budget)?;
        let pipes = {
            let view = installed(run.machine());
            files.install(view.tables());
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
            calls: 0,
            seen: BTreeMap::new(),
            states: BTreeMap::new(),
            tracks: Vec::new(),
            current: None,
            arrivals: 0,
            moments: Vec::new(),
            worked: Duration::ZERO,
            since: Instant::now(),
            due: Duration::ZERO,
            each: None,
            sent_lines: 0,
            sent_fault: false,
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

    /// For tests: a checkpoint at the first and every `each`th arrival at a
    /// line, whatever the clock says.
    pub(crate) const fn checkpoint_each(&mut self, each: usize) {
        self.each = Some(each);
    }

    /// The live host's running engine jobs; zero under a replay.
    #[cfg(test)]
    pub(crate) fn physical(&mut self) -> usize {
        self.run.live().map_or(0, |(host, _)| host.physical())
    }

    /// Resume a stopped run by `command`: `continue`, `next`, `stepIn`
    /// or `stepOut`. See the example on [`Self::located`].
    ///
    /// # Errors
    /// When the run is not stopped at a stop it can leave.
    pub fn resume(&mut self, command: &str) -> Result<(), String> {
        if !matches!(self.phase, Phase::Stopped) {
            return Err(diagnostic(
                &cli::DAP_NOT_STOPPED,
                "the program is not stopped",
            ));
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
        self.since = Instant::now();
        self.run_on(stops, out);
        self.worked = self.worked_now();
    }

    fn run_on(&mut self, stops: usize, out: &mut Outgoing) {
        for _ in 0..stops {
            if !self.running() {
                return;
            }
            if self.pause {
                self.pause = false;
                self.stopped("pause", &[], None, out);
                return;
            }
            if self.arrived_back(out) {
                continue;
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
                    self.defect(&error.diagnostic(), out);
                    return;
                }
            };
            self.send_lines(out);
            match stop {
                Stop::Before(node) => self.at(node, None, out),
                Stop::After(node, value) => {
                    self.at(node, Some(Held(value)), out);
                }
                Stop::Request(request) => self.call(request, out),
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
                    self.current = self.failed_node(&fault);
                    let description = self.located(&fault);
                    // The conformance host writes a Fault to the error
                    // output; the trace ends with it.
                    if !self.sent_fault {
                        output(out, "console", &format!("{description}\n"));
                        output(out, "stderr", &format!("{description}\n"));
                        self.sent_fault = true;
                    }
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

    /// End a run that stopped on a Fault: it cannot go on.
    pub fn end(&mut self, out: &mut Outgoing) {
        out.event("exited", json!({ "exitCode": 1 }));
        out.event("terminated", Json::Null);
        self.phase = Phase::Ended;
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

    /// A fault located in the same source as its [stack frame](Self::stack).
    ///
    /// ```
    /// use fipe_dap::{debuggee::{Debuggee, Phase}, lines::Files, run::Host};
    /// use fipe_admit::admit::Executable;
    /// use fipe_host::{Host as StdHost, Policy};
    /// let text = "(1).div 0";
    /// let code = Executable::check_script(text, "owner", vec![],
    ///     &fipe_host::declarations(), Default::default(), Default::default(),
    ///     Default::default()).unwrap().into_executable().unwrap();
    /// let host = Host::Live(Box::new(StdHost::new(Policy::none())),
    ///     fipe_host::checked_declarations());
    /// let mut files = Files::default();
    /// files.push("main", Some("owner.fipe".into()), text.into());
    /// let mut run = Debuggee::new(&code, files, host, None, None).unwrap();
    /// assert!(run.resume("continue").unwrap_err().starts_with("error[CLI093]"));
    /// let path = std::path::Path::new("owner.fipe");
    /// let points = run.set_breakpoints(path, &[serde_json::json!({"line": 2})]);
    /// assert_eq!(points[0]["verified"], false);
    /// assert!(points[0]["message"].as_str().unwrap().starts_with("error[CLI103]"));
    /// assert!(run.locations(path, 1, 2).is_empty());
    /// run.start(false);
    /// run.advance(100, &mut Default::default());
    /// let Phase::Faulted(fault) = &run.phase else { panic!() };
    /// assert_eq!(run.located(fault), "fault in main at 1:1: error[RUN002] run.divide-by-zero: division by zero");
    /// assert_eq!(run.stack()[0]["source"]["path"], "owner.fipe");
    /// assert!(run.frame(0).is_ok());
    /// assert!(run.frame(1).unwrap_err().starts_with("error[CLI095]"));
    /// assert!(run.evaluate("x + 1", 0).unwrap_err().starts_with("error[CLI097]"));
    /// ```
    #[must_use]
    pub fn located(&self, fault: &Fault) -> String {
        let view = self.view();
        let tables = view.tables();
        let name =
            fipe_semantic::decl::visible(&tables.namespaces[fault.namespace]);
        let (line, column) = self
            .files
            .at(tables, fault.namespace)
            .line_col(fault.span.start);
        format!(
            "fault in {name} at {line}:{column}: {}",
            fault.reason.labelled(tables)
        )
    }
}

/// The code a begun run installed: [`Debuggee::new`] begins the run, so
/// a debuggee's machine always has it.
fn installed(machine: &dyn run::Observe) -> RunView<'_> {
    machine.view().expect("a begun run is installed")
}

/// An output event of `category`.
fn output(out: &mut Outgoing, category: &str, text: &str) {
    out.event("output", json!({ "category": category, "output": text }));
}
