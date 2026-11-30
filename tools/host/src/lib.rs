//! The std host: Fipe scripts against the real machine, under the
//! contract `tools/host/README.md` documents.
//!
//! [`load_checked`] reads and checks a script; [`Host::run`] proves the
//! whole run against [`Host::profile`], the std host's handler table,
//! before any effect or input read, then answers each host call with a
//! real effect under the [`Policy`]'s write roots, and gives the
//! observation and the exit code. `fipe run` runs scripts this way.
//!
//! The legacy trusted path is beside it: [`load`] reads a script and
//! [`Host::run_trusted`] runs it with no admission. A driver that
//! runs the machine itself (a REPL, a debugger, a native runtime) calls
//! [`Host::answer`] for each request, writes main lines through
//! [`Sink`], takes its [`input`] and ends with [`exit_code`]; with
//! [`Host::streaming`] the output reaches its writers as it is made.
#![forbid(unsafe_code)]

pub mod cache;
pub mod format;

mod answer;
mod environment;
mod load;
mod policy;
mod sink;
mod time;

pub use environment::{
    ArgsError, EnvGrants, EnvScope, Environment, MAX_ARGS, MAX_ARGS_BYTES,
    MAX_ARG_BYTES, MAX_CWD_SCALARS, MAX_NAME_BYTES, MAX_VALUE_BYTES, MAX_VARS,
    MAX_VARS_BYTES,
};
pub use fipe_host_runtime::time::TimeGroups;
pub use load::{
    load, load_checked, load_checked_cached, load_checked_in, CheckedScript,
    Diagnostic, File, Graph, LoadError, Script,
};
pub use policy::Policy;
pub use sink::{located, Sink};

use cache::Cache;

use fipe::{
    admission::{
        AcquireError, CallId, CheckedMachine, InputDescriptor, Interface,
        Limits, Profile, RunBound, RunError, RunLimits, RunView, Store,
    },
    decl::Declarations,
    embed::{Outcome, Reply},
    ir,
    library::{Prepared, Source},
    mir::Program,
    value::{Prelude, Reason, Value},
    vm::{self, Execution, Fault, Observation},
};
use std::{
    cell::OnceCell,
    io::{self, Read, Write},
    path::PathBuf,
    rc::Rc,
    sync::OnceLock,
};

const SOURCES: &[(&str, &str)] = &[
    ("commands", include_str!("../decl/commands.fipe")),
    ("fs", include_str!("../decl/fs.fipe")),
    ("sys", include_str!("../decl/sys.fipe")),
    ("cli", include_str!("../decl/cli.fipe")),
    ("text", include_str!("../decl/text.fipe")),
    // The canonical time text, `time_types` before `time_effects`.
    fipe::library::time::DECLARATIONS[0],
    fipe::library::time::DECLARATIONS[1],
];

/// The std host's declaration files by namespace, `commands` first.
#[must_use]
pub const fn sources() -> &'static [(&'static str, &'static str)] {
    SOURCES
}

/// Which host declarations and prepared library sources a script is
/// checked against, and so which handler table runs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SourceProfile {
    /// The std host's own declarations, [`sources`]; no library.
    #[default]
    Legacy,
    /// The portable library `std` (`std.path`, `std.codec.json`,
    /// `std.env`, `std.time`) over the time and environment declarations.
    Standard,
    /// The path-and-JSON library [`fipe::library::SOURCES`] over no host
    /// declarations.
    None,
}

const STANDARD_DECLARATIONS: &[(&str, &str)] = &[
    fipe::library::time::DECLARATIONS[0],
    fipe::library::time::DECLARATIONS[1],
    fipe::library::env::DECLARATIONS[0],
];

const STANDARD_SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.path\npub use self.codec\npub use self.env\npub use self.time",
        dependencies: &["std.path", "std.codec", "std.env", "std.time"],
    },
    fipe::library::path::PATH,
    fipe::library::json::CODEC,
    fipe::library::json::JSON,
    fipe::library::env::ENV,
    fipe::library::time::TIME,
];

// Only the fixed compiled sources populate these templates, one per
// profile; callers own deep clones.
static DECLARATIONS: [OnceLock<Declarations>; 3] =
    [OnceLock::new(), OnceLock::new(), OnceLock::new()];

thread_local! {
    // A `Prepared` shares its data through an `Rc`, so each thread
    // prepares its own and none leaves it.
    static PREPARED: [OnceCell<Prepared>; 2] =
        const { [OnceCell::new(), OnceCell::new()] };
}

impl SourceProfile {
    /// The host declaration files by namespace, as [`sources`] gives
    /// Legacy's.
    #[must_use]
    pub const fn declaration_sources(
        self,
    ) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Legacy => SOURCES,
            Self::Standard => STANDARD_DECLARATIONS,
            Self::None => &[],
        }
    }

    /// The host declarations, loaded from [`Self::declaration_sources`].
    ///
    /// # Panics
    /// When a declaration file does not load, a defect the tests catch.
    #[must_use]
    pub fn declarations(self) -> Declarations {
        DECLARATIONS[self as usize]
            .get_or_init(|| parse_declarations(self.declaration_sources()))
            .clone()
    }

    /// The library prepared over [`Self::declarations`], once per thread;
    /// Legacy has none.
    ///
    /// # Panics
    /// When the compiled library does not prepare, a defect the tests
    /// catch.
    #[must_use]
    pub fn prepared(self) -> Option<Prepared> {
        let (at, sources, bindings) = match self {
            Self::Legacy => return None,
            Self::Standard => {
                (0, STANDARD_SOURCES, fipe::library::env::BINDINGS)
            }
            Self::None => (1, fipe::library::SOURCES, &[][..]),
        };
        Some(PREPARED.with(|cells| {
            cells[at]
                .get_or_init(|| {
                    // The sources are compiled in and trusted, so only
                    // their own size bounds them.
                    let limits = fipe::library::Limits {
                        modules: sources.len(),
                        source_bytes: usize::MAX,
                    };
                    fipe::library::prepare_bound(
                        sources,
                        &["std"],
                        &self.declarations(),
                        limits,
                        bindings,
                    )
                    .unwrap_or_else(|error| {
                        panic!("the {self:?} library: {error:?}")
                    })
                })
                .clone()
        }))
    }

    /// The prepared library's sources parsed as file modules, in
    /// prepared order, for a tool that resolves a graph file against
    /// them; Legacy has none.
    ///
    /// # Panics
    /// When a compiled library source does not parse, a defect the tests
    /// catch.
    #[must_use]
    pub fn library_modules(self) -> Vec<(String, fipe::ast::Module)> {
        self.prepared().map_or_else(Vec::new, |prepared| {
            prepared
                .sources()
                .map(|(name, text)| {
                    let module = fipe::parse::parse(fipe::lex::lex(text))
                        .unwrap_or_else(|errors| {
                            panic!("the {self:?} library's {name}: {errors:?}")
                        });
                    (name.to_owned(), module)
                })
                .collect()
        })
    }

    /// The declarations as the guarded runtime's header, reused from
    /// `store` when it holds this build's entry; [`Host::profile`] binds
    /// it.
    ///
    /// # Panics
    /// When the declarations do not form an interface, a defect the
    /// tests catch.
    #[must_use]
    pub fn interface(self, store: Option<&dyn Store>) -> Interface {
        let declarations = self.declarations();
        let limits = Limits::default();
        store
            .map_or_else(
                || Interface::check(&declarations, &[], limits),
                |store| {
                    Interface::check_cached(&declarations, &[], limits, store)
                },
            )
            .unwrap_or_else(|error| panic!("the {self:?} interface: {error:?}"))
    }
}

/// The std host's declarations, loaded from [`sources`].
///
/// # Panics
/// When a declaration file does not load, a defect the tests catch.
#[must_use]
pub fn declarations() -> Declarations {
    SourceProfile::Legacy.declarations()
}

fn parse_declarations(sources: &[(&str, &str)]) -> Declarations {
    let mut declarations = Declarations::new();
    for (name, text) in sources {
        let loaded = if *name == "commands" {
            declarations.commands(text)
        } else {
            declarations.module(name, text)
        };
        if let Err(errors) = loaded {
            panic!("the std host's {name} declarations: {errors:?}");
        }
    }
    declarations
}

/// The std host's declarations as the guarded runtime's header, the
/// interface [`Host::profile`] binds.
///
/// # Panics
/// When the declarations do not form an interface, a defect the tests
/// catch.
#[must_use]
pub fn interface() -> Interface {
    SourceProfile::Legacy.interface(None)
}

/// Why a checked run was refused before any effect or output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The output streams failed before; nothing was proved or read.
    Output(String),
    /// The admission gate refused a program proof or its input: before input was read,
    /// or after, when the read value does not fit.
    Admission(RunError),
    /// The input: a spot that takes neither text nor bytes (unread),
    /// a stream that cannot be read, or text that is not UTF-8.
    Input(String),
}

/// A checked run refused before any effect, with exit 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub refusal: Refusal,
    /// The located refusal on the error output, unless the streams
    /// took it.
    pub error: Vec<u8>,
}

/// The std host over runs: its policy, the script's arguments, the
/// resources `sys.lookup` numbered and the current run's output.
pub struct Host {
    policy: Policy,
    args: Vec<String>,
    resources: Vec<PathBuf>,
    /// The output of the run in progress, or the last one; empty so
    /// far as [`Host::flush`] has moved it to the streams.
    pub sink: Sink,
    /// Where [`Host::flush`] writes the success and error output.
    streams: Option<(Box<dyn Write>, Box<dyn Write>)>,
    /// The first stream failure; only explicit replacement writers repair it.
    output_error: Option<Box<(io::ErrorKind, String)>>,
    /// [`Host::profile`] of each [`SourceProfile`]'s interface, built
    /// by the first checked run of a script of that profile. Nothing
    /// invalidates them: the declarations are compiled in, so every
    /// build would be equal, and a profile is immutable.
    profiles: [OnceCell<Rc<Profile<'static, Self, Reply>>>; 3],
    /// The time grants and the clock `time_effects` reads.
    time: time::Time,
    /// What the `environment` rows answer; see [`Host::with_environment`].
    environment: Environment,
    /// Where the profiles' interfaces are reused from; see
    /// [`Host::with_cache`].
    cache: Option<Cache>,
}

impl Host {
    /// A host under a policy, with no arguments.
    #[must_use]
    pub const fn new(policy: Policy) -> Self {
        Self {
            policy,
            args: Vec::new(),
            resources: Vec::new(),
            sink: Sink::new(),
            streams: None,
            output_error: None,
            profiles: [OnceCell::new(), OnceCell::new(), OnceCell::new()],
            time: time::Time::new(),
            environment: Environment::new(),
            cache: None,
        }
    }

    /// The same host writing its output to `out` and `err` as a run
    /// makes it: before request effects, after each host call and at
    /// the run's end. The observation's output is then empty. A failed
    /// pair stays failed until explicitly replaced with new writers.
    #[must_use]
    pub fn streaming(
        mut self,
        out: impl Write + 'static,
        err: impl Write + 'static,
    ) -> Self {
        self.streams = Some((Box::new(out), Box::new(err)));
        self.output_error = None;
        self
    }

    /// Move the sink's output to the streams, when there are any.
    ///
    /// Streaming buffers are consumed before writing. An error discards unwritten
    /// bytes and poisons both writers; later flushes return the first error without
    /// writing. Replace the writers with [`Host::streaming`] to recover.
    ///
    /// # Errors
    /// The first writer error; no delivery or recovery of its unwritten tail is promised.
    pub fn flush(&mut self) -> io::Result<()> {
        let Some((out, err)) = &mut self.streams else {
            return Ok(());
        };
        let success = std::mem::take(&mut self.sink.success);
        let error = std::mem::take(&mut self.sink.error);
        if let Some((kind, message)) = self.output_error.as_deref() {
            return Err(io::Error::new(*kind, message.clone()));
        }
        let written: io::Result<()> = (|| {
            if !success.is_empty() {
                out.write_all(&success)?;
                out.flush()?;
            }
            if !error.is_empty() {
                err.write_all(&error)?;
                err.flush()?;
            }
            Ok(())
        })();
        if let Err(error) = &written {
            self.output_error =
                Some(Box::new((error.kind(), error.to_string())));
        }
        written
    }

    /// The same host, `cli.args` answering these arguments.
    #[must_use]
    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    /// The same host, `time_effects` calls granted by group. A new host
    /// grants none: each call answers `Err Denied` and samples nothing.
    #[must_use]
    pub const fn with_time(mut self, grants: TimeGroups) -> Self {
        self.time.grants = grants;
        self
    }

    /// The same host, the `environment` rows of [`Host::profile`]
    /// answering from `environment`. A new host supplies nothing: each
    /// row answers `Err Unavailable`. [`Host::answer`] has no
    /// `environment` row.
    #[must_use]
    pub fn with_environment(mut self, environment: Environment) -> Self {
        self.environment = environment;
        self
    }

    /// The same host reusing each profile's interface from `cache`, and
    /// refusing every script write, append and removal at or under the
    /// cache's root, even inside a write root. Load the script with
    /// [`load_checked_cached`] over the same cache.
    #[must_use]
    pub fn with_cache(mut self, cache: Cache) -> Self {
        self.policy = self.policy.deny_canonical(cache.root().to_path_buf());
        self.cache = Some(cache);
        self
    }

    /// The environment the next `environment` call reads, to supply or
    /// revoke between calls.
    pub const fn environment_mut(&mut self) -> &mut Environment {
        &mut self.environment
    }

    /// Run a [`load`]ed script on the legacy trusted path, with no
    /// admission: the run starts at once and each host call is answered
    /// as it comes, so a script makes its effects before anything it
    /// reaches later could be refused. Use it only for trusted scripts;
    /// [`Host::run`] proves the run first.
    ///
    /// Host input comes from `input` when the last line opens a `String`
    /// or `Vec<U8>` spot; main lines and Faults are written by the sink
    /// policy. The observation and the exit code: 0 a value, 1 an `Err`
    /// value, Fault or new output failure, 2 input or a known failed
    /// stream refused before any effect. A secondary output failure
    /// preserves a primary Fault.
    pub fn run_trusted(
        &mut self,
        script: &Script,
        input: &mut dyn Read,
        budget: Option<u64>,
    ) -> (Observation, u8) {
        script
            .program
            .with_data_machine(budget, |program, machine| {
                self.sink = Sink::new();
                if let Err(error) = self.flush() {
                    return self.refuse(
                        program,
                        &script.sources,
                        &format!("cannot write output: {error}"),
                    );
                }
                let outcome = match self::input(program, input) {
                    Ok(input) => match machine.start(input) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            return self.refuse(
                                program,
                                &script.sources,
                                &error.to_string(),
                            )
                        }
                    },
                    Err(reason) => {
                        return self.refuse(program, &script.sources, &reason)
                    }
                };
                let (mut result, trace) = self.drive(machine, program, outcome);
                let tables = program.tables.borrow();
                match &result {
                    Err(fault) => {
                        self.sink.fault(fault, &tables, &script.sources);
                    }
                    Ok(value) => {
                        self.sink.ending(value, machine.lines(), &tables);
                    }
                }
                let mut exit = exit_code(&result, &tables);
                drop(tables);
                if let Err(error) = self.flush() {
                    if result.is_ok() {
                        result = Err(refusal(
                            program,
                            &format!("cannot write output: {error}"),
                        ));
                        exit = 1;
                    }
                }
                let observation = Observation {
                    result,
                    trace,
                    success: std::mem::take(&mut self.sink.success),
                    error: std::mem::take(&mut self.sink.error),
                };
                (observation, exit)
            })
    }

    /// Answer each request until the run ends: its result and trace.
    fn drive(
        &mut self,
        machine: &mut Execution<'_>,
        program: &Program,
        mut outcome: Outcome<Result<Value, Fault>>,
    ) -> (
        Result<Value, Fault>,
        Vec<(fipe::embed::Request, fipe::embed::Reply)>,
    ) {
        let mut trace = Vec::new();
        loop {
            match outcome {
                Outcome::Done(result) => {
                    self.sink.lines(machine.lines(), &program.tables.borrow());
                    return (result, trace);
                }
                Outcome::Request(request) => {
                    let reply = {
                        let tables = program.tables.borrow();
                        self.sink.lines(machine.lines(), &tables);
                        if let Err(error) = self.flush() {
                            Reply::Value(Err(format!(
                                "cannot write output: {error}"
                            )))
                        } else {
                            let reply = self.answer(&request, &tables);
                            match (reply, self.flush()) {
                                (reply @ Reply::Value(Err(_)), _)
                                | (reply, Ok(())) => reply,
                                (_, Err(error)) => Reply::Value(Err(format!(
                                    "cannot write output: {error}"
                                ))),
                            }
                        }
                    };
                    trace.push((request, reply.clone()));
                    outcome = machine.reply(reply);
                }
            }
        }
    }

    /// A run refused before any effect: a `Host` Fault at the last line,
    /// written to the error output, and exit 2.
    fn refuse(
        &mut self,
        program: &Program,
        sources: &[(String, String)],
        reason: &str,
    ) -> (Observation, u8) {
        let fault = refusal(program, reason);
        self.sink.fault(&fault, &program.tables.borrow(), sources);
        // Flush retains a secondary stream failure; the refusal stays primary.
        let _secondary_output_error = self.flush().err();
        let observation = Observation {
            result: Err(fault),
            trace: Vec::new(),
            success: std::mem::take(&mut self.sink.success),
            error: std::mem::take(&mut self.sink.error),
        };
        (observation, 2)
    }

    /// Run a [`load_checked`] script under a budget, admission first
    /// (the C8 order); `fipe run` runs scripts this way:
    ///
    /// 1. A known failed stream refuses the run; nothing is proved,
    ///    reset or read.
    /// 2. [`CheckedMachine::run_with_input_from`] proves the whole run
    ///    against [`Host::profile`], then reads `input` once, only for
    ///    a `String` or `Vec<U8>` spot, then proves the value and
    ///    commits.
    /// 3. Only then is the sink reset; each call is answered by its
    ///    entry; main lines and Faults are written by the sink policy
    ///    and flushed before each effect, after each call and at the end.
    ///
    /// A refusal is written to the error output with exit 2; the script
    /// made no effect and wrote nothing else; pending sink output is
    /// preserved without being flushed. A gate refusal gives the entry
    /// path as run context: `the run is not admitted for <path>: <why>`.
    /// Locators do not prove source ownership, so no source site is shown;
    /// input and output refusals keep the words of
    /// [`Host::run_trusted`]. Nothing falls back to the trusted path.
    ///
    /// An admitted run gives its observation and the exit code: 0 a
    /// value, 1 an `Err` value, Fault or new output failure. A failure of
    /// the final flush turns only a successful result into that Fault; a
    /// secondary output failure preserves a primary Fault.
    ///
    /// The script's [`SourceProfile`] picks the interface and so the
    /// handler table; a member this host does not implement for it is
    /// refused `MissingMember`.
    ///
    /// # Panics
    /// When the std profile does not bind its own cold interface, a
    /// defect the tests catch.
    pub fn run(
        &mut self,
        script: &CheckedScript,
        input: &mut dyn Read,
        budget: Option<u64>,
    ) -> (Result<Observation, Refused>, u8) {
        if let Some((_, message)) = self.output_error.as_deref() {
            let reason = format!("cannot write output: {message}");
            return self.refuse_checked(script, Refusal::Output(reason));
        }
        let source = script.profile;
        let profile =
            Rc::clone(self.profiles[source as usize].get_or_init(|| {
                let store = self.cache.as_ref().map(|cache| cache as _);
                Rc::new(bound(Self::profile, source.interface(store), || {
                    source.interface(None)
                }))
            }));
        let limits = RunLimits::default();
        let mut machine = CheckedMachine::new(profile, budget);
        let started = machine.run_with_input_from(
            &script.executable,
            limits,
            |descriptor| read_input(descriptor, input),
        );
        let outcome = match started {
            Ok(outcome) => outcome,
            Err(AcquireError::Refused(error)) => {
                return self.refuse_checked(script, Refusal::Admission(error));
            }
            Err(AcquireError::Reader(reason)) => {
                return self.refuse_checked(script, Refusal::Input(reason));
            }
        };
        self.sink = Sink::new();
        let (mut result, trace) =
            self.drive_checked(&mut machine, outcome, limits);
        let view = machine.view().expect("an admitted run installs its code");
        match &result {
            Err(fault) => {
                self.sink.fault(fault, view.tables(), &script.sources);
            }
            Ok(value) => {
                self.sink.ending(value, machine.lines(), view.tables());
            }
        }
        let mut exit = exit_code(&result, view.tables());
        if let Err(error) = self.flush() {
            if result.is_ok() {
                result = Err(main_fault(
                    &view,
                    format!("cannot write output: {error}"),
                ));
                exit = 1;
            }
        }
        let observation = Observation {
            result,
            trace,
            success: std::mem::take(&mut self.sink.success),
            error: std::mem::take(&mut self.sink.error),
        };
        (Ok(observation), exit)
    }

    /// Dispatch each owed call to its entry until the run ends: its
    /// result and trace. The output is written and flushed around each
    /// call as [`Host::run_trusted`] does.
    fn drive_checked(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        mut outcome: Outcome<Result<Value, Fault>>,
        limits: RunLimits,
    ) -> (
        Result<Value, Fault>,
        Vec<(fipe::embed::Request, fipe::embed::Reply)>,
    ) {
        let mut trace = Vec::new();
        loop {
            let view =
                machine.view().expect("an admitted run installs its code");
            self.sink.lines(machine.lines(), view.tables());
            drop(view);
            let request = match outcome {
                Outcome::Done(result) => return (result, trace),
                Outcome::Request(request) => request,
            };
            // A failed flush leaves the streams failed, so the entry
            // answers this call with that failure and no effect.
            let pre = self.flush();
            let dispatched = machine.dispatch(self, limits);
            let replied = dispatched.and_then(|dispatched| {
                let (call, reply) = dispatched.into_parts();
                let reply = match (pre, reply) {
                    (Err(_), reply)
                    | (Ok(()), reply @ Reply::Value(Err(_))) => reply,
                    (Ok(()), reply) => match self.flush() {
                        Ok(()) => reply,
                        Err(error) => Reply::Value(Err(format!(
                            "cannot write output: {error}"
                        ))),
                    },
                };
                trace.push((request, reply.clone()));
                machine.reply(&call, reply, limits)
            });
            outcome = match replied {
                Ok(outcome) => outcome,
                // Admission bound every call, so only a dispatch or a
                // reply the machine refuses (a reply that does not fit
                // its declared shape) gets here: a host defect, after
                // effects, so a Fault rather than a refusal.
                Err(error) => {
                    machine.abandon();
                    let view = machine
                        .view()
                        .expect("an admitted run installs its code");
                    let fault = main_fault(
                        &view,
                        format!("the run cannot continue: {error:?}"),
                    );
                    return (Err(fault), trace);
                }
            };
        }
    }

    /// Dispatch the machine's owed call to its entry, as
    /// [`CheckedMachine::dispatch`] does, except that a granted positive
    /// `time_effects.sleep` parks on the engine timer instead of
    /// blocking: the reply is then `None` and the call stays owed until
    /// [`Host::poll`] gives its reply. Only this method parks, so a
    /// plain `machine.dispatch(host)` always answers. One call is parked
    /// at a time: a new park abandons an earlier parked operation.
    ///
    /// # Errors
    /// The [`CheckedMachine::dispatch`] refusals.
    pub fn dispatch(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        limits: RunLimits,
    ) -> Result<(CallId, Option<Reply>), RunError> {
        self.time.parking = true;
        let dispatched = machine.dispatch(self, limits);
        // A sleep that parks clears the flag.
        let parked = !self.time.parking;
        self.time.parking = false;
        let (call, reply) = dispatched?.into_parts();
        Ok((call, (!parked).then_some(reply)))
    }

    /// Drive the engine: the parked call's reply once its job has
    /// published and been joined, built over the run's `tables`; `None`
    /// while it is not ready or nothing is parked.
    pub fn poll(&mut self, tables: &ir::Tables) -> Option<Reply> {
        self.time.poll(tables)
    }

    /// How long a driver with its own events may wait before polling
    /// again: until the parked due, or 1 ms while the due has passed
    /// and its job has not yet published or its finished job is not yet
    /// joined; `None` when nothing is parked.
    #[must_use]
    pub fn park_timeout(&self) -> Option<std::time::Duration> {
        self.time.park_timeout()
    }

    /// Block until the parked call may be ready, for a driver with no
    /// other events; returns at once when nothing is parked.
    pub fn wait(&self) {
        self.time.wait();
    }

    /// Stop the parked operation, whose call will not be answered: its
    /// job is told to stop and is joined by a later poll or
    /// [`Host::drain`] (D29). A stopped worker keeps its slot until it
    /// exits; [`Host::drain`] releases it at once.
    pub fn abandon(&mut self) {
        self.time.abandon();
    }

    /// Abandon any parked operation and join every engine job, then
    /// drop the `Instant` binding: Instants issued before are `Domain`
    /// to later readings, which bind the same clock source afresh. For
    /// reset, terminate and exit.
    pub fn drain(&mut self) {
        self.time.drain();
    }

    /// The engine's live physical jobs, for drain checks and tests.
    #[must_use]
    pub fn physical(&self) -> usize {
        self.time.physical()
    }

    /// A checked run refused before any effect, written to the error
    /// output, and exit 2: a gate refusal with the entry as run context,
    /// any other as the legacy run's Fault at the entry's last line.
    fn refuse_checked(
        &mut self,
        script: &CheckedScript,
        refusal: Refusal,
    ) -> (Result<Observation, Refused>, u8) {
        let (line, column) = script.last_line;
        let fault = |reason: String| {
            format!(
                "fault in main at {line}:{column}: {}\n",
                Reason::Host(reason)
            )
        };
        let message = match &refusal {
            Refusal::Output(reason) | Refusal::Input(reason) => {
                fault(reason.clone())
            }
            // The legacy run's own words for an input spot it cannot take.
            Refusal::Admission(RunError::InputArity { spots }) => {
                fault(vm::InputError { spots: *spots }.to_string())
            }
            Refusal::Admission(error) => not_admitted(script, error),
        };
        let pending = std::mem::take(&mut self.sink);
        self.sink.error.extend(message.as_bytes());
        // Flush retains a secondary stream failure; the refusal stays primary.
        let _secondary_output_error = self.flush().err();
        let error = std::mem::take(&mut self.sink.error);
        self.sink = pending;
        (Err(Refused { refusal, error }), 2)
    }
}

/// The entry path is run context: locators cannot prove source ownership.
fn not_admitted(script: &CheckedScript, error: &RunError) -> String {
    format!(
        "the run is not admitted for {}: {}\n",
        script.path.display(),
        admission_words(error)
    )
}

/// The profile `bind` makes over `interface`, which may come from the
/// cache; when it does not bind, as a forged entry might not, the one
/// over `cold`, the interface checked again without the cache.
fn bound<P>(
    bind: impl Fn(Interface) -> Result<P, RunError>,
    interface: Interface,
    cold: impl FnOnce() -> Interface,
) -> P {
    bind(interface)
        .or_else(|_| bind(cold()))
        .unwrap_or_else(|error| panic!("the std profile: {error:?}"))
}

/// What a gate refusal means to a script's author, as [`Host::run`]
/// words it.
#[must_use]
pub fn admission_words(error: &RunError) -> String {
    match error {
        RunError::Incomplete { .. } => {
            "admission cannot follow every host call this code may make".into()
        }
        RunError::MissingMember { .. } => {
            "the std host does not implement this member".into()
        }
        RunError::IncompatibleInterface { .. } => {
            "the std host's handler does not fit this member's declaration"
                .into()
        }
        RunError::UnsupportedTransport { .. } => {
            "the std host cannot carry this member's values".into()
        }
        RunError::MissingIntrinsic { .. }
        | RunError::IncompatibleIntrinsic { .. } => {
            "this runtime lacks an intrinsic the code uses".into()
        }
        RunError::ValueProof { .. } => {
            "admission cannot prove an internal value's type or provenance"
                .into()
        }
        RunError::InputMismatch { .. }
        | RunError::InvalidInputReference { .. } => {
            "the input does not fit the script's input spot".into()
        }
        RunError::LimitExceeded { bound, .. } => {
            let bound = match bound {
                RunBound::Nodes => "nodes",
                RunBound::Edges => "edges",
                RunBound::Members => "members",
                RunBound::Work => "work",
            };
            format!("the run exceeds the admission limit on {bound}")
        }
        RunError::InputArity { spots } => {
            vm::InputError { spots: *spots }.to_string()
        }
        // A defect of the std profile or admission itself, named by its variant.
        error => {
            let debug = format!("{error:?}");
            let name = debug.split([' ', '{']).next().unwrap_or_default();
            format!("an internal admission error ({name})")
        }
    }
}

/// The host input the program's last line takes: none when it is not
/// a function, the input read as text or bytes for a `String` or
/// `Vec<U8>` spot.
///
/// # Errors
/// The refusal's reason: any other open spot, several, input that
/// cannot be read, or input that is not UTF-8 for a `String` spot.
pub fn input(
    program: &Program,
    input: &mut dyn Read,
) -> Result<Option<Value>, String> {
    let spot = match vm::input_spot(program) {
        Ok(spot) => spot,
        Err(error) if error.spots == 0 => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let tables = program.tables.borrow();
    let text = match prelude_label(&tables, &spot) {
        Some("String") => true,
        // `U8` lowers to `Integer` with its limit as an entry, so a
        // `Vec<U8>` spot is a vector of integers here.
        Some("Vec")
            if matches!(&spot, ir::Type::Meaning { arguments, .. }
                if arguments.first().and_then(|element| {
                    prelude_label(&tables, element)
                }) == Some("Integer")) =>
        {
            false
        }
        _ => {
            return Err(String::from(
                "host input enters only a String or Vec<U8> spot",
            ))
        }
    };
    decode(input, text).map(Some)
}

/// The host input for the spot admission describes, read once from
/// `input`: text or bytes. [`Host::run`] reads its input this way.
///
/// # Errors
/// The refusal's reason: any other spot, input that cannot be read, or
/// input that is not UTF-8 for a text spot.
pub fn read_input(
    descriptor: InputDescriptor,
    input: &mut dyn Read,
) -> Result<Value, String> {
    match descriptor {
        InputDescriptor::Text => decode(input, true),
        InputDescriptor::Bytes => decode(input, false),
        _ => Err(String::from(
            "host input enters only a String or Vec<U8> spot",
        )),
    }
}

/// The whole input read once, as text or as bytes.
fn decode(input: &mut dyn Read, text: bool) -> Result<Value, String> {
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .map_err(|error| format!("cannot read the input: {error}"))?;
    if text {
        String::from_utf8(bytes)
            .map(|text| Value::text(&text))
            .map_err(|_| String::from("the input is not UTF-8 text"))
    } else {
        Ok(Value::bytes(&bytes))
    }
}

/// A `Host` Fault at the installed main line, as [`refusal`] makes one.
fn main_fault(view: &RunView<'_>, reason: String) -> Fault {
    let node = &view.tables().nodes[view.bodies()[view.main()].node];
    Fault {
        span: node.span,
        namespace: node.namespace,
        reason: Reason::Host(reason),
    }
}

/// The `Host` Fault of a run refused before any effect, at the
/// program's last line.
#[must_use]
pub fn refusal(program: &Program, reason: &str) -> Fault {
    let tables = program.tables.borrow();
    let node = &tables.nodes[program.bodies[program.main].node];
    Fault {
        span: node.span,
        namespace: node.namespace,
        reason: Reason::Host(String::from(reason)),
    }
}

/// The exit code of a run that ended: 0 a value, 1 an `Err` value or
/// a Fault.
#[must_use]
pub fn exit_code(result: &Result<Value, Fault>, tables: &ir::Tables) -> u8 {
    match result {
        Err(_) => 1,
        Ok(Value::Record(record))
            if Some(record.meaning) == Prelude::new(tables).result
                && record.constructor == 1 =>
        {
            1
        }
        Ok(_) => 0,
    }
}

/// The label of a prelude meaning.
fn prelude_label<'t>(tables: &'t ir::Tables, ty: &ir::Type) -> Option<&'t str> {
    let ir::Type::Meaning { index, .. } = ty else {
        return None;
    };
    let meaning = &tables.meanings[*index];
    (Some(meaning.namespace) == tables.prelude_namespace)
        .then_some(meaning.label.as_str())
}

#[cfg(test)]
mod profile_cache_tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn a_refusal_without_a_span_gives_only_run_context() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Documentation/examples/hello.fipe");
        let script = load_checked(&path).unwrap();
        assert_eq!(
            not_admitted(&script, &RunError::InvalidCall),
            format!(
                "the run is not admitted for {}: an internal admission error (InvalidCall)\n",
                path.display()
            )
        );
    }

    #[test]
    fn an_internal_value_refusal_keeps_its_program_proof_wording() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Documentation/examples");
        let script = load_checked(&dir.join("hello.fipe")).unwrap();
        let mut host = Host::new(Policy::new(&dir, &[]).unwrap());
        let error = RunError::ValueProof {
            at: fipe::admission::Locator::default(),
        };
        let (result, exit) =
            host.refuse_checked(&script, Refusal::Admission(error));
        let refused = result.unwrap_err();
        assert_eq!(exit, 2);
        let words = String::from_utf8(refused.error).unwrap();
        assert_eq!(
            words,
            format!(
                "the run is not admitted for {}: admission cannot prove an internal value's type or provenance\n",
                script.path.display()
            )
        );
    }

    #[test]
    fn checked_runs_on_one_host_share_one_profile() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../Documentation/examples");
        let script = load_checked(&dir.join("hello.fipe")).unwrap();
        let mut host = Host::new(Policy::new(&dir, &[]).unwrap());
        let cell = &host.profiles[SourceProfile::Legacy as usize];
        assert!(cell.get().is_none());
        let (first, exit) = host.run(&script, &mut io::empty(), None);
        assert_eq!(exit, 0);
        let cell = &host.profiles[SourceProfile::Legacy as usize];
        let built = Rc::clone(cell.get().unwrap());
        let (second, again) = host.run(&script, &mut io::empty(), None);
        assert_eq!(again, 0);
        let cell = &host.profiles[SourceProfile::Legacy as usize];
        assert!(Rc::ptr_eq(&built, cell.get().unwrap()));
        assert!(host.profiles[1..].iter().all(|cell| cell.get().is_none()));
        let (first, second) = (first.unwrap(), second.unwrap());
        assert_eq!(first.success, second.success);
        assert_eq!(first.success, b"12\n");
    }

    #[test]
    fn an_interface_that_does_not_bind_is_checked_again_cold() {
        // A forged cached interface is refused by `Profile::new`; the
        // binder here refuses every interface but the cold one.
        let mut declarations = Declarations::new();
        declarations
            .module("host", "pub good: Integer -> Integer")
            .unwrap();
        let forged =
            Interface::check(&declarations, &[], Limits::default()).unwrap();
        let cold = SourceProfile::Standard.interface(None);
        let members = cold.members().len();
        let bind = |interface: Interface| {
            if interface.members().len() == members {
                Host::profile(interface)
            } else {
                Err(RunError::InvalidProfile { selector: 0 })
            }
        };
        let rebuilt = std::cell::Cell::new(0);
        let cold = || {
            rebuilt.set(rebuilt.get() + 1);
            SourceProfile::Standard.interface(None)
        };
        bound(bind, forged, cold);
        assert_eq!(rebuilt.get(), 1);
        // An interface that binds is kept.
        bound(bind, SourceProfile::Standard.interface(None), cold);
        assert_eq!(rebuilt.get(), 1);
    }
}

#[cfg(test)]
mod declaration_tests {
    use super::*;

    #[test]
    fn declaration_clones_are_independent_across_threads() {
        let expected = declarations();
        let mut edited = declarations();
        edited.prelude.module.entries.clear();
        edited.prelude.values.clear();
        edited.commands.as_mut().unwrap().values.clear();
        edited.modules.clear();
        assert_ne!(edited, expected);
        assert_eq!(expected, declarations());
        assert_eq!(expected, std::thread::spawn(declarations).join().unwrap());
        assert!(core::ptr::eq(
            DECLARATIONS[0].get().unwrap(),
            std::thread::spawn(|| DECLARATIONS[0].get().unwrap())
                .join()
                .unwrap(),
        ));
    }
}
