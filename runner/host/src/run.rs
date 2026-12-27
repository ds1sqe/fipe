#![deny(clippy::wildcard_enum_match_arm)]

use crate::{cache::Cache, input, CheckedScript, PrepareProfile, Script};
use fipe_admit::admit::{
    AcquireError, CheckedMachine, RunError, RunLimits, RunView,
};
use fipe_base::{error, token::Source};
use fipe_check::check;
use fipe_embed::embed::{
    self,
    run::{Fault, Observation},
    Outcome, Reply,
};
use fipe_hir::hir;
use fipe_host::{display_path, Host, Sink};
use fipe_host_contract::{offers::CallId, CheckedDeclarations};
use fipe_mir::mir::Program;
use fipe_semantic::decl;
use fipe_value::value::{Prelude, Reason, Value};
use std::{fmt, io::Read, rc::Rc};

/// Why a checked run was refused before any effect or output.
///
/// ```
/// use fipe_host_runner::Refusal;
/// let error = Refusal::InputRead("stream closed".into());
/// assert_eq!(error.to_string(), "cannot read the input: stream closed");
/// assert_eq!(Refusal::InputUtf8.to_string(), "the input is not UTF-8 text");
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The output streams failed before; nothing was proved or read.
    Output(String),
    /// The admission gate refused a program proof or its input: before input was read,
    /// or after, when the read value does not fit.
    Admission(RunError),
    /// A spot that takes neither text nor bytes. No input was read.
    InputSpot,
    /// A read stopped with this message from the input stream.
    InputRead(String),
    /// The bytes read for a text spot were not UTF-8.
    InputUtf8,
}

impl Refusal {
    /// The entry for this refusal, including an admission error's own entry.
    ///
    /// ```
    /// use fipe_host_runner::Refusal;
    /// assert_eq!(Refusal::InputSpot.entry().id, "HST006");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static error::Entry {
        match self {
            Self::Output(_) => &error::hst::OUTPUT,
            Self::Admission(error) => error.entry(),
            Self::InputSpot => &error::hst::INPUT_SPOT,
            Self::InputRead(_) => &error::hst::INPUT_READ,
            Self::InputUtf8 => &error::hst::INPUT_UTF8,
        }
    }

    /// The kind of the underlying reason.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_host_runner::Refusal;
    /// assert_eq!(Refusal::InputUtf8.kind(), Kind::Refused);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> error::Kind {
        self.entry().kind
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Output(reason) => f.write_str(reason),
            Self::Admission(error) => error.fmt(f),
            Self::InputSpot => {
                f.write_str("host input enters only a String or Vec<U8> spot")
            }
            Self::InputRead(error) => {
                write!(f, "cannot read the input: {error}")
            }
            Self::InputUtf8 => f.write_str("the input is not UTF-8 text"),
        }
    }
}

/// A checked run refused before any effect, with exit 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub refusal: Refusal,
    /// The located refusal on the error output, unless the streams
    /// took it.
    pub error: Vec<u8>,
}

/// Run scripts and dispatch calls on the std host. Implemented only for [`Host`].
///
/// ```
/// use fipe_admit::admit::{CheckedMachine, RunLimits};
/// use fipe_host::{checked_declarations, Host, Policy};
/// use fipe_host_runner::HostRun;
/// let mut host = Host::new(Policy::none());
/// let table = Host::offers(checked_declarations()).unwrap();
/// let mut machine = CheckedMachine::new(std::rc::Rc::new(table), None);
/// assert!(host.dispatch(&mut machine, RunLimits::default()).is_err());
/// ```
pub trait HostRun: crate::sealed::Host + Sized {
    /// Run a [`load_checked`](crate::load_checked) script under a budget, admission first
    /// (the C8 order); `fipe run` runs scripts this way:
    ///
    /// 1. A known failed stream refuses the run; nothing is proved,
    ///    reset or read.
    /// 2. [`CheckedMachine::run_with_input_from`] proves the whole run
    ///    against [`fipe_host::Host::offers`], then reads `input` once, only for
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
    /// The entry path uses [`display_path`]. Locators do not prove source
    /// ownership, so no site is shown. Reader and output refusals keep
    /// the wording of [`HostRun::run_trusted`]. Nothing falls back to the
    /// trusted path.
    ///
    /// An admitted run gives its observation and the exit code: 0 a
    /// value, 1 an `Err` value, Fault or new output failure. A failure of
    /// the final flush turns only a successful result into that Fault; a
    /// secondary output failure preserves a primary Fault.
    ///
    /// The script's [`fipe_host::SourceProfile`] selects the declarations
    /// to check and thus the handler table. A missing implementation
    /// gives `MissingMember`.
    ///
    /// # Panics
    /// Panics if the std host cannot bind its own freshly checked
    /// declarations.
    ///
    /// ```
    /// use fipe_host::{Host, Policy};
    /// use fipe_host_runner::{load_checked, HostRun};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let dir = std::env::temp_dir().join(format!("fipe-run-{}", std::process::id()));
    /// std::fs::create_dir(&dir)?;
    /// let path = dir.join("main.fipe");
    /// std::fs::write(&path, "42")?;
    /// let script = load_checked(&path)?;
    /// let mut host = Host::new(Policy::none());
    /// let (result, exit) = host.run(&script, &mut std::io::empty(), None);
    /// assert_eq!(exit, 0);
    /// assert_eq!(result.unwrap().success, b"42\n");
    /// std::fs::write(&path, "a b => a")?;
    /// let script = load_checked(&path)?;
    /// let (result, exit) = host.run(&script, &mut std::io::empty(), None);
    /// std::fs::remove_dir_all(dir)?;
    /// assert_eq!(exit, 2);
    /// let line = String::from_utf8(result.unwrap_err().error)?;
    /// assert_eq!(line.lines().count(), 1);
    /// let shown = fipe_host::display_path(&path);
    /// assert!(line.starts_with(&format!("the run is not admitted for {shown}:")));
    /// assert!(line.contains("main.fipe: error[ADM010] admission.input-arity:"));
    /// # Ok(())
    /// # }
    /// ```
    fn run(
        &mut self,
        script: &CheckedScript,
        input: &mut dyn Read,
        budget: Option<u64>,
    ) -> (Result<Observation, Refused>, u8);

    /// Run a [`load`](crate::load)ed script on the legacy trusted path, with no
    /// admission: the run starts at once and each host call is answered
    /// as it comes, so a script makes its effects before anything it
    /// reaches later could be refused. Use it only for trusted scripts;
    /// [`HostRun::run`] proves the run first.
    ///
    /// Host input comes from `input` when the last line opens a `String`
    /// or `Vec<U8>` spot; main lines and Faults are written by the sink
    /// policy. The observation and the exit code: 0 a value, 1 an `Err`
    /// value, Fault or new output failure, 2 input or a known failed
    /// stream refused before any effect. A secondary output failure
    /// preserves a primary Fault.
    ///
    /// ```
    /// use fipe_host::{Host, Policy};
    /// use fipe_host_runner::{load, HostRun};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// let dir = std::env::temp_dir().join(format!("fipe-run_trusted-{}", std::process::id()));
    /// std::fs::create_dir(&dir)?;
    /// let path = dir.join("main.fipe");
    /// std::fs::write(&path, "42")?;
    /// let script = load(&path)?;
    /// let mut host = Host::new(Policy::none());
    /// let (result, exit) = host.run_trusted(&script, &mut std::io::empty(), None);
    /// std::fs::remove_dir_all(dir)?;
    /// assert_eq!(exit, 0);
    /// assert_eq!(result.success, b"42\n");
    /// # Ok(())
    /// # }
    /// ```
    fn run_trusted(
        &mut self,
        script: &Script,
        input: &mut dyn Read,
        budget: Option<u64>,
    ) -> (Observation, u8);

    /// Dispatch the machine's owed call to its handler, as
    /// [`CheckedMachine::dispatch`] does, except that a granted positive
    /// `time_effects.sleep` parks on the engine timer instead of
    /// blocking: the reply is then `None` and the call stays owed until
    /// [`Host::poll`] gives its reply. Only this method parks, so a
    /// plain `machine.dispatch(host)` always answers. One call is parked
    /// at a time: a new park abandons an earlier parked operation.
    ///
    /// # Errors
    /// The [`CheckedMachine::dispatch`] refusals.
    ///
    /// ```
    /// use fipe_admit::admit::{CheckedMachine, RunLimits};
    /// use fipe_host::{checked_declarations, Host, Policy};
    /// use fipe_host_runner::HostRun;
    /// use std::rc::Rc;
    ///
    /// let mut host = Host::new(Policy::none());
    /// let offers = Rc::new(Host::offers(checked_declarations()).unwrap());
    /// let mut machine = CheckedMachine::new(offers, None);
    /// // The machine has no outstanding call.
    /// assert!(host.dispatch(&mut machine, RunLimits::default()).is_err());
    /// ```
    fn dispatch(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        limits: RunLimits,
    ) -> Result<(CallId, Option<Reply>), RunError>;

    /// Reuse checked declarations from `cache` for each profile. The host
    /// refuses every script write, append and removal at or under the
    /// cache root, even inside a write root. Load the script with
    /// [`load_checked_cached`](crate::load_checked_cached) over the same cache.
    /// Outside Unix, [`Cache::at`] refuses every directory, so there is no
    /// cache to pass.
    ///
    /// ```
    /// use fipe_host::{Host, Policy};
    /// use fipe_host_runner::{cache::Cache, load_checked_cached, HostRun};
    ///
    /// # fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # #[cfg(unix)] {
    /// let dir = std::env::temp_dir().join(format!("fipe-cache-doc-{}", std::process::id()));
    /// std::fs::create_dir(&dir)?;
    /// let cache = Cache::at(&dir.join("cache"))?;
    /// let path = dir.join("main.fipe");
    /// std::fs::write(&path, r#"put ./cache/new "x""#)?;
    /// let script = load_checked_cached(&path, fipe_host::SourceProfile::Legacy, &cache)?;
    /// let mut host = Host::new(Policy::new(&dir, &[])?).with_cache(cache);
    /// let (result, exit) = host.run(&script, &mut std::io::empty(), None);
    /// assert_eq!(exit, 1);
    /// assert!(String::from_utf8(result.unwrap().error)?.contains("outside the write roots"));
    /// assert!(!dir.join("cache/new").exists());
    /// std::fs::remove_dir_all(dir)?;
    /// # }
    /// # Ok(())
    /// # }
    /// ```
    #[must_use]
    fn with_cache(self, cache: Cache) -> Self;
}

impl HostRun for Host {
    fn run(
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
        let offers = Rc::clone(
            self.offers_by_source[source as usize].get_or_init(|| {
                let cache = self
                    .cache
                    .as_ref()
                    .map(|root| Cache { root: root.clone() });
                let store = cache.as_ref().map(|cache| cache as _);
                Rc::new(bound(
                    Self::offers,
                    source.checked_declarations(store),
                    || source.checked_declarations(None),
                ))
            }),
        );
        let limits = RunLimits::default();
        let mut machine = CheckedMachine::new(offers, budget);
        let started = machine.run_with_input_from(
            &script.executable,
            limits,
            |descriptor| input::read_for_run(descriptor, input),
        );
        let outcome = match started {
            Ok(outcome) => outcome,
            Err(AcquireError::Refused(error)) => {
                return self.refuse_checked(script, Refusal::Admission(error));
            }
            Err(AcquireError::Reader(refusal)) => {
                return self.refuse_checked(script, refusal);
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

    fn run_trusted(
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
                        &error::hst::OUTPUT,
                        &format!("cannot write output: {error}"),
                    );
                }
                let outcome = match input::for_run(program, input) {
                    Ok(input) => match machine.start(input) {
                        Ok(outcome) => outcome,
                        Err(error) => {
                            return self.refuse(
                                program,
                                &script.sources,
                                error.entry(),
                                &error.to_string(),
                            )
                        }
                    },
                    Err((entry, reason)) => {
                        return self.refuse(
                            program,
                            &script.sources,
                            entry,
                            &reason,
                        )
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

    fn dispatch(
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

    fn with_cache(mut self, cache: Cache) -> Self {
        self.policy = self.policy.deny_canonical(cache.root().to_path_buf());
        self.cache = Some(cache.root);
        self
    }
}

pub trait RunInternals: Sized {
    fn drive(
        &mut self,
        machine: &mut check::Execution<'_>,
        program: &Program,
        outcome: Outcome<Result<Value, Fault>>,
    ) -> (Result<Value, Fault>, Vec<(embed::Request, embed::Reply)>);

    fn refuse(
        &mut self,
        program: &Program,
        sources: &[(String, String)],
        entry: &error::Entry,
        reason: &str,
    ) -> (Observation, u8);

    fn drive_checked(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        outcome: Outcome<Result<Value, Fault>>,
        limits: RunLimits,
    ) -> (Result<Value, Fault>, Vec<(embed::Request, embed::Reply)>);

    fn refuse_checked(
        &mut self,
        script: &CheckedScript,
        refusal: Refusal,
    ) -> (Result<Observation, Refused>, u8);
}

impl RunInternals for Host {
    /// Answer each request until the run ends: its result and trace.
    fn drive(
        &mut self,
        machine: &mut check::Execution<'_>,
        program: &Program,
        mut outcome: Outcome<Result<Value, Fault>>,
    ) -> (Result<Value, Fault>, Vec<(embed::Request, embed::Reply)>) {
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
        entry: &error::Entry,
        reason: &str,
    ) -> (Observation, u8) {
        let fault = refusal(program, reason);
        let text = sources.first().map_or("", |(_, text)| text.as_str());
        let at = Source::new(text).line_col(fault.span.start);
        // The observation keeps its Host fault, but the count of open
        // spots is the input error's own diagnostic.
        let line = if *entry == error::run::INPUT_ARITY {
            refusal_line(at, entry, reason)
        } else {
            refusal_line(at, entry, &fault.reason)
        };
        self.sink.error.extend(line.as_bytes());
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

    /// Dispatch owed calls to their handlers until the run ends. Return
    /// its result and trace. Write and flush output around each call as
    /// [`HostRun::run_trusted`] does.
    fn drive_checked(
        &mut self,
        machine: &mut CheckedMachine<'static, Self, Reply>,
        mut outcome: Outcome<Result<Value, Fault>>,
        limits: RunLimits,
    ) -> (Result<Value, Fault>, Vec<(embed::Request, embed::Reply)>) {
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
                        format!(
                            "the run cannot continue: {}",
                            error.diagnostic()
                        ),
                    );
                    return (Err(fault), trace);
                }
            };
        }
    }

    /// A checked run refused before any effect, written to the error
    /// output, and exit 2: a gate refusal with the entry as run context,
    /// any other as the legacy run's Fault at the entry's last line.
    fn refuse_checked(
        &mut self,
        script: &CheckedScript,
        refusal: Refusal,
    ) -> (Result<Observation, Refused>, u8) {
        let message = match &refusal {
            Refusal::Output(_)
            | Refusal::InputSpot
            | Refusal::InputRead(_)
            | Refusal::InputUtf8 => refusal_line(
                script.last_line,
                refusal.entry(),
                Reason::Host(refusal.to_string()),
            ),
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
pub fn not_admitted(script: &CheckedScript, error: &RunError) -> String {
    format!(
        "the run is not admitted for {}: {}\n",
        display_path(&script.path),
        error.diagnostic()
    )
}

/// Build offers with `bind`. If it refuses `checked_declarations`,
/// as it might for a forged cache entry, retry with the declarations
/// that `cold` checks without the cache.
pub fn bound<P>(
    bind: impl Fn(CheckedDeclarations) -> Result<P, RunError>,
    checked_declarations: CheckedDeclarations,
    cold: impl FnOnce() -> CheckedDeclarations,
) -> P {
    bind(checked_declarations)
        .or_else(|_| bind(cold()))
        .unwrap_or_else(|error| {
            panic!("the host's offers were refused: {}", error.diagnostic())
        })
}

/// A checked refusal has no run tables for `Reason::labelled`. The host
/// reason and the input count both have their full detail in `Display`.
fn refusal_line(
    (line, column): (usize, usize),
    entry: &error::Entry,
    reason: impl std::fmt::Display,
) -> String {
    format!(
        "fault in main at {line}:{column}: {}: {}\n",
        entry.label(),
        decl::visible(&reason.to_string())
    )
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
pub fn exit_code(result: &Result<Value, Fault>, tables: &hir::Tables) -> u8 {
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
