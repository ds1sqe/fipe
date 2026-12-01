//! Bounded optional std producer. Checked identities are not grants or admission certificates.
pub use crate::buffer::{Accounting, Dimension, Limits, Snapshot};
use crate::buffer::{Book, Charge, Ledger};
use crate::io::{Budget, Caller, Kind};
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
    io,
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
    Error(io::ErrorKind),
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
mod tests;

// Short names track record, Context, Host, execution and request. Each
// test keeps one complete metadata protocol scenario together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(all(test, feature = "data"))]
mod metadata_protocol_tests;

#[cfg(test)]
mod common_tests;
