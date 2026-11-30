//! Bounded optional std producer. Checked identities are not grants or admission certificates.
pub use crate::buffer::{Accounting, Dimension, Limits, Snapshot};
use crate::buffer::{Book, Charge, Ledger};
use crate::io::{Budget, Caller, Kind};
#[cfg(feature = "native-io")]
mod io;
#[cfg(feature = "native-io")]
mod native_io;
#[cfg(feature = "native-io")]
pub use native_io::*;
#[cfg(feature = "data")]
mod data;
use crate::time::{ClockSource, Due, Error as ClockError, Reading, WallSource};
mod time;
mod timer;
#[cfg(feature = "data")]
pub use data::*;
use std::time::Duration;
pub use timer::Sleep;
mod scope;
use fipe::{
    admission::{
        CheckedMachine, CheckedSession, Executable, Limits as InterfaceLimits,
        ProducerLimits, Profile, ProfileLimits, RunError, RunLimits,
    },
    ast::{Entry, ExprKind, ItemKind},
    check,
    embed::{Outcome, Reply, Request},
    token::Span,
    value::{resource::ResourceDomain, Value},
    vm::Fault,
};
pub use scope::*;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Refusal {
    Source,
    Profile,
    /// A requested facet or member group has no compiled implementation.
    Selection(&'static str),
    Context,
    Busy,
    Exhausted,
    Limit,
    Name,
    Type,
    Issuer,
    Key,
    Session,
    Grant,
    Closed,
    Setup,
    Association,
    Input,
    /// The run can reach a member the profile has no entry for.
    Member,
    Range,
    Stale,
    Clock,
    Budget(Dimension),
}
impl From<fipe_io::AccountingError> for Refusal {
    fn from(error: fipe_io::AccountingError) -> Self {
        match error {
            fipe_io::AccountingError::Exhausted => Self::Exhausted,
            fipe_io::AccountingError::Budget(dimension) => {
                Self::Budget(dimension)
            }
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Terminal {
    Text(Rc<str>),
    Error(std::io::ErrorKind),
    Abandoned,
    Cancelled,
    TimedOut,
    ClockFault(ClockError),
    /// A sleep result published by the original operation.
    Timer(Result<(), ClockError>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Site {
    pub source: Rc<str>,
    pub namespace: usize,
    pub span: Span,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub id: u64,
    pub generation: u64,
    pub start: Site,
    pub terminal: Option<Terminal>,
    pub attempts: u64,
    pub publications: u64,
    pub deliveries: u64,
    pub physical: bool,
}
#[derive(Clone, Default)]
pub struct Drive {
    pub pending: usize,
    pub retired: usize,
    pub published: usize,
    #[cfg(feature = "native-io")]
    pub old: Vec<Retired>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum WorkOutcome {
    #[cfg(feature = "native-io")]
    Read(ReadOutcome),
    /// The completed sleep, after joining its worker.
    Timer(Result<(), ClockError>),
    Cancelled,
    TimedOut,
    /// A required deadline comparison failed at the operation start site.
    Fault {
        fault: Fault,
        source: Rc<str>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Cause {
    Requested,
    SiblingFailed,
    ScopeExit,
    Deadline,
    /// A required deadline comparison failed, rather than reaching its due time.
    ClockFault(ClockError),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelStatus {
    pub requested: Option<Cause>,
    pub acknowledged: bool,
    pub physical: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    pub admitted: Result<Reading, ClockError>,
    pub deadline: Option<Deadline>,
    pub checkpoint: Option<Result<Reading, ClockError>>,
}
impl Site {
    fn clock_fault(&self, error: ClockError) -> Fault {
        Fault {
            span: self.span,
            namespace: self.namespace,
            reason: fipe::value::Reason::Host(format!("{error:?}")),
        }
    }
}
#[derive(Clone)]
pub struct Cancel {
    state: Rc<RefCell<State>>,
    control: Rc<RefCell<Control>>,
}
#[derive(Clone)]
pub struct CancelRequest {
    control: Rc<RefCell<Control>>,
}
impl CancelRequest {
    #[must_use]
    pub fn status(&self) -> CancelStatus {
        self.control.borrow().status.clone()
    }
}
impl Cancel {
    #[must_use]
    pub fn status(&self) -> CancelStatus {
        self.control.borrow().status.clone()
    }
    pub fn request(&self) -> Result<CancelRequest, Refusal> {
        let state = self.state.borrow();
        if !state.cancel_granted {
            return Err(Refusal::Grant);
        }
        self.control.borrow_mut().request_stop(Cause::Requested);
        state.clock.native.wake();
        Ok(CancelRequest {
            control: self.control.clone(),
        })
    }
    // Drives retirement through the shared state; the status is optional.
    #[allow(clippy::must_use_candidate)]
    pub fn retire(&self) -> CancelStatus {
        self.state.borrow_mut().drive();
        self.status()
    }
}
/// Absolute deadlines belong to one immutable Host clock domain.
pub type Deadline = Due;
/// Failure to publish supplier ticks through a Host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockAdvanceError {
    /// The Host owns a Standard source. Refusal leaves its clock unchanged.
    StandardSource,
    /// A custom source rejected the tick with its original clock reason.
    Clock(ClockError),
}
#[derive(Clone, Default)]
pub enum OperationOptions {
    #[default]
    None,
    /// Convert once at admission; durations over u64 nanoseconds refuse `Refusal::Clock`.
    After(Duration),
    At(Deadline),
}
/// Session-owned endpoints and bounded work cache. Defaults deny all grants.
pub struct Host {
    state: Rc<RefCell<State>>,
}
impl Host {
    pub fn with_limits(global: Limits) -> Result<Self, Refusal> {
        Self::with_clock_source(global, ClockSource::standard())
    }
    /// Own one supplied clock source for all deadlines and timing observations.
    pub fn with_clock_source(
        global: Limits,
        source: ClockSource,
    ) -> Result<Self, Refusal> {
        if global.stops == 0
            || global.attempts == 0
            || global.deliveries == 0
            || global.observations == 0
        {
            return Err(Refusal::Profile);
        }
        let host = Self::from_clock_source(source);
        host.state.borrow_mut().budget = Some(Ledger::new(global));
        Ok(host)
    }
    /// Configure global limits and a distinct standalone io caller Book.
    /// Without this pair, a standalone [`Host::budget`] is `Unavailable`.
    pub fn with_io_limits(
        global: Limits,
        caller: Limits,
    ) -> Result<Self, Refusal> {
        let host = Self::with_limits(global)?;
        host.state.borrow_mut().caller = Some(Caller::new(caller));
        Ok(host)
    }
    /// Acquire the standalone caller's io budget; scopes use [`Scope::budget`].
    pub fn budget(&self) -> Result<Budget, Kind> {
        let state = self.state.borrow();
        Budget::acquire(
            &state.domain,
            state.generation,
            state.budget.as_ref(),
            state.caller.as_ref(),
        )
    }
    /// The Host identity and session generation a budget is bound to.
    pub(crate) fn session(&self) -> (ResourceDomain, u64) {
        let state = self.state.borrow();
        (state.domain.clone(), state.generation)
    }
    /// Supplier control: publish custom ticks without sampling platform time.
    /// Standard sources refuse with `ClockAdvanceError::StandardSource` without
    /// poisoning or otherwise changing the clock.
    pub fn advance_clock(&self, tick: u64) -> Result<u64, ClockAdvanceError> {
        let state = self.state.borrow();
        if !state.clock.is_custom() {
            return Err(ClockAdvanceError::StandardSource);
        }
        state.clock.advance(tick).map_err(ClockAdvanceError::Clock)
    }
    /// Supplier control: permanently retire the original clock domain.
    pub fn retire_clock(&self) {
        self.state.borrow().clock.retire();
    }
    /// Supplier control: preserve the first detected provider failure.
    // Publishing poison is useful even when the caller does not need the reason.
    #[allow(clippy::must_use_candidate)]
    pub fn clock_provider_failed(&self) -> ClockError {
        self.state.borrow().clock.provider_failed()
    }
    /// Supplier control: source loss fails required comparisons but cleanup remains possible.
    pub fn set_clock_available(&self, available: bool) {
        self.state.borrow().clock.set_available(available);
    }
    /// Observe the same domain used in timing reports and deadline enforcement.
    pub fn clock_now(&self) -> Result<Reading, ClockError> {
        self.state.borrow().clock.now()
    }
    /// Check a retained deadline, rejecting foreign domains and unusable clocks.
    pub fn deadline_reached(
        &self,
        deadline: &Deadline,
    ) -> Result<bool, ClockError> {
        self.state.borrow().clock.is_due(deadline)
    }
    pub fn accounting(&self) -> Result<Accounting, Refusal> {
        self.state
            .borrow()
            .budget
            .as_ref()
            .map(Ledger::accounting)
            .ok_or(Refusal::Profile)
    }
    pub fn deadline_after(
        &self,
        duration: Duration,
    ) -> Result<Deadline, Refusal> {
        self.state
            .borrow()
            .deadline_after(duration)
            .map(|(_, due)| due)
    }
    pub fn grant_cancel(&mut self, granted: bool) {
        self.state.borrow_mut().cancel_granted = granted;
    }
    #[must_use]
    pub fn physical(&self) -> usize {
        self.state.borrow().physical()
    }
    pub fn drive(&mut self) -> Drive {
        self.state.borrow_mut().drive()
    }
    #[must_use]
    pub fn retirement(&self) -> Retirement {
        Retirement(self.state.clone())
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        let mut state = self.state.borrow_mut();
        state.alive = false;
        #[cfg(feature = "data")]
        state.data.registry.borrow_mut().clear();
        let _ = state.invalidate();
    }
}
/// Retain explicitly to drive and join old jobs after reset or Host wrapper loss.
#[derive(Clone)]
pub struct Retirement(Rc<RefCell<State>>);
impl Retirement {
    // Drives retirement through the shared state; the report is optional.
    #[allow(clippy::must_use_candidate)]
    pub fn drive(&self) -> Drive {
        self.0.borrow_mut().drive()
    }
    pub fn accounting(&self) -> Result<Accounting, Refusal> {
        self.0
            .borrow()
            .budget
            .as_ref()
            .map(Ledger::accounting)
            .ok_or(Refusal::Profile)
    }
    #[must_use]
    pub fn physical(&self) -> usize {
        self.0.borrow().physical()
    }
}

impl Retirement {
    /// Physically retained jobs from abandoned generations.
    #[must_use]
    pub fn pending(&self) -> Vec<Status> {
        self.0
            .borrow()
            .operations
            .debt
            .iter()
            .map(|d| d.status.clone())
            .collect()
    }

    /// Current operations and their retained physical retirement debt.
    #[must_use]
    pub fn status(&self) -> Vec<Status> {
        let state = self.0.borrow();
        state
            .operations
            .works
            .iter()
            .map(|w| w.status.clone())
            .chain(state.operations.debt.iter().map(|d| d.status.clone()))
            .collect()
    }
}

struct ContextState {
    identity: ResourceDomain,
    executions: Vec<Weak<RefCell<Running>>>,
}
mod operations;
use operations::Control;
mod state;
use state::State;
mod routing;
pub use routing::{Observer, Progress};
use routing::{Route, Running};
pub(crate) mod interface;
use self::interface::Call;
#[cfg(any(feature = "native-io", feature = "data"))]
use self::routing::Pending;
use interface::{declarations, profile, Machine, WorkProfile};
pub use interface::{IoGroups, Selection, TimeGroups, Withheld};
const fn refusal(error: &RunError) -> Refusal {
    match error {
        RunError::InputArity { .. }
        | RunError::InputMismatch { .. }
        | RunError::InvalidInputReference { .. } => Refusal::Input,
        RunError::MissingMember { .. } => Refusal::Member,
        RunError::InvalidCall | RunError::AlreadyDispatched => {
            Refusal::Association
        }
        _ => Refusal::Profile,
    }
}

/// One original checked session over selected canonical facets and sources.
///
/// Prepared programs may import supplied sources and contain one closed
/// expression, with local block bindings. Every execution uses one profile.
pub struct Context {
    session: CheckedSession,
    declarations: fipe::decl::Declarations,
    sources: &'static [fipe::library::Source<'static>],
    imports: String,
    profile: Rc<WorkProfile>,
    source: Rc<str>,
    shared: Rc<RefCell<ContextState>>,
    serial: u64,
}
impl Default for Context {
    fn default() -> Self {
        Self::withholding(&[])
    }
}
/// Private code/context pairing, not an artifact/admission certificate.
#[derive(Clone)]
pub struct Checked {
    code: Executable,
    context: ResourceDomain,
    source: Rc<str>,
}
pub struct Execution(Rc<RefCell<Running>>);
impl Context {
    /// Install selected canonical declarations and run `imports` in one session.
    ///
    /// Registration order is `time_types`, `time_effects`, `io_types`,
    /// `io_effects`, `app.work`, `app.data`, skipping unselected facets.
    /// Source requests are answered only from `sources`, and Core caches each
    /// loaded source in the session.
    /// No declaration text or host handler comes from the consumer.
    /// Unselected facets are absent; installed members without entries are
    /// refused at execution admission before any host call. Unsupported facets
    /// or time groups return [`Refusal::Selection`]; bad or unknown sources
    /// return [`Refusal::Source`].
    pub fn new(
        selection: &Selection<'_>,
        sources: &'static [fipe::library::Source<'static>],
        imports: &str,
    ) -> Result<Self, Refusal> {
        selection.validate()?;
        if sources.iter().enumerate().any(|(index, source)| {
            sources[..index]
                .iter()
                .any(|prior| prior.name == source.name)
        }) {
            return Err(Refusal::Source);
        }
        let declarations = declarations(selection);
        let profile = profile(&declarations, selection);
        Self::with_profile(declarations, sources, imports, profile)
    }
    fn with_profile(
        declarations: fipe::decl::Declarations,
        sources: &'static [fipe::library::Source<'static>],
        imports: &str,
        profile: Rc<WorkProfile>,
    ) -> Result<Self, Refusal> {
        let mut session = CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            InterfaceLimits::default(),
            ProducerLimits::default(),
        )
        .map_err(|_| Refusal::Profile)?;
        let report = Self::line(&mut session, sources, imports)?;
        Ok(Self {
            source: report.source().into(),
            session,
            declarations,
            sources,
            imports: imports.into(),
            profile,
            shared: Rc::new(RefCell::new(ContextState {
                identity: ResourceDomain::new(),
                executions: vec![],
            })),
            serial: 0,
        })
    }
    fn line(
        session: &mut CheckedSession,
        sources: &[fipe::library::Source<'_>],
        source: &str,
    ) -> Result<fipe::admission::CheckedReport, Refusal> {
        let mut outcome = session.line(source);
        loop {
            match outcome {
                Outcome::Done(report) => {
                    let report = report.map_err(|_| Refusal::Source)?;
                    if !report.diagnostics().is_empty() {
                        return Err(Refusal::Source);
                    }
                    return Ok(report);
                }
                Outcome::Request(Request::File { stem }) => {
                    let text = sources
                        .iter()
                        .find(|source| source.name == stem)
                        .map(|source| source.text.to_owned());
                    outcome = session
                        .reply(Reply::File(text))
                        .map_err(|_| Refusal::Source)?;
                }
                Outcome::Request(Request::Call { .. }) => {
                    return Err(Refusal::Source)
                }
            }
        }
    }
    /// Select all compiled legacy facets, omitting the named work/data labels.
    /// A run reaching an omitted member refuses before any host call.
    ///
    /// # Panics
    /// If the engine's canonical declarations or legacy imports do not check.
    #[must_use]
    pub fn withholding(withheld: &[&str]) -> Self {
        let selection = Selection {
            time: None,
            io: None,
            work: cfg!(feature = "native-io").then_some(Withheld(withheld)),
            data: cfg!(feature = "data").then_some(Withheld(withheld)),
        };
        let mut imports = String::new();
        if selection.work.is_some() {
            imports.push_str("use app.work\n");
        }
        if selection.data.is_some() {
            imports.push_str("use app.data\n");
        }
        Self::new(&selection, &[], imports.trim_end()).unwrap()
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn prepare(&mut self, source: &str) -> Result<Checked, Refusal> {
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        let module = fipe::parse::parse_line(fipe::lex::lex(source))
            .map_err(|_| Refusal::Source)?;
        let mut expressions = 0;
        for entry in &module.entries {
            match entry {
                Entry::Item(item)
                    if matches!(item.kind, ItemKind::Use { .. }) => {}
                Entry::Line(id)
                    if !matches!(
                        module.expr(*id).unwrap().kind,
                        ExprKind::Bind { .. }
                    ) =>
                {
                    expressions += 1;
                }
                _ => return Err(Refusal::Profile),
            }
        }
        if expressions != 1 {
            return Err(Refusal::Profile);
        }
        let report = Self::line(&mut self.session, self.sources, source)?;
        let code = report.into_executable().ok_or(Refusal::Source)?;
        self.serial = serial;
        self.source = code.source().into();
        Ok(Checked {
            source: self.source.clone(),
            code,
            context: self.shared.borrow().identity.clone(),
        })
    }
    pub fn execute(
        &mut self,
        host: &mut Host,
        checked: &Checked,
        input: Option<Value>,
    ) -> Result<(Execution, Progress), Refusal> {
        let identity = self.shared.borrow().identity.clone();
        if identity != checked.context {
            return Err(Refusal::Context);
        }
        {
            let state = host.state.borrow();
            if state.context.as_ref().is_some_and(|c| c != &identity) {
                return Err(Refusal::Context);
            }
        }
        let mut machine = Machine::new(self.profile.clone(), Some(100_000));
        let limits = RunLimits::default();
        let outcome = match input {
            Some(input) => machine.run_with_input(&checked.code, input, limits),
            None => machine.run(&checked.code, limits),
        }
        .map_err(|error| refusal(&error))?;
        host.state.borrow_mut().context = Some(identity.clone());
        let mut running = Running {
            machine,
            code: checked.code.clone(),
            source: checked.source.clone(),
            context: identity,
            execution: ResourceDomain::new(),
            call: None,
            pending: None,
            valid: true,
        };
        let progress = running.pump(host, outcome);
        let execution = Execution(Rc::new(RefCell::new(running)));
        let mut shared = self.shared.borrow_mut();
        shared.executions.retain(|e| e.strong_count() > 0);
        shared.executions.push(Rc::downgrade(&execution.0));
        Ok((execution, progress))
    }
    /// Preflight generations, invalidate observers, abandon Machines, then revoke old resources.
    /// Rebuild the checked session without changing the Host clock or retained deadlines.
    pub fn reset(&mut self, host: &mut Host) -> Result<Vec<Status>, Refusal> {
        let generation = host
            .state
            .borrow()
            .generation
            .checked_add(1)
            .ok_or(Refusal::Exhausted)?;
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        {
            let state = host.state.borrow();
            if state
                .context
                .as_ref()
                .is_some_and(|c| c != &self.shared.borrow().identity)
            {
                return Err(Refusal::Context);
            }
        }
        #[cfg(feature = "data")]
        host.state
            .borrow()
            .data
            .registry
            .borrow()
            .preflight_reset()
            .map_err(|_| Refusal::Exhausted)?;
        let fresh = Self::with_profile(
            self.declarations.clone(),
            self.sources,
            &self.imports,
            Rc::clone(&self.profile),
        )?;
        for execution in &self.shared.borrow().executions {
            if let Some(execution) = execution.upgrade() {
                let mut e = execution.borrow_mut();
                e.pending = None;
                e.call = None;
                e.valid = false;
                e.machine.abandon();
            }
        }
        let abandoned = {
            let mut state = host.state.borrow_mut();
            #[cfg(feature = "data")]
            state.data.registry.borrow_mut().reset();
            let abandoned = state.invalidate();
            state.generation = generation;
            state.operations.next = 0;
            #[cfg(feature = "native-io")]
            {
                state.native.fail_setup = false;
            }
            abandoned
        };
        *self = Self {
            serial,
            profile: Rc::clone(&self.profile),
            ..fresh
        };
        Ok(abandoned)
    }
}
impl Execution {
    /// Reuse this Machine only after its previous request was answered, in its original context.
    pub fn run(
        &mut self,
        context: &Context,
        host: &mut Host,
        checked: &Checked,
        input: Option<Value>,
    ) -> Result<Progress, Refusal> {
        let mut running = self.0.borrow_mut();
        if running.pending.is_some() {
            return Err(Refusal::Busy);
        }
        if !running.valid
            || running.context != context.shared.borrow().identity
            || running.context != checked.context
        {
            return Err(Refusal::Context);
        }
        {
            let state = host.state.borrow();
            if state.context.as_ref() != Some(&running.context) {
                return Err(Refusal::Context);
            }
        }
        let limits = RunLimits::default();
        let outcome = match input {
            Some(input) => {
                running.machine.run_with_input(&checked.code, input, limits)
            }
            None => running.machine.run(&checked.code, limits),
        }
        .map_err(|error| refusal(&error))?;
        running.source = checked.source.clone();
        running.code = checked.code.clone();
        Ok(running.pump(host, outcome))
    }
}

// Short names track Context, Host, streams and Work. Each test keeps
// one complete Work protocol scenario and its assertions together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(all(test, feature = "native-io"))]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    fn done(progress: Progress) -> Value {
        match progress {
            Progress::Done(Ok(value)) => value,
            _ => panic!("value"),
        }
    }
    fn fault(progress: Progress, message: &str) -> Fault {
        let Progress::Done(Err(fault)) = progress else {
            panic!("fault")
        };
        assert_eq!(fault.reason, fipe::value::Reason::Host(message.into()));
        fault
    }
    fn started() -> (Context, Host, UnixStream, Value) {
        let mut c = Context::default();
        let mut h = Host::default();
        let (stream, peer) = UnixStream::pair().unwrap();
        h.register_stream("a", stream).unwrap();
        h.grant_start("a", true).unwrap();
        h.grant_observe(true);
        let checked = c
            .prepare("work.start_stream_read (work.stream \"a\")")
            .unwrap();
        let w = done(c.execute(&mut h, &checked, None).unwrap().1);
        (c, h, peer, w)
    }
    #[test]
    fn all_checked_counter_overflows_preserve_state_and_followup_owed_call_terminates(
    ) {
        use std::io::Write;
        let (mut c, mut h, mut peer, w) = started();
        let old = c.source().to_string();
        c.serial = u64::MAX;
        assert_eq!(c.prepare("7").err(), Some(Refusal::Exhausted));
        assert_eq!(c.source(), old);
        assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
        assert_eq!(h.physical(), 1);
        c.serial = 1;
        h.state.borrow_mut().generation = u64::MAX;
        assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
        assert_eq!(h.physical(), 1);
        h.state.borrow_mut().generation = 1;
        h.state.borrow_mut().operations.next = u64::MAX;
        let p = c.prepare("work.start_stream_read").unwrap();
        let acquire = c.prepare("work.stream \"a\"").unwrap();
        let alias = done(c.execute(&mut h, &acquire, None).unwrap().1);
        // Busy precedes identity capacity for this already active endpoint.
        fault(
            c.execute(&mut h, &p, Some(alias.clone())).unwrap().1,
            "Busy",
        );
        peer.write_all(b"abc").unwrap();
        h.drive();
        fault(c.execute(&mut h, &p, Some(alias)).unwrap().1, "Exhausted");
        assert_eq!(h.physical(), 0);
        let checked = c.prepare("{ w => (work.wait w, work.wait w) }").unwrap();
        let (mut e, progress) =
            c.execute(&mut h, &checked, Some(w.clone())).unwrap();
        // This all-inline program is terminal and has performed two cached waits.
        done(progress);
        // Run and request identity is Core's CallId now; a rerun's calls are
        // fresh and owe nothing afterwards.
        let before = h.status(&w).unwrap();
        done(e.run(&c, &mut h, &checked, Some(w.clone())).unwrap());
        assert!(e.0.borrow().pending.is_none());
        assert_eq!(h.status(&w).unwrap().deliveries, before.deliveries + 2);
        let simple = c.prepare("7").unwrap();
        assert_eq!(
            done(e.run(&c, &mut h, &simple, None).unwrap()),
            Value::Int(7)
        );
    }
    #[test]
    fn pending_witness_comes_through_the_invocation() {
        let (mut c, mut h, _peer, work) = started();
        let checked = c.prepare("work.stream \"a\"").unwrap();
        // Dispatch alone: the entry reads the owed type from its Invocation.
        let limits = RunLimits::default();
        let mut machine = Machine::new(c.profile.clone(), Some(100_000));
        assert!(matches!(
            machine.run(&checked.code, limits).unwrap(),
            Outcome::Request(_)
        ));
        let (_, call) = machine.dispatch(&mut (), limits).unwrap().into_parts();
        assert_eq!(call.op, interface::Op::Work(interface::WorkOp::Stream));
        let witness = call.witness.expect("an owed resource");
        // The routed run issues the endpoint with that same witness.
        let Value::Resource(alias) =
            done(c.execute(&mut h, &checked, None).unwrap().1)
        else {
            panic!("issued endpoint")
        };
        assert_eq!(alias.resource_type(), &witness);
        // A call whose result is no resource sees no witness.
        let wait = c.prepare("work.wait").unwrap();
        let mut machine = Machine::new(c.profile.clone(), Some(100_000));
        assert!(matches!(
            machine.run_with_input(&wait.code, work, limits).unwrap(),
            Outcome::Request(_)
        ));
        let (_, call) = machine.dispatch(&mut (), limits).unwrap().into_parts();
        assert!(call.witness.is_none());
    }
    #[test]
    fn malformed_identity_precedes_grants_and_leaves_native_effect_unchanged() {
        let (mut c, mut h, _peer, w) = started();
        let checked = c.prepare("work.wait").unwrap();
        h.grant_observe(false);
        let Value::Resource(reference) = &w else {
            unreachable!()
        };
        let ty = reference.resource_type().clone();
        let cases = [
            (
                ResourceDomain::new().issue(&ty, Rc::from(reference.key())),
                "Issuer",
            ),
            (reference.domain().issue(&ty, Rc::from(&b"bad"[..])), "Key"),
            (h.state.borrow().key(&ty, 99), "Key"),
        ];
        let before = h.status(&w).unwrap();
        for (alias, error) in cases {
            fault(c.execute(&mut h, &checked, Some(alias)).unwrap().1, error);
        }
        let endpoint = c.prepare("work.stream \"a\"").unwrap();
        let alias = done(c.execute(&mut h, &endpoint, None).unwrap().1);
        let Value::Resource(endpoint) = alias else {
            unreachable!()
        };
        let wrong_type = endpoint
            .domain()
            .issue(endpoint.resource_type(), Rc::from(reference.key()));
        assert_eq!(
            h.state.borrow().work(&wrong_type).err(),
            Some(Refusal::Type)
        );
        let mut key = 2_u64.to_le_bytes().to_vec();
        key.extend(1_u64.to_le_bytes());
        let stale = reference.domain().issue(&ty, Rc::from(key));
        fault(
            c.execute(&mut h, &checked, Some(stale)).unwrap().1,
            "Session",
        );
        assert_eq!(h.status(&w).unwrap(), before);
        assert_eq!(h.physical(), 1);
    }
    #[test]
    fn fresh_session_nominal_types_refuse_original_work_before_admission() {
        use std::io::Write;
        let (mut c, mut h, mut peer, w) = started();
        peer.write_all(b"abc").unwrap();
        h.drive();
        let p = c.prepare("work.wait").unwrap();
        let before = h.status(&w).unwrap();
        let mut fresh = Context::default();
        let checked = fresh.prepare("work.wait").unwrap();
        let mut machine = Machine::new(fresh.profile.clone(), Some(100_000));
        // The original Work is not the fresh session's nominal Work: the input
        // gate refuses it before any handler runs.
        assert!(matches!(
            machine.run_with_input(
                &checked.code,
                w.clone(),
                RunLimits::default()
            ),
            Err(RunError::InvalidInputReference { .. })
        ));
        assert_eq!(h.status(&w).unwrap(), before);
        assert_eq!(
            done(c.execute(&mut h, &p, Some(w)).unwrap().1),
            Value::text("abc")
        );
    }
    #[test]
    fn original_nonprelude_err_schema_and_scope_counter_overflow_refuse() {
        let mut context = Context::default();
        let Outcome::Done(report) =
            context.session.line("type Pretend { Err(e: String) }")
        else {
            panic!("type definition")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let checked = context.prepare("Err \"fake\"").unwrap();
        let mut host = Host::with_limits(Limits::default()).unwrap();
        let mut scope = host.scope(Limits::default()).unwrap();
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::None,
            )
            .unwrap();
        let mut completed = false;
        for _ in 0..100 {
            if let ScopedProgress::Done(report) =
                scope.observe(&mut host, &task).unwrap()
            {
                assert!(matches!(
                    report.end,
                    TaskEnd::Computed {
                        value: Value::Record(_),
                        ..
                    }
                ));
                completed = true;
                break;
            }
        }
        assert!(completed);
        assert_eq!(
            scope.report_err(&mut host, &task).err(),
            Some(Refusal::Type)
        );
        assert!(scope.status().failures.is_empty());
        assert!(!scope.status().closed);
        let before = host.accounting().unwrap();
        host.state.borrow_mut().next_scope = u64::MAX;
        assert_eq!(
            host.scope(Limits::default()).err(),
            Some(Refusal::Exhausted)
        );
        assert_eq!(host.accounting().unwrap(), before);
    }

    #[cfg(feature = "data")]
    #[test]
    fn data_epoch_reset_refusal_preserves_live_work_observer_machine_and_context(
    ) {
        use std::io::Write;
        let (mut c, mut h, mut peer, w) = started();
        let checked = c.prepare("work.wait").unwrap();
        let (mut execution, progress) =
            c.execute(&mut h, &checked, Some(w.clone())).unwrap();
        let Progress::Pending(observer) = progress else {
            panic!("pending original observer")
        };
        let status = h.status(&w).unwrap();
        let source = c.source().to_owned();
        let serial = c.serial;
        let generation = h.state.borrow().generation;
        h.state
            .borrow()
            .data
            .registry
            .borrow_mut()
            .exhaust_generation_for_test();
        assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
        assert_eq!(h.status(&w).unwrap(), status);
        assert_eq!(c.source(), source);
        assert_eq!(c.serial, serial);
        assert_eq!(h.state.borrow().generation, generation);
        assert!(execution.0.borrow().valid);
        assert!(execution.0.borrow().pending.is_some());
        peer.write_all(b"abc").unwrap();
        h.drive();
        assert_eq!(
            done(execution.observe(&mut h, &observer).unwrap()),
            Value::text("abc")
        );
    }
}

// Short names track record, Context, Host, execution and request. Each
// test keeps one complete metadata protocol scenario together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(all(test, feature = "data"))]
mod metadata_protocol_tests {
    use super::*;
    use crate::data::{DataGrants, DataLimits, MetadataError, SharedRecord};
    fn setup() -> (SharedRecord, Context, Host, Execution, MetadataTicket) {
        let r = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
        let mut h = Host::default();
        h.register_data(
            "r",
            r.attach(DataGrants {
                schema: true,
                read: true,
                write: true,
                atomic: true,
            })
            .unwrap()
            .0,
        )
        .unwrap();
        let mut c = Context::default();
        let p = c
            .prepare("data.request_schema (data.record \"r\")")
            .unwrap();
        let (e, p) = c.execute(&mut h, &p, None).unwrap();
        let Progress::Metadata(t) = p else {
            panic!("metadata")
        };
        (r, c, h, e, t)
    }
    fn active(h: &Host) -> usize {
        h.state
            .borrow()
            .data
            .metadata
            .iter()
            .filter(|c| c.borrow().active)
            .count()
    }
    #[test]
    fn failed_reset_preserves_prepared_cell_and_rerun_metadata_waits_again() {
        let (r, mut c, mut h, mut e, t) = setup();
        let before = r.status().unwrap();
        c.serial = u64::MAX;
        assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
        assert_eq!(active(&h), 1);
        assert_eq!(r.status().unwrap(), before);
        let reply = e.take_metadata_reply(&h, &t).unwrap();
        assert!(matches!(
            e.publish_metadata(&mut h, reply),
            Ok(Progress::Done(Ok(_)))
        ));
        assert_eq!(active(&h), 0);
        c.serial = 0;
        let checked = c
            .prepare("data.request_schema (data.record \"r\")")
            .unwrap();
        let p = e.run(&c, &mut h, &checked, None).unwrap();
        assert!(matches!(p, Progress::Metadata(_)));
        assert_eq!(active(&h), 1);
    }
    #[test]
    fn cancellation_before_take_and_wrong_host_leave_exact_cells() {
        let (r, _c, mut h, mut e, t) = setup();
        let mut other = Host::default();
        let before = r.status().unwrap();
        assert_eq!(
            e.take_metadata_reply(&other, &t).err(),
            Some(MetadataError::Association)
        );
        assert_eq!(
            e.cancel_metadata(&mut other, &t).err().unwrap(),
            MetadataError::Association
        );
        assert_eq!(active(&h), 1);
        assert_eq!(r.status().unwrap(), before);
        assert!(matches!(
            e.cancel_metadata(&mut h, &t),
            Ok(Progress::Done(Err(_)))
        ));
        assert_eq!(active(&h), 0);
        assert_eq!(
            r.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
        assert_eq!(
            e.cancel_metadata(&mut h, &t).err().unwrap(),
            MetadataError::Association
        );
    }
    #[test]
    fn schema_reservation_replacement_preflight_and_tombstone_are_observable() {
        let (r, mut c, mut h, mut e, t) = setup();
        let reply = e.take_metadata_reply(&h, &t).unwrap();
        let bad = SharedRecord::new(
            [91, 17],
            DataLimits::default().bindings(0).unwrap(),
        )
        .unwrap();
        assert_eq!(
            h.replace_data(
                "r",
                bad.attach(DataGrants {
                    schema: true,
                    ..DataGrants::default()
                })
                .unwrap()
                .0
            ),
            Err(crate::data::DataError::Profile)
        );
        assert_eq!(active(&h), 1);
        let p = c.prepare("data.schema (data.record \"r\")").unwrap();
        for _ in 0..3 {
            assert!(matches!(
                c.execute(&mut h, &p, None).unwrap().1,
                Progress::Done(Ok(_))
            ));
        }
        assert!(matches!(
            c.execute(&mut h, &p, None).unwrap().1,
            Progress::Done(Err(_))
        ));
        let replacement =
            SharedRecord::new([91, 17], DataLimits::default()).unwrap();
        h.replace_data(
            "r",
            replacement
                .attach(DataGrants {
                    schema: true,
                    ..DataGrants::default()
                })
                .unwrap()
                .0,
        )
        .unwrap();
        assert_eq!(active(&h), 1);
        for _ in 0..4 {
            assert!(matches!(
                c.execute(&mut h, &p, None).unwrap().1,
                Progress::Done(Ok(_))
            ));
        }
        assert!(
            matches!(e.publish_metadata(&mut h,reply),Ok(Progress::Done(Err(f))) if f.reason==fipe::value::Reason::Host("Stale".into()))
        );
        assert_eq!(active(&h), 0);
        assert_eq!(r.status().unwrap().successful_reads(), 0);
        assert_eq!(replacement.status().unwrap().successful_reads(), 0);
    }
}

#[cfg(test)]
mod common_tests {
    use super::*;

    #[test]
    fn scoped_input_refuses_ordinary_graphs_before_charging_tasks() {
        let mut context = Context::default();
        let checked = context.prepare("{ x => x }").unwrap();
        let mut host = Host::with_limits(Limits::default()).unwrap();
        let mut scope = host.scope(Limits::default()).unwrap();
        for input in [
            Value::Int(7),
            Value::Unit,
            Value::seq(vec![Value::Int(1)]),
            Value::Tuple(Rc::new(vec![])),
            Value::Tuple(Rc::new(vec![Value::Int(1)])),
            Value::Tuple(Rc::new(vec![Value::Int(1), Value::Int(2)])),
            Value::Tuple(Rc::new(vec![
                Value::Tuple(Rc::new(vec![])),
                Value::Unit,
            ])),
        ] {
            assert_eq!(
                scope
                    .execute(
                        &mut context,
                        &mut host,
                        &checked,
                        Some(input),
                        OperationOptions::None,
                    )
                    .err(),
                Some(Refusal::Input),
            );
        }
        assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
        assert_eq!(scope.status().tasks, 0);
    }

    #[test]
    fn scoped_input_preserves_resource_identity_refusals() {
        let mut declarations = fipe::decl::Declarations::new();
        declarations
            .module("test", "pub type resource Token\npub token: () -> Token")
            .unwrap();
        let mut session = fipe::session::Session::new(declarations);
        let Outcome::Done(report) = session.line("test.token ()") else {
            panic!("checked resource witness")
        };
        let witness = fipe::value::resource::ResourceType::registered(
            &report.unit.unwrap().tables(),
            "test",
            "Token",
        )
        .unwrap();
        let mut context = Context::default();
        let checked = context.prepare("{ x => x }").unwrap();
        let mut host = Host::with_limits(Limits::default()).unwrap();
        let mut scope = host.scope(Limits::default()).unwrap();
        let state = host.state.borrow();
        let key =
            [state.generation.to_le_bytes(), 0_u64.to_le_bytes()].concat();
        let previous_key = [0_u64.to_le_bytes(), 0_u64.to_le_bytes()].concat();
        let foreign =
            ResourceDomain::new().issue(&witness, Rc::from(key.clone()));
        let unregistered = state.domain.issue(&witness, Rc::from(key));
        let cases = [
            (foreign.clone(), Refusal::Issuer),
            (
                ResourceDomain::new().issue(&witness, Rc::from(&b"bad"[..])),
                Refusal::Issuer,
            ),
            (
                state.domain.issue(&witness, Rc::from(&b"bad"[..])),
                Refusal::Key,
            ),
            (
                state.domain.issue(&witness, Rc::from(previous_key)),
                Refusal::Session,
            ),
            (unregistered.clone(), Refusal::Type),
            (
                Value::Tuple(Rc::new(vec![unregistered, foreign.clone()])),
                Refusal::Type,
            ),
            (
                Value::Tuple(Rc::new(vec![foreign.clone(), foreign.clone()])),
                Refusal::Issuer,
            ),
            (
                Value::Tuple(Rc::new(vec![foreign.clone(), Value::Unit])),
                Refusal::Input,
            ),
            (Value::Tuple(Rc::new(vec![foreign; 3])), Refusal::Input),
        ];
        drop(state);
        for (input, expected) in cases {
            assert_eq!(
                scope
                    .execute(
                        &mut context,
                        &mut host,
                        &checked,
                        Some(input),
                        OperationOptions::None,
                    )
                    .err(),
                Some(expected),
            );
        }
        assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
        assert_eq!(scope.status().tasks, 0);
    }

    #[cfg(feature = "data")]
    #[test]
    fn scoped_input_refuses_data_resources_with_the_original_issuer_error() {
        use crate::data::{DataGrants, DataLimits, SharedRecord};
        let record = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
        let mut host = Host::with_limits(Limits::default()).unwrap();
        host.register_data(
            "r",
            record
                .attach(DataGrants {
                    schema: true,
                    read: true,
                    write: true,
                    atomic: true,
                })
                .unwrap()
                .0,
        )
        .unwrap();
        let mut context = Context::default();
        let checked = context.prepare("{ x => x }").unwrap();
        let mut scope = host.scope(Limits::default()).unwrap();
        for source in [
            "data.record \"r\"",
            "data.field (data.record \"r\") \"counter\"",
        ] {
            let resource = context.prepare(source).unwrap();
            let (_, Progress::Done(Ok(input))) =
                context.execute(&mut host, &resource, None).unwrap()
            else {
                panic!("data resource")
            };
            assert_eq!(
                scope
                    .execute(
                        &mut context,
                        &mut host,
                        &checked,
                        Some(input),
                        OperationOptions::None,
                    )
                    .err(),
                Some(Refusal::Issuer),
            );
        }
        assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
        assert_eq!(scope.status().tasks, 0);
    }

    #[test]
    fn pure_scoped_execution_releases_accounting_without_native_work() {
        let mut context = Context::default();
        let checked = context.prepare("40 + 2").unwrap();
        let mut host = Host::with_limits(Limits::default()).unwrap();
        let retirement = host.retirement();
        let mut scope = host.scope(Limits::default()).unwrap();
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::None,
            )
            .unwrap();
        let mut completed = false;
        for _ in 0..100 {
            if let ScopedProgress::Done(report) =
                scope.observe(&mut host, &task).unwrap()
            {
                assert!(matches!(
                    report.end,
                    TaskEnd::Computed {
                        value: Value::Int(42),
                        ..
                    }
                ));
                assert_eq!(report.publications, 1);
                completed = true;
                break;
            }
        }
        assert!(completed);
        assert!(matches!(scope.join(&mut host).unwrap(), Join::Done(_)));
        assert_eq!(retirement.physical(), 0);
        assert_eq!(retirement.drive().pending, 0);
        assert_eq!(scope.accounting().live(Dimension::Tasks), 1);
        drop(scope);
        assert_eq!(host.accounting().unwrap().live(Dimension::Tasks), 0);
        assert!(context.reset(&mut host).unwrap().is_empty());
        drop(host);
        assert_eq!(retirement.accounting().unwrap().live(Dimension::Tasks), 0);
    }

    #[test]
    fn scope_cancellation_and_deadlines_need_no_io_facet() {
        let mut context = Context::default();
        let checked = context.prepare("42").unwrap();
        let mut host = Host::with_limits(Limits::default()).unwrap();
        host.grant_cancel(true);
        for timed_out in [false, true] {
            let mut scope = host.scope(Limits::default()).unwrap();
            let options = if timed_out {
                OperationOptions::After(Duration::ZERO)
            } else {
                OperationOptions::None
            };
            let (task, _) = scope
                .execute(&mut context, &mut host, &checked, None, options)
                .unwrap();
            if !timed_out {
                scope.cancel(&mut host).unwrap();
            }
            let ScopedProgress::Done(report) =
                scope.observe(&mut host, &task).unwrap()
            else {
                panic!("stopped task")
            };
            assert!(matches!(
                (timed_out, report.end),
                (true, TaskEnd::TimedOut { .. })
                    | (false, TaskEnd::Cancelled { .. })
            ));
            assert_eq!(report.publications, 1);
            assert_eq!(scope.status().physical, 0);
            assert!(matches!(scope.join(&mut host).unwrap(), Join::Done(_)));
        }
    }
}
