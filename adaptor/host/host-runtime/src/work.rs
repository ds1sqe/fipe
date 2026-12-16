//! Bounded optional std producer. Checked identities are not grants or admission certificates.
pub use crate::buffer::{Accounting, Dimension, Limits, Snapshot};
use crate::buffer::{Book, Charge, Ledger};
use crate::io::{Budget, Caller, Kind};
use fipe_io::AccountingError;
use fipe_value::value;
#[cfg(feature = "native-io")]
mod native_io;
#[cfg(feature = "native-io")]
pub use native_io::*;
#[cfg(feature = "data")]
mod data;
use crate::time::{ClockSource, Due, Error as ClockError, Reading, WallSource};
#[cfg(feature = "runner")]
mod time;
mod timer;
#[cfg(feature = "data")]
pub use data::*;
use std::time::Duration;
pub use timer::Sleep;
#[cfg(feature = "runner")]
mod context;
#[cfg(feature = "runner")]
mod interface;
#[cfg(feature = "runner")]
mod routing;
#[cfg(feature = "runner")]
mod scope;
use crate::time::ClockDomain;
pub use crate::time::TimeGroups;
#[cfg(feature = "runner")]
pub use context::{Checked, Context, Execution};
use fipe_base::token::Span;
use fipe_embed::embed::run::Fault;
use fipe_value::value::{
    resource::{ResourceDomain, ResourceType},
    Value,
};
#[cfg(feature = "runner")]
pub use interface::{IoGroups, Selection, Withheld};
#[cfg(all(feature = "data", feature = "runner"))]
pub use routing::data::{MetadataPublishError, MetadataTicket};
#[cfg(feature = "runner")]
pub use routing::{Observer, Progress};
#[cfg(feature = "runner")]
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
    /// The run can reach a declaration the host does not offer.
    Member,
    Range,
    Stale,
    Clock,
    Budget(Dimension),
}

#[cfg(feature = "runner")]
#[deny(clippy::wildcard_enum_match_arm)]
impl Refusal {
    fn label(self) -> String {
        match self {
            Self::Source => "Source",
            Self::Profile => "Profile",
            Self::Selection(text) => {
                let mut label = String::from("Selection(\"");
                // Quote each character, including combining marks, but keep
                // apostrophes plain inside the double quotes.
                for ch in text.chars() {
                    if ch == '\'' {
                        label.push(ch);
                    } else {
                        label.extend(ch.escape_debug());
                    }
                }
                label.push_str("\")");
                return label;
            }
            Self::Context => "Context",
            Self::Busy => "Busy",
            Self::Exhausted => "Exhausted",
            Self::Limit => "Limit",
            Self::Name => "Name",
            Self::Type => "Type",
            Self::Issuer => "Issuer",
            Self::Key => "Key",
            Self::Session => "Session",
            Self::Grant => "Grant",
            Self::Closed => "Closed",
            Self::Setup => "Setup",
            Self::Association => "Association",
            Self::Input => "Input",
            Self::Member => "Member",
            Self::Range => "Range",
            Self::Stale => "Stale",
            Self::Clock => "Clock",
            Self::Budget(dimension) => {
                return AccountingError::Budget(dimension).label()
            }
        }
        .into()
    }
}

#[deny(clippy::wildcard_enum_match_arm)]
impl From<AccountingError> for Refusal {
    fn from(error: AccountingError) -> Self {
        match error {
            AccountingError::Exhausted => Self::Exhausted,
            AccountingError::Budget(dimension) => Self::Budget(dimension),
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
#[deny(clippy::wildcard_enum_match_arm)]
impl Site {
    fn clock_fault(&self, error: ClockError) -> Fault {
        Fault {
            span: self.span,
            namespace: self.namespace,
            reason: value::Reason::Host(error.label().into()),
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
    /// Acquire the standalone caller's io budget. With the `runner` feature,
    /// scopes use `Scope::budget`.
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
    /// Signal a clock failure, preserving the first failure recorded.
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(feature = "data", feature = "runner")), expect(dead_code))]
pub(crate) enum DataOp {
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Record,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Field,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Read,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Write,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Schema,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    RequestSchema,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    RequestField,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    ReadSchema,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Get,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Set,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Load,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    Store,
    #[cfg_attr(
        all(feature = "data", not(feature = "runner")),
        expect(dead_code)
    )]
    FetchAdd,
}

impl Host {
    /// Set time grants independently of the offers selected for this context.
    /// Grants default to false and survive reset; changing them never samples a clock.
    pub fn grant_time(&mut self, groups: TimeGroups) {
        self.state.borrow_mut().time_grants = groups;
    }
    /// Replace the wall source without changing the monotonic binding or deadlines.
    pub fn set_wall_source(&mut self, source: WallSource) {
        self.state.borrow_mut().wall = source;
    }
    /// Wall service availability is independent of monotonic service availability.
    pub fn set_wall_available(&self, available: bool) {
        self.state.borrow_mut().wall_available = available;
    }
    /// A fresh binding of this Host's live clock for a driver that owns
    /// its own `Instant` witness: a new issuer, so Instants of another
    /// binding are `Domain`, over the same source and supplier state as
    /// this Host's deadlines and timers (D28). `None` gives a
    /// deadline-only domain.
    #[must_use]
    pub fn clock_domain(&self, witness: Option<ResourceType>) -> ClockDomain {
        ClockDomain::bind(self.state.borrow().clock.bind(), witness)
    }
}

mod operations;
use operations::Control;
mod state;
use state::State;

#[cfg(all(test, feature = "native-io", feature = "runner"))]
mod tests;

#[cfg(all(test, feature = "data", feature = "runner"))]
mod metadata_protocol_tests;

#[cfg(test)]
#[cfg(feature = "runner")]
mod common_tests;
