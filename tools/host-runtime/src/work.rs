//! Bounded optional std producer. Checked identities are not grants or admission certificates.
pub use crate::buffer::{Accounting, Buffer, Dimension, Limits, Snapshot};
use crate::buffer::{Book, Charge, Ledger, View};
use crate::data::{
    FieldId, FieldSchema, MetadataError, MetadataKind, MetadataLimits,
    MetadataSubject, SchemaObservation,
};
use crate::{Owner, Ownership, ReadJob};
use std::time::{Duration, Instant};
mod scope;
use fipe::{
    admission::{
        CallId, CheckedMachine, CheckedSession, Entry as Handler, Executable,
        Interface, Limits as InterfaceLimits, ProducerLimits, Profile,
        ProfileLimits, RunError, RunLimits, Transport,
    },
    ast::{Entry, ExprKind},
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    token::Span,
    value::{
        resource::{ResourceDomain, ResourceType},
        Value,
    },
    vm::Fault,
};
pub use scope::*;
use std::{
    cell::RefCell,
    io::{self, Read},
    os::unix::net::UnixStream,
    path::PathBuf,
    rc::{Rc, Weak},
};

const API: &str = "pub type resource File\npub type resource Stream\npub type resource Work\npub type resource View\npub file: String -> File\npub stream: String -> Stream\npub start_read: File -> Work\npub start_stream_read: Stream -> Work\npub wait: Work -> String\npub view: String -> View\npub start_read_into: File -> View -> Work";
const LIMIT: usize = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    Source,
    Profile,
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
pub enum Terminal {
    Text(Rc<str>),
    Error(io::ErrorKind),
    Abandoned,
    Cancelled,
    TimedOut,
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
    pub old: Vec<Retired>,
}
#[derive(Clone)]
pub struct Retired {
    pub status: Status,
    pub result: Result<Vec<u8>, io::ErrorKind>,
    pub native: crate::Retirement,
}
/// Semantic UTF-8 text, retaining its controlled copy occupancy across report clones.
#[derive(Clone)]
pub struct Text {
    value: Rc<str>,
    charge: Option<Rc<Charge>>,
}
impl Text {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.value
    }
}
impl From<&str> for Text {
    fn from(value: &str) -> Self {
        Self {
            value: Rc::from(value),
            charge: None,
        }
    }
}
impl std::fmt::Debug for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.value.fmt(f)
    }
}
impl PartialEq for Text {
    fn eq(&self, other: &Self) -> bool {
        self.value == other.value
    }
}
impl Eq for Text {}
/// The first logical publication is immutable, even when native retirement is later.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    Text(Text),
    NativeError(io::ErrorKind),
    InvalidUtf8,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkOutcome {
    Read(ReadOutcome),
    Cancelled,
    TimedOut,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeRead {
    Bytes(Snapshot),
    Error(io::ErrorKind),
}
struct PhysicalRead {
    read: NativeRead,
}
#[derive(Clone)]
pub struct WorkReport {
    pub status: Status,
    pub native: Option<crate::Retirement>,
    pub outcome: Option<WorkOutcome>,
    pub timing: Timing,
    physical: Option<Rc<PhysicalRead>>,
}
impl WorkReport {
    #[must_use]
    pub fn physical_read(&self) -> Option<&NativeRead> {
        self.physical.as_ref().map(|p| &p.read)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Requested,
    SiblingFailed,
    ScopeExit,
    Deadline,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CancelStatus {
    pub requested: Option<Cause>,
    pub acknowledged: bool,
    pub physical: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    pub admitted: Instant,
    pub deadline: Option<Instant>,
    pub checkpoint: Option<Instant>,
}
fn reached(now: Instant, at: Instant) -> bool {
    now >= at
}
struct Control {
    status: CancelStatus,
    timing: Timing,
    outcome: Option<WorkOutcome>,
    physical: Option<Rc<PhysicalRead>>,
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
    pub fn request(&self) -> Result<CancelRequest, Refusal> {
        let state = self.state.borrow();
        if !state.cancel_granted {
            return Err(Refusal::Grant);
        }
        let mut c = self.control.borrow_mut();
        if c.outcome.is_none() && c.status.requested.is_none() {
            c.status.requested = Some(Cause::Requested);
        }
        Ok(CancelRequest {
            control: self.control.clone(),
        })
    }
    #[must_use]
    pub fn status(&self) -> CancelStatus {
        self.control.borrow().status.clone()
    }
    // Drives retirement through the shared state; the status is optional.
    #[allow(clippy::must_use_candidate)]
    pub fn retire(&self) -> CancelStatus {
        self.state.borrow_mut().drive();
        self.status()
    }
}
/// Absolute deadlines belong to one immutable Host clock domain.
#[derive(Clone)]
pub struct Deadline {
    domain: ResourceDomain,
    at: Instant,
}
#[derive(Clone, Default)]
pub enum OperationOptions {
    #[default]
    None,
    After(Duration),
    At(Deadline),
}
struct ViewEntry {
    name: String,
    view: View,
    witness: Option<ResourceType>,
    granted: bool,
}
enum Provider {
    File { owner: Box<Owner>, path: PathBuf },
    Stream(Option<UnixStream>),
}
struct Endpoint {
    name: String,
    provider: Provider,
    witness: Option<ResourceType>,
    start_granted: bool,
    closed: bool,
    busy: bool,
}
enum Job {
    File(ReadJob),
    Stream { stream: UnixStream, bytes: [u8; 3] },
}
struct Work {
    status: Status,
    witness: ResourceType,
    endpoint: usize,
    job: Option<Job>,
    control: Rc<RefCell<Control>>,
    scope: Option<u64>,
    charge: Option<Charge>,
    attempt_quantum: usize,
}
struct Debt {
    status: Status,
    job: ReadJob,
    retirement: crate::Retirement,
    control: Rc<RefCell<Control>>,
    charge: Option<Charge>,
    scope: Option<u64>,
}
// Independent grant and availability flags, not a state machine.
#[allow(clippy::struct_excessive_bools)]
struct State {
    metadata: Vec<Rc<RefCell<MetadataCell>>>,
    metadata_limits: MetadataLimits,
    metadata_available: bool,
    data: Rc<RefCell<crate::data::Registry>>,
    domain: ResourceDomain,
    context: Option<ResourceDomain>,
    generation: u64,
    next: u64,
    endpoints: Vec<Endpoint>,
    works: Vec<Work>,
    debt: Vec<Debt>,
    observers: Vec<Weak<()>>,
    observe_granted: bool,
    alive: bool,
    fail_setup: bool,
    budget: Option<Book>,
    views: Vec<ViewEntry>,
    cancel_granted: bool,
    next_scope: u64,
    active_scope: Option<(u64, Book, Option<Instant>)>,
    clock: ResourceDomain,
    cursor: usize,
    pass_attempts: Option<usize>,
    pass_started: [bool; LIMIT],
}
impl State {
    fn physical(&self) -> usize {
        self.debt.len() + self.works.iter().filter(|w| w.job.is_some()).count()
    }
    fn invalidate(&mut self) -> Vec<Status> {
        for cell in self.metadata.drain(..) {
            cell.borrow_mut().release();
        }
        self.observers.clear();
        for i in 0..self.works.len() {
            if self.works[i].scope.is_some() {
                self.request_stop(i, Cause::ScopeExit);
                self.checkpoint(i);
            }
        }
        let mut abandoned = Vec::new();
        for mut work in self.works.drain(..) {
            if work.status.terminal.is_none() {
                work.status.terminal = Some(Terminal::Abandoned);
            }
            if let Some(Job::File(job)) = work.job.take() {
                let Provider::File { owner, .. } =
                    &self.endpoints[work.endpoint].provider
                else {
                    unreachable!()
                };
                self.debt.push(Debt {
                    status: work.status.clone(),
                    job,
                    retirement: owner.retirement(),
                    control: work.control.clone(),
                    charge: work.charge.take(),
                    scope: work.scope,
                });
            }
            work.status.physical = matches!(
                self.endpoints[work.endpoint].provider,
                Provider::File { .. }
            ) && work.status.physical;
            work.control.borrow_mut().status.physical = work.status.physical;
            abandoned.push(work.status);
        }
        // Returned WouldBlock holds no kernel access. Dropping its job stops future attempts.
        self.endpoints.clear();
        self.views.clear();
        self.context = None;
        self.observe_granted = false;
        abandoned
    }
    // One retirement pass over every Work; the steps share its quantum.
    #[allow(clippy::too_many_lines)]
    fn drive(&mut self) -> Drive {
        let mut report = Drive::default();
        let quantum = self
            .budget
            .as_ref()
            .map_or(LIMIT, |b| Ledger::limits(b).attempts.min(LIMIT));
        let count = self.works.len();
        let mut attempts = 0;
        let mut scope_attempts: Vec<(Option<u64>, usize)> = vec![];
        for offset in 0..count {
            let i = (self.cursor + offset) % count;
            self.checkpoint(i);
            if matches!(self.works[i].job, Some(Job::Stream { .. })) {
                if self.pass_attempts.is_some() && self.pass_started[i] {
                    continue;
                }
                let scope = self.works[i].scope;
                let used = scope_attempts
                    .iter()
                    .find(|s| s.0 == scope)
                    .map_or(0, |s| s.1);
                if used >= self.works[i].attempt_quantum {
                    continue;
                }
                if attempts >= quantum || self.pass_attempts == Some(0) {
                    continue;
                }
                attempts += 1;
                match scope_attempts.iter_mut().find(|s| s.0 == scope) {
                    Some(s) => s.1 += 1,
                    None => scope_attempts.push((scope, 1)),
                }
                if let Some(left) = self.pass_attempts.as_mut() {
                    *left -= 1;
                }
            }
            let Some(job) = self.works[i].job.take() else {
                continue;
            };
            match job {
                Job::File(job) if !job.is_finished() => {
                    self.works[i].job = Some(Job::File(job));
                }
                Job::File(job) => {
                    let result = job.finish().result;
                    self.publish(i, result);
                    report.retired += 1;
                    report.published += usize::from(
                        self.works[i].status.publications == 1
                            && self.works[i]
                                .control
                                .borrow()
                                .status
                                .requested
                                .is_none(),
                    );
                }
                Job::Stream {
                    mut stream,
                    mut bytes,
                } => {
                    self.works[i].status.attempts =
                        self.works[i].status.attempts.saturating_add(1);
                    match stream.read(&mut bytes) {
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock =>
                        {
                            self.works[i].job =
                                Some(Job::Stream { stream, bytes });
                        }
                        result => {
                            let endpoint =
                                &mut self.endpoints[self.works[i].endpoint];
                            if !endpoint.closed {
                                endpoint.provider =
                                    Provider::Stream(Some(stream));
                            }
                            self.publish(
                                i,
                                result
                                    .map(|n| bytes[..n].to_vec())
                                    .map_err(|e| e.kind()),
                            );
                            report.retired += 1;
                            report.published += 1;
                        }
                    }
                }
            }
        }
        if count > 0 {
            self.cursor = (self.cursor + 1) % count;
        }
        let mut i = 0;
        while i < self.debt.len() {
            if self.debt[i].job.is_finished() {
                let mut debt = self.debt.remove(i);
                debt.status.physical = false;
                let result = debt.job.finish().result;
                let returned = if self.budget.is_some() {
                    None
                } else {
                    Some(result.clone())
                };
                Self::physical_result(
                    &debt.control,
                    debt.charge.take(),
                    result,
                    false,
                );
                report.old.push(Retired {
                    status: debt.status,
                    result: returned
                        .unwrap_or(Err(io::ErrorKind::PermissionDenied)),
                    native: debt.retirement,
                });
                report.retired += 1;
            } else {
                i += 1;
            }
        }
        report.pending = self.physical();
        report
    }
    fn request_stop(&self, i: usize, cause: Cause) {
        let mut c = self.works[i].control.borrow_mut();
        if c.outcome.is_none() && c.status.requested.is_none() {
            c.status.requested = Some(cause);
        }
    }
    fn checkpoint(&mut self, i: usize) {
        let due = self.works[i]
            .control
            .borrow()
            .timing
            .deadline
            .is_some_and(|at| reached(Instant::now(), at));
        if due {
            self.request_stop(i, Cause::Deadline);
        }
        let cause = self.works[i].control.borrow().status.requested;
        if let Some(cause) = cause {
            if self.works[i].status.terminal.is_none() {
                let timeout = cause == Cause::Deadline;
                self.works[i].status.terminal = Some(if timeout {
                    Terminal::TimedOut
                } else {
                    Terminal::Cancelled
                });
                self.works[i].status.publications += 1;
                let mut c = self.works[i].control.borrow_mut();
                c.outcome = Some(if timeout {
                    WorkOutcome::TimedOut
                } else {
                    WorkOutcome::Cancelled
                });
                c.status.acknowledged = true;
                c.timing.checkpoint = Some(Instant::now());
                drop(c);
                if matches!(self.works[i].job, Some(Job::Stream { .. })) {
                    if let Some(Job::Stream { stream, .. }) =
                        self.works[i].job.take()
                    {
                        let endpoint =
                            &mut self.endpoints[self.works[i].endpoint];
                        if !endpoint.closed {
                            endpoint.provider = Provider::Stream(Some(stream));
                        }
                    }
                    self.works[i].status.physical = false;
                    self.works[i].control.borrow_mut().status.physical = false;
                    self.works[i].charge.take();
                    self.endpoints[self.works[i].endpoint].busy = false;
                }
            }
        }
    }
    fn physical_result(
        control: &Rc<RefCell<Control>>,
        mut charge: Option<Charge>,
        result: Result<Vec<u8>, io::ErrorKind>,
        text: bool,
    ) -> Option<Charge> {
        let n = result.as_ref().map_or(0, |b| b.len() as u64);
        if let Some(charge) = &mut charge {
            charge
                .retain(Dimension::PhysicalJobs, 0)
                .expect("live dimension");
            charge
                .retain(Dimension::InFlightBytes, 0)
                .expect("live dimension");
            charge
                .retain(Dimension::Backings, 0)
                .expect("live dimension");
            charge
                .retain(Dimension::BackingBytes, 0)
                .expect("live dimension");
            charge.commit(Dimension::InputBytes, n);
            charge.commit(Dimension::OutputBytes, if text { n } else { 0 });
            charge.commit(Dimension::CopiedBytes, n * if text { 2 } else { 1 });
            charge
                .retain(Dimension::CopyBytes, n * if text { 2 } else { 1 })
                .expect("live dimension");
        }
        let text_charge = if text {
            charge.as_mut().map(|c| c.split(Dimension::CopyBytes, n))
        } else {
            None
        };
        let read = match result {
            Ok(bytes) => NativeRead::Bytes(Snapshot::owned(bytes, charge)),
            Err(error) => NativeRead::Error(error),
        };
        let mut c = control.borrow_mut();
        c.status.physical = false;
        c.physical = Some(Rc::new(PhysicalRead { read }));
        text_charge
    }
    fn publish(&mut self, i: usize, result: Result<Vec<u8>, io::ErrorKind>) {
        self.checkpoint(i);
        let work = &mut self.works[i];
        let mut text = false;
        if work.status.terminal.is_none() {
            let read = match &result {
                Ok(bytes) => std::str::from_utf8(bytes).map_or(
                    ReadOutcome::InvalidUtf8,
                    |value| {
                        text = true;
                        ReadOutcome::Text(Text::from(value))
                    },
                ),
                Err(error) => ReadOutcome::NativeError(*error),
            };
            work.status.terminal = Some(match &read {
                ReadOutcome::Text(text) => Terminal::Text(text.value.clone()),
                ReadOutcome::NativeError(e) => Terminal::Error(*e),
                ReadOutcome::InvalidUtf8 => {
                    Terminal::Error(io::ErrorKind::InvalidData)
                }
            });
            let mut control = work.control.borrow_mut();
            control.outcome = Some(WorkOutcome::Read(read));
            control.timing.checkpoint = Some(Instant::now());
            work.status.publications += 1;
        }
        let charge = Self::physical_result(
            &work.control,
            work.charge.take(),
            result,
            text,
        );
        if let Some(WorkOutcome::Read(ReadOutcome::Text(text))) =
            &mut work.control.borrow_mut().outcome
        {
            text.charge = charge.map(Rc::new);
        }
        work.status.physical = false;
        self.endpoints[work.endpoint].busy = false;
    }
    fn deliver(
        &mut self,
        i: usize,
        terminal: Terminal,
    ) -> Result<Value, String> {
        let n = match &terminal {
            Terminal::Text(text) => text.len() as u64,
            _ => 0,
        };
        if let Some(global) = &self.budget {
            let mut charge = Charge::reserve(
                global,
                self.active_scope.as_ref().map(|s| &s.1),
                &[(Dimension::DeliveryBytes, n), (Dimension::CopiedBytes, n)],
            )
            .map_err(|e| format!("{e:?}"))?;
            charge.commit(Dimension::DeliveryBytes, n);
            charge.commit(Dimension::CopiedBytes, n);
        }
        self.works[i].status.deliveries += 1;
        terminal_value(terminal)
    }
    fn key(&self, witness: &ResourceType, slot: u64) -> Value {
        let mut key = self.generation.to_le_bytes().to_vec();
        key.extend(slot.to_le_bytes());
        self.domain.issue(witness, Rc::from(key))
    }
    fn identity(&self, value: &Value) -> Result<(u64, ResourceType), Refusal> {
        let Value::Resource(r) = value else {
            return Err(Refusal::Type);
        };
        if r.domain() != &self.domain {
            return Err(Refusal::Issuer);
        }
        let key: [u8; 16] = r.key().try_into().map_err(|_| Refusal::Key)?;
        if u64::from_le_bytes(key[..8].try_into().unwrap()) != self.generation {
            return Err(Refusal::Session);
        }
        Ok((
            u64::from_le_bytes(key[8..].try_into().unwrap()),
            r.resource_type().clone(),
        ))
    }
    fn work(&self, value: &Value) -> Result<usize, Refusal> {
        let (id, witness) = self.identity(value)?;
        let i = self
            .works
            .iter()
            .position(|w| w.status.id == id)
            .ok_or(Refusal::Key)?;
        if witness != self.works[i].witness {
            return Err(Refusal::Type);
        }
        Ok(i)
    }
    fn scoped_input(&self, value: &Value) -> Result<(), Refusal> {
        let check = |value: &Value| {
            let (id, ty) = self.identity(value)?;
            if self
                .works
                .iter()
                .any(|w| w.status.id == id && w.witness == ty)
            {
                return Ok(());
            }
            let i = usize::try_from(id).map_err(|_| Refusal::Key)?;
            match self.views.get(i) {
                Some(v) if v.witness.as_ref() == Some(&ty) => Ok(()),
                _ => Err(Refusal::Type),
            }
        };
        match value {
            Value::Resource(_) => check(value),
            Value::Tuple(values)
                if values.len() == 2
                    && values
                        .iter()
                        .all(|v| matches!(v, Value::Resource(_))) =>
            {
                check(&values[0])?;
                check(&values[1])
            }
            _ => Err(Refusal::Input),
        }
    }
    fn acquire(
        &mut self,
        name: &str,
        file: bool,
        witness: &ResourceType,
    ) -> Result<Value, Refusal> {
        let i = self
            .endpoints
            .iter()
            .position(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        let endpoint = &mut self.endpoints[i];
        if matches!(endpoint.provider, Provider::File { .. }) != file {
            return Err(Refusal::Type);
        }
        if endpoint.witness.as_ref().is_some_and(|w| w != witness) {
            return Err(Refusal::Type);
        }
        if !endpoint.start_granted {
            return Err(Refusal::Grant);
        }
        if endpoint.closed {
            return Err(Refusal::Closed);
        }
        if let Provider::File { owner, path } = &mut endpoint.provider {
            owner
                .open(path, witness.clone())
                .map_err(|_| Refusal::Setup)?;
        }
        endpoint.witness = Some(witness.clone());
        Ok(self.key(witness, i as u64))
    }
    fn start(
        &mut self,
        value: &Value,
        file: bool,
        witness: &ResourceType,
        site: Site,
    ) -> Result<Value, Refusal> {
        self.start_into(value, file, witness, site, None)
    }
    // One admission sequence: each refusal comes before the first effect.
    #[allow(clippy::too_many_lines)]
    fn start_into(
        &mut self,
        value: &Value,
        file: bool,
        witness: &ResourceType,
        site: Site,
        view: Option<&Value>,
    ) -> Result<Value, Refusal> {
        let (slot, ty) = self.identity(value)?;
        let i = usize::try_from(slot).map_err(|_| Refusal::Key)?;
        let endpoint = self.endpoints.get(i).ok_or(Refusal::Key)?;
        if endpoint.witness.as_ref() != Some(&ty)
            || matches!(endpoint.provider, Provider::File { .. }) != file
        {
            return Err(Refusal::Type);
        }
        let view_index = if let Some(value) = view {
            if self.budget.is_none() {
                return Err(Refusal::Profile);
            }
            let (slot, ty) = self.identity(value)?;
            let index = usize::try_from(slot).map_err(|_| Refusal::Key)?;
            let entry = self.views.get(index).ok_or(Refusal::Key)?;
            if entry.witness.as_ref() != Some(&ty) {
                return Err(Refusal::Type);
            }
            Some(index)
        } else {
            None
        };
        if !endpoint.start_granted
            || view_index.is_some_and(|i| !self.views[i].granted)
        {
            return Err(Refusal::Grant);
        }
        if endpoint.closed {
            return Err(Refusal::Closed);
        }
        if endpoint.busy {
            return Err(Refusal::Busy);
        }
        let id = self.next.checked_add(1).ok_or(Refusal::Exhausted)?;
        if self.works.len() == LIMIT || self.physical() == LIMIT {
            return Err(Refusal::Limit);
        }
        let deadline = self.active_scope.as_ref().and_then(|s| s.2);
        if deadline.is_some_and(|at| Instant::now() >= at) {
            return Err(Refusal::Closed);
        }
        let lease = match view_index {
            Some(i) => Some(self.views[i].view.lease()?),
            None if file && self.budget.is_some() => {
                let buffer = Buffer::new(
                    self.budget.as_ref().unwrap(),
                    self.active_scope.as_ref().map(|s| &s.1),
                    &[0; 3],
                )?;
                Some(
                    buffer
                        .view(
                            self.budget.as_ref().unwrap(),
                            self.active_scope.as_ref().map(|s| &s.1),
                            0,
                            3,
                        )?
                        .lease()?,
                )
            }
            None => None,
        };
        let len = view_index.map_or(3, |i| self.views[i].view.len) as u64;
        let mut charge = self
            .budget
            .as_ref()
            .map(|global| {
                Charge::reserve(
                    global,
                    self.active_scope.as_ref().map(|s| &s.1),
                    &[
                        (Dimension::PhysicalJobs, 1),
                        (Dimension::InFlightBytes, len),
                        (Dimension::Backings, u64::from(!file)),
                        (Dimension::BackingBytes, if file { 0 } else { 3 }),
                        (Dimension::InputBytes, len),
                        (Dimension::OutputBytes, len),
                        (Dimension::HandoffBytes, len),
                        (Dimension::CopyBytes, len * 2),
                        (Dimension::CopiedBytes, len * 2),
                    ],
                )
            })
            .transpose()?;
        let control = Rc::new(RefCell::new(Control {
            status: CancelStatus {
                requested: None,
                acknowledged: false,
                physical: false,
            },
            timing: Timing {
                admitted: Instant::now(),
                deadline,
                checkpoint: None,
            },
            outcome: None,
            physical: None,
        }));
        self.works.push(Work {
            status: Status {
                id,
                generation: self.generation,
                start: site,
                terminal: None,
                attempts: 1,
                publications: 0,
                deliveries: 0,
                physical: false,
            },
            witness: witness.clone(),
            endpoint: i,
            job: None,
            control,
            scope: self.active_scope.as_ref().map(|s| s.0),
            charge: None,
            attempt_quantum: self
                .active_scope
                .as_ref()
                .map_or(LIMIT, |s| Ledger::limits(&s.1).attempts),
        });
        if self.fail_setup {
            self.fail_setup = false;
            self.works.pop();
            return Err(Refusal::Setup);
        }
        let endpoint = &mut self.endpoints[i];
        let job = match &mut endpoint.provider {
            Provider::File { owner, .. } => {
                let alias = owner.alias().unwrap();
                lease
                    .map_or_else(
                        || owner.begin_read(&alias),
                        |lease| owner.begin_read_into(&alias, lease),
                    )
                    .map(Job::File)
            }
            .map_err(|_| Refusal::Setup),
            Provider::Stream(stream) => Ok(Job::Stream {
                stream: stream.take().expect("idle endpoint"),
                bytes: [0; 3],
            }),
        };
        let job = match job {
            Ok(job) => job,
            Err(error) => {
                self.works.pop();
                return Err(error);
            }
        };
        if let Some(charge) = &mut charge {
            charge.commit(Dimension::HandoffBytes, len);
        }
        self.works.last_mut().unwrap().charge = charge;
        self.next = id;
        if let Some(left) = self.pass_attempts.as_mut() {
            *left -= 1;
        }
        endpoint.busy = true;
        let index = self.works.len() - 1;
        if self.pass_attempts.is_some() {
            self.pass_started[index] = true;
        }
        match job {
            Job::Stream {
                mut stream,
                mut bytes,
            } => match stream.read(&mut bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.works[index].job = Some(Job::Stream { stream, bytes });
                }
                result => {
                    endpoint.provider = Provider::Stream(Some(stream));
                    self.publish(
                        index,
                        result
                            .map(|n| bytes[..n].to_vec())
                            .map_err(|e| e.kind()),
                    );
                }
            },
            job @ Job::File(_) => self.works[index].job = Some(job),
        }
        self.works[index].status.physical = self.works[index].job.is_some();
        self.works[index].control.borrow_mut().status.physical =
            self.works[index].job.is_some();
        Ok(self.key(witness, id))
    }
}
/// Session-owned endpoints and bounded work cache. Defaults deny all grants.
pub struct Host {
    state: Rc<RefCell<State>>,
}
impl Default for Host {
    fn default() -> Self {
        Self {
            state: Rc::new(RefCell::new(State {
                metadata: vec![],
                metadata_limits: MetadataLimits::default(),
                metadata_available: true,
                data: Rc::new(RefCell::new(crate::data::Registry::default())),
                domain: ResourceDomain::new(),
                context: None,
                generation: 1,
                next: 0,
                endpoints: vec![],
                works: vec![],
                debt: vec![],
                observers: vec![],
                observe_granted: false,
                alive: true,
                fail_setup: false,
                budget: None,
                views: vec![],
                cancel_granted: false,
                next_scope: 0,
                active_scope: None,
                clock: ResourceDomain::new(),
                cursor: 0,
                pass_attempts: None,
                pass_started: [false; LIMIT],
            })),
        }
    }
}
impl Host {
    pub fn register_data(
        &mut self,
        name: &str,
        attachment: crate::data::Attachment,
    ) -> Result<(), crate::data::DataError> {
        let registry = self.state.borrow().data.clone();
        let result = registry.borrow_mut().register(name, attachment, false);
        result
    }
    pub fn replace_data(
        &mut self,
        name: &str,
        attachment: crate::data::Attachment,
    ) -> Result<(), crate::data::DataError> {
        let registry = self.state.borrow().data.clone();
        let result = registry.borrow_mut().register(name, attachment, true);
        result
    }
    pub fn data_schema(
        &self,
        value: &Value,
    ) -> Result<crate::data::SchemaObservation, crate::data::DataError> {
        let registry = self.state.borrow().data.clone();
        let operation = registry.borrow().observation(value)?;
        operation.observe()
    }
    pub fn data_status(
        &self,
        name: &str,
    ) -> Result<crate::data::DataStatus, crate::data::DataError> {
        let registry = self.state.borrow().data.clone();
        let provider = registry.borrow().status_access(name)?;
        provider.status()
    }
    pub fn with_metadata_limits(
        global: Limits,
        metadata: MetadataLimits,
    ) -> Result<Self, Refusal> {
        let host = Self::with_limits(global)?;
        host.state.borrow_mut().metadata_limits = metadata;
        Ok(host)
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn set_metadata_available(&mut self, available: bool) {
        self.state.borrow_mut().metadata_available = available;
    }
    pub fn with_limits(global: Limits) -> Result<Self, Refusal> {
        if global.stops == 0
            || global.attempts == 0
            || global.deliveries == 0
            || global.observations == 0
        {
            return Err(Refusal::Profile);
        }
        let host = Self::default();
        host.state.borrow_mut().budget = Some(Ledger::new(global));
        Ok(host)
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
        let at = Instant::now().checked_add(duration).ok_or(Refusal::Clock)?;
        Ok(Deadline {
            domain: self.state.borrow().clock.clone(),
            at,
        })
    }
    pub fn buffer(&self, bytes: &[u8]) -> Result<Buffer, Refusal> {
        let state = self.state.borrow();
        Buffer::new(state.budget.as_ref().ok_or(Refusal::Profile)?, None, bytes)
    }
    pub fn register_view(
        &mut self,
        name: &str,
        buffer: &Buffer,
        offset: usize,
        len: usize,
    ) -> Result<(), Refusal> {
        self.register_local_view(name, buffer, offset, len, None)
    }
    fn register_local_view(
        &self,
        name: &str,
        buffer: &Buffer,
        offset: usize,
        len: usize,
        local: Option<&Book>,
    ) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        if state.views.iter().any(|v| v.name == name) {
            return Err(Refusal::Name);
        }
        let view = buffer.view(
            state.budget.as_ref().ok_or(Refusal::Profile)?,
            local,
            offset,
            len,
        )?;
        state.views.push(ViewEntry {
            name: name.into(),
            view,
            witness: None,
            granted: false,
        });
        Ok(())
    }
    pub fn grant_view(
        &mut self,
        name: &str,
        granted: bool,
    ) -> Result<(), Refusal> {
        self.state
            .borrow_mut()
            .views
            .iter_mut()
            .find(|v| v.name == name)
            .ok_or(Refusal::Name)?
            .granted = granted;
        Ok(())
    }
    pub fn grant_cancel(&mut self, granted: bool) {
        self.state.borrow_mut().cancel_granted = granted;
    }
    pub fn cancel_handle(&self, value: &Value) -> Result<Cancel, Refusal> {
        let state = self.state.borrow();
        let i = state.work(value)?;
        if state.budget.is_none() {
            return Err(Refusal::Profile);
        }
        Ok(Cancel {
            state: self.state.clone(),
            control: state.works[i].control.clone(),
        })
    }
    pub fn outcome(&self, value: &Value) -> Result<WorkReport, Refusal> {
        let state = self.state.borrow();
        let work = &state.works[state.work(value)?];
        if !state.observe_granted {
            return Err(Refusal::Grant);
        }
        let control = work.control.borrow();
        Ok(WorkReport {
            status: work.status.clone(),
            native: match &state.endpoints[work.endpoint].provider {
                Provider::File { owner, .. } => Some(owner.retirement()),
                Provider::Stream(_) => None,
            },
            outcome: control.outcome.clone(),
            timing: control.timing.clone(),
            physical: control.physical.clone(),
        })
    }
    pub fn register_file(
        &mut self,
        name: &str,
        path: PathBuf,
    ) -> Result<(), Refusal> {
        self.register(
            name,
            Provider::File {
                owner: Box::new(Owner::new(path.clone(), Ownership::Session)),
                path,
            },
        )
    }
    pub fn register_stream(
        &mut self,
        name: &str,
        stream: UnixStream,
    ) -> Result<(), Refusal> {
        stream.set_nonblocking(true).map_err(|_| Refusal::Setup)?;
        self.register(name, Provider::Stream(Some(stream)))
    }
    fn register(&self, name: &str, provider: Provider) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        if state.endpoints.iter().any(|e| e.name == name) {
            return Err(Refusal::Name);
        }
        if state.endpoints.len() == LIMIT {
            return Err(Refusal::Limit);
        }
        state.endpoints.push(Endpoint {
            name: name.into(),
            provider,
            witness: None,
            start_granted: false,
            closed: false,
            busy: false,
        });
        Ok(())
    }
    pub fn grant_start(
        &mut self,
        name: &str,
        granted: bool,
    ) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        let e = state
            .endpoints
            .iter_mut()
            .find(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        e.start_granted = granted;
        if let Provider::File { owner, .. } = &mut e.provider {
            owner.grant_read(granted);
        }
        Ok(())
    }
    pub fn grant_observe(&mut self, granted: bool) {
        self.state.borrow_mut().observe_granted = granted;
    }
    pub fn close(&mut self, name: &str) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        let e = state
            .endpoints
            .iter_mut()
            .find(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        if e.closed {
            return Err(Refusal::Closed);
        }
        e.closed = true;
        match &mut e.provider {
            Provider::File { owner, .. } => {
                owner.dispose().map_err(|_| Refusal::Exhausted)?;
            }
            Provider::Stream(stream) => {
                stream.take();
            }
        }
        Ok(())
    }
    /// Controlled setup injection; it never attempts OS resource exhaustion.
    #[cfg(any(test, feature = "test-support"))]
    pub fn inject_setup_failure(&mut self) {
        self.state.borrow_mut().fail_setup = true;
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn inject_cleanup_failure(
        &mut self,
        name: &str,
    ) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        let e = state
            .endpoints
            .iter_mut()
            .find(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        let Provider::File { owner, .. } = &mut e.provider else {
            return Err(Refusal::Type);
        };
        owner.inject_cleanup_failure();
        Ok(())
    }
    pub fn native_retirement(
        &self,
        name: &str,
    ) -> Result<crate::Retirement, Refusal> {
        let state = self.state.borrow();
        let e = state
            .endpoints
            .iter()
            .find(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        let Provider::File { owner, .. } = &e.provider else {
            return Err(Refusal::Type);
        };
        Ok(owner.retirement())
    }
    pub fn status(&self, work: &Value) -> Result<Status, Refusal> {
        let state = self.state.borrow();
        Ok(state.works[state.work(work)?].status.clone())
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
        state.data.borrow_mut().clear();
        let _ = state.invalidate();
    }
}
/// Retain explicitly to drive/join old File jobs after reset or Host wrapper loss.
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
    #[must_use]
    pub fn pending(&self) -> Vec<Status> {
        self.0
            .borrow()
            .debt
            .iter()
            .map(|d| d.status.clone())
            .collect()
    }
    #[must_use]
    pub fn status(&self) -> Vec<Status> {
        let state = self.0.borrow();
        state
            .works
            .iter()
            .map(|w| w.status.clone())
            .chain(state.debt.iter().map(|d| d.status.clone()))
            .collect()
    }
}

struct ContextState {
    identity: ResourceDomain,
    executions: Vec<Weak<RefCell<Running>>>,
}
/// The private call description every `app.work`/`app.data` entry returns.
/// The execution's router applies it to the Host and answers with a result
/// or a wait.
struct Call {
    namespace: Rc<str>,
    label: Rc<str>,
    arguments: Vec<Value>,
    /// The pending result's resource type, read through the `Invocation`.
    witness: Option<ResourceType>,
    namespace_index: usize,
    span: Span,
}
type Machine = CheckedMachine<'static, (), Call>;
type WorkProfile = Profile<'static, (), Call>;

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("app.work", API).unwrap();
    declarations.module("app.data", crate::data::API).unwrap();
    declarations
}
/// One entry per member except `withheld`. The interface and the entries
/// come from the same declarations here; `Profile::new` refuses an entry
/// built for another interface's member.
fn profile(withheld: &[&str]) -> Rc<WorkProfile> {
    let interface =
        Interface::check(&declarations(), &[], InterfaceLimits::default())
            .unwrap();
    let entries = interface
        .members()
        .iter()
        .enumerate()
        .filter_map(|(selector, source)| {
            let fipe::resolve::Origin::Host(namespace) = &source.member.origin
            else {
                return None;
            };
            let label = source.member.name.as_str();
            if !source.member.provider || withheld.contains(&label) {
                return None;
            }
            let (namespace, label): (Rc<str>, Rc<str>) =
                (namespace.as_str().into(), label.into());
            Some(Handler::new(
                interface.provider(selector)?,
                Transport::Value,
                move |(), mut call| Call {
                    namespace: namespace.clone(),
                    label: label.clone(),
                    arguments: call.arguments().to_vec(),
                    witness: call.pending_resource_type().ok(),
                    namespace_index: call.namespace(),
                    span: call.site(),
                },
            ))
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}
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

/// One original checked session; source is a single closed expression, with
/// local block bindings allowed. Every execution's handler table is `profile`.
pub struct Context {
    session: CheckedSession,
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
#[derive(Clone, PartialEq, Eq)]
struct Association {
    execution: ResourceDomain,
    context: ResourceDomain,
    host: ResourceDomain,
    generation: u64,
    /// The owed call: Core refuses a reply to any other or a stale one.
    call: CallId,
    work: usize,
}
/// Opaque cloneable token; only its exact still-pending execution can consume it once.
#[derive(Clone)]
pub struct Observer(Association);
struct WorkPending {
    association: Association,
    _permit: Rc<()>,
}
#[derive(Clone, PartialEq, Eq)]
struct MetadataAssociation {
    execution: ResourceDomain,
    context: ResourceDomain,
    host: ResourceDomain,
    generation: u64,
    call: CallId,
}
/// Authentic owner-thread association; retains no payload or provider.
#[derive(Clone)]
pub struct MetadataTicket(MetadataAssociation);
/// Copied historical metadata. It cannot authorize later native access.
pub struct MetadataReply {
    association: MetadataAssociation,
    snapshot: SchemaObservation,
    field: Option<FieldId>,
}
impl MetadataReply {
    #[must_use]
    pub const fn snapshot(&self) -> &SchemaObservation {
        &self.snapshot
    }
    #[must_use]
    pub const fn site(&self) -> &Site {
        self.snapshot.site()
    }
    #[must_use]
    pub const fn kind(&self) -> MetadataKind {
        if self.field.is_some() {
            MetadataKind::Field
        } else {
            MetadataKind::Schema
        }
    }
    #[must_use]
    pub fn field(&self) -> Option<&FieldSchema> {
        self.field
            .and_then(|id| self.snapshot.fields().iter().find(|f| f.id == id))
    }
    #[cfg(any(test, feature = "test-support"))]
    pub const fn universal_positive(&self) -> Result<bool, MetadataError> {
        Err(MetadataError::Unknown)
    }
}
/// A native protocol refusal preserves the submitted reply for its rightful owner.
pub struct MetadataPublishError {
    error: MetadataError,
    reply: Box<MetadataReply>,
}
impl MetadataPublishError {
    #[must_use]
    pub const fn error(&self) -> &MetadataError {
        &self.error
    }
    #[must_use]
    pub fn into_reply(self) -> MetadataReply {
        *self.reply
    }
}
struct MetadataCell {
    association: MetadataAssociation,
    subject: Rc<MetadataSubject>,
    prepared: Option<MetadataReply>,
    queued: Option<MetadataReply>,
    active: bool,
}
impl MetadataCell {
    fn release(&mut self) {
        self.active = false;
        self.subject.release();
        self.prepared = None;
        self.queued = None;
    }
}
struct MetadataPending(Rc<RefCell<MetadataCell>>);
impl Drop for MetadataPending {
    fn drop(&mut self) {
        self.0.borrow_mut().release();
    }
}
enum Pending {
    Work(WorkPending),
    Metadata(MetadataPending),
}
fn metadata_message(error: MetadataError) -> String {
    match error {
        MetadataError::Data(error) => format!("{error:?}"),
        error => format!("{error:?}"),
    }
}
struct Running {
    machine: Machine,
    source: Rc<str>,
    context: ResourceDomain,
    execution: ResourceDomain,
    /// The dispatched call still owed a reply.
    call: Option<CallId>,
    pending: Option<Pending>,
    valid: bool,
}
pub struct Execution(Rc<RefCell<Running>>);
pub enum Progress {
    Done(Result<Value, Fault>),
    Pending(Observer),
    Metadata(MetadataTicket),
}
impl Context {
    /// A context whose handler table lacks the members named in `withheld`.
    /// A run that can reach one of them is refused before any effect.
    ///
    /// # Panics
    /// If the fixture's own declarations do not check.
    #[must_use]
    pub fn withholding(withheld: &[&str]) -> Self {
        let mut session = CheckedSession::new(
            declarations(),
            check::Options::default(),
            InterfaceLimits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(report) = session.line("use app.work\nuse app.data")
        else {
            unreachable!()
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty());
        Self {
            source: report.source().into(),
            session,
            profile: profile(withheld),
            shared: Rc::new(RefCell::new(ContextState {
                identity: ResourceDomain::new(),
                executions: vec![],
            })),
            serial: 0,
        }
    }
    pub fn source(&self) -> &str {
        &self.source
    }
    pub fn prepare(&mut self, source: &str) -> Result<Checked, Refusal> {
        let serial = self.serial.checked_add(1).ok_or(Refusal::Exhausted)?;
        let module = fipe::parse::parse_line(fipe::lex::lex(source))
            .map_err(|_| Refusal::Source)?;
        let [Entry::Line(id)] = module.entries.as_slice() else {
            return Err(Refusal::Profile);
        };
        if matches!(module.expr(*id).unwrap().kind, ExprKind::Bind { .. }) {
            return Err(Refusal::Profile);
        }
        let report = match self.session.line(source) {
            Outcome::Done(report) => report.map_err(|_| Refusal::Source)?,
            Outcome::Request(_) => {
                // No source modules: settle the request; the line is refused.
                let _ = self.session.reply(Reply::File(None));
                return Err(Refusal::Profile);
            }
        };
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
        host.state
            .borrow()
            .data
            .borrow()
            .preflight_reset()
            .map_err(|_| Refusal::Exhausted)?;
        let fresh = Self::default();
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
            state.data.borrow_mut().reset();
            let abandoned = state.invalidate();
            state.generation = generation;
            state.next = 0;
            state.fail_setup = false;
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
impl Running {
    fn capture_metadata(&mut self, host: &Host, call: &Call) -> Route {
        let (label, arguments) = (&*call.label, &call.arguments);
        let result = (|| -> Result<MetadataTicket, MetadataError> {
            let mut state = host.state.borrow_mut();
            if !self.valid
                || !state.alive
                || state.context.as_ref() != Some(&self.context)
            {
                return Err(MetadataError::Association);
            }
            if !state.metadata_available {
                return Err(MetadataError::Unavailable);
            }
            state.metadata.retain(|cell| cell.borrow().active);
            if state.metadata.len() >= state.metadata_limits.pending {
                return Err(crate::data::DataError::Profile.into());
            }
            let kind = if label == "request_schema" {
                MetadataKind::Schema
            } else {
                MetadataKind::Field
            };
            let witness = call
                .witness
                .clone()
                .ok_or(MetadataError::Data(crate::data::DataError::Type))?;
            let (subject, snapshot, field) =
                state.data.borrow_mut().capture_metadata(
                    kind,
                    &arguments[0],
                    witness,
                    self.site(call),
                )?;
            let association = MetadataAssociation {
                execution: self.execution.clone(),
                context: self.context.clone(),
                host: state.domain.clone(),
                generation: state.generation,
                call: self.call.clone().expect("dispatched call"),
            };
            let metadata = Rc::new(RefCell::new(MetadataCell {
                subject,
                prepared: Some(MetadataReply {
                    association: association.clone(),
                    snapshot,
                    field,
                }),
                queued: None,
                active: true,
                association: association.clone(),
            }));
            state.metadata.push(metadata.clone());
            self.pending = Some(Pending::Metadata(MetadataPending(metadata)));
            Ok(MetadataTicket(association))
        })();
        match result {
            Ok(ticket) => Route::Metadata(ticket),
            Err(error) => Route::Encoded(Err(metadata_message(error))),
        }
    }
    fn metadata_cell(
        &self,
        host: &Host,
        association: &MetadataAssociation,
    ) -> Result<Rc<RefCell<MetadataCell>>, MetadataError> {
        let state = host.state.borrow();
        let Some(Pending::Metadata(pending)) = &self.pending else {
            return Err(MetadataError::Association);
        };
        let cell = pending.0.borrow();
        if !self.valid
            || !state.alive
            || !cell.active
            || &cell.association != association
            || association.host != state.domain
            || association.generation != state.generation
            || state.context.as_ref() != Some(&association.context)
        {
            return Err(MetadataError::Association);
        }
        Ok(pending.0.clone())
    }
    fn take_metadata_reply(
        &self,
        host: &Host,
        ticket: &MetadataTicket,
    ) -> Result<MetadataReply, MetadataError> {
        let cell = self.metadata_cell(host, &ticket.0)?;
        let reply = cell
            .borrow_mut()
            .prepared
            .take()
            .ok_or(MetadataError::AlreadyTaken);
        reply
    }
    fn validate_submission(
        &self,
        host: &Host,
        reply: &MetadataReply,
    ) -> Result<Rc<RefCell<MetadataCell>>, MetadataError> {
        let cell = self.metadata_cell(host, &reply.association)?;
        if cell.borrow().prepared.is_some() || cell.borrow().queued.is_some() {
            return Err(MetadataError::Association);
        }
        Ok(cell)
    }
    fn finish_metadata(
        &mut self,
        host: &Host,
        reply: &MetadataReply,
    ) -> Result<Value, String> {
        let Some(Pending::Metadata(pending)) = &self.pending else {
            unreachable!()
        };
        let subject = pending.0.borrow().subject.clone();
        let result = {
            let state = host.state.borrow();
            if state.metadata_available {
                state
                    .data
                    .borrow_mut()
                    .publish_metadata(&subject, &reply.snapshot)
                    .map_err(MetadataError::Data)
            } else {
                Err(MetadataError::Unavailable)
            }
        };
        self.pending = None;
        result.map_err(metadata_message)
    }
    fn site(&self, call: &Call) -> Site {
        Site {
            source: self.source.clone(),
            namespace: call.namespace_index,
            span: call.span,
        }
    }
    /// Dispatch the owed request to its entry, then route its description.
    fn dispatch(&mut self, host: &Host) -> Route {
        let (id, call) = self
            .machine
            .dispatch(&mut (), RunLimits::default())
            .unwrap()
            .into_parts();
        self.call = Some(id);
        self.route(host, &call)
    }
    /// Reply to the owed call and run on. A value Core refuses becomes a
    /// Host failure at the call.
    fn reply(
        &mut self,
        result: Result<Value, String>,
    ) -> Outcome<Result<Value, Fault>> {
        let call = self.call.take().expect("owed call");
        let limits = RunLimits::default();
        match self.machine.reply(&call, Reply::Value(result), limits) {
            Err(RunError::InvalidReply) => self
                .machine
                .reply(&call, Reply::Value(Err("InvalidReply".into())), limits)
                .unwrap(),
            outcome => outcome.unwrap(),
        }
    }
    /// Reply to the owed call and stop; the next `next_stop` resumes. A
    /// value Core refuses becomes a Host failure at the call; Core refusing
    /// the call itself is returned, never dropped.
    fn answer(&mut self, result: Result<Value, String>) -> Result<(), Refusal> {
        let call = self.call.take().expect("owed call");
        let limits = RunLimits::default();
        match self.machine.answer(&call, Reply::Value(result), limits) {
            Err(RunError::InvalidReply) => self.machine.answer(
                &call,
                Reply::Value(Err("InvalidReply".into())),
                limits,
            ),
            answered => answered,
        }
        .map_err(|error| {
            // The call was consumed; the scope must cancel at its next checkpoint.
            self.valid = false;
            refusal(&error)
        })
    }
    fn pending_answer(
        &mut self,
        host: &Host,
        observer: &Observer,
    ) -> Result<Option<Result<Value, String>>, Refusal> {
        if !self.valid
            || self.pending.as_ref().and_then(|p| match p {
                Pending::Work(p) => Some(&p.association),
                Pending::Metadata(_) => None,
            }) != Some(&observer.0)
        {
            return Err(Refusal::Association);
        }
        let mut state = host.state.borrow_mut();
        if !state.alive
            || observer.0.host != state.domain
            || observer.0.generation != state.generation
            || state.context.as_ref() != Some(&observer.0.context)
        {
            return Err(Refusal::Association);
        }
        let i = observer.0.work;
        state.checkpoint(i);
        let result = if state.observe_granted {
            let Some(terminal) = state.works[i].status.terminal.clone() else {
                return Ok(None);
            };
            state.deliver(i, terminal)
        } else {
            Err(format!("{:?}", Refusal::Grant))
        };
        self.pending = None;
        Ok(Some(result))
    }
    fn pump(
        &mut self,
        host: &Host,
        mut outcome: Outcome<Result<Value, Fault>>,
    ) -> Progress {
        loop {
            match outcome {
                Outcome::Done(result) => return Progress::Done(result),
                Outcome::Request(_) => match self.dispatch(host) {
                    Route::Metadata(ticket) => {
                        return Progress::Metadata(ticket)
                    }
                    Route::Pending(observer) => {
                        return Progress::Pending(observer)
                    }
                    Route::Encoded(result) => {
                        outcome = self.reply(result);
                    }
                    Route::Reply(result) => {
                        outcome =
                            self.reply(result.map_err(|e| format!("{e:?}")));
                    }
                },
            }
        }
    }
    // One dispatch over the declared members, one arm per route.
    #[allow(clippy::too_many_lines)]
    fn route(&mut self, host: &Host, call: &Call) -> Route {
        let arguments = &call.arguments;
        let result = {
            {
                let route = (&*call.namespace, &*call.label);
                if route.0 == "app.data" {
                    if route.1 == "request_schema" || route.1 == "request_field"
                    {
                        return self.capture_metadata(host, call);
                    }
                    let registry = host.state.borrow().data.clone();
                    let operation = registry.borrow_mut().prepare(
                        route.1,
                        arguments,
                        call.witness.clone(),
                        self.site(call),
                    );
                    return Route::Encoded(
                        operation
                            .and_then(crate::data::Operation::run)
                            .map_err(|e| format!("{e:?}")),
                    );
                }
                if route.0 == "app.work" {
                    let mut state = host.state.borrow_mut();
                    match route.1 {
                        "view" => match (&arguments[0], call.witness.clone()) {
                            (Value::Text(name), Some(witness)) => {
                                let index = state
                                    .views
                                    .iter()
                                    .position(|v| v.name == name.as_str())
                                    .ok_or(Refusal::Name);
                                match index {
                                    Err(error) => Err(error),
                                    Ok(i) => {
                                        let v = &mut state.views[i];
                                        if v.witness
                                            .as_ref()
                                            .is_some_and(|ty| ty != &witness)
                                        {
                                            Err(Refusal::Type)
                                        } else if !v.granted {
                                            Err(Refusal::Grant)
                                        } else {
                                            v.witness = Some(witness.clone());
                                            Ok(state.key(&witness, i as u64))
                                        }
                                    }
                                }
                            }
                            _ => Err(Refusal::Type),
                        },
                        "start_read_into" => {
                            call.witness.clone().ok_or(Refusal::Type).and_then(
                                |witness| {
                                    state.start_into(
                                        &arguments[0],
                                        true,
                                        &witness,
                                        self.site(call),
                                        Some(&arguments[1]),
                                    )
                                },
                            )
                        }
                        "file" | "stream" => {
                            match (&arguments[0], call.witness.clone()) {
                                (Value::Text(name), Some(witness)) => state
                                    .acquire(name, route.1 == "file", &witness),
                                _ => Err(Refusal::Type),
                            }
                        }
                        "start_read" | "start_stream_read" => {
                            call.witness.clone().ok_or(Refusal::Type).and_then(
                                |witness| {
                                    state.start(
                                        &arguments[0],
                                        route.1 == "start_read",
                                        &witness,
                                        self.site(call),
                                    )
                                },
                            )
                        }
                        "wait" => match state.work(&arguments[0]) {
                            Err(error) => Err(error),
                            Ok(_) if !state.observe_granted => {
                                Err(Refusal::Grant)
                            }
                            Ok(i) => {
                                if let Some(terminal) =
                                    state.works[i].status.terminal.clone()
                                {
                                    return Route::Encoded(
                                        state.deliver(i, terminal),
                                    );
                                }
                                {
                                    state
                                        .observers
                                        .retain(|p| p.strong_count() > 0);
                                    if state.observers.len() == LIMIT {
                                        Err(Refusal::Limit)
                                    } else {
                                        let permit = Rc::new(());
                                        state
                                            .observers
                                            .push(Rc::downgrade(&permit));
                                        let association = Association {
                                            execution: self.execution.clone(),
                                            context: self.context.clone(),
                                            host: state.domain.clone(),
                                            generation: state.generation,
                                            call: self
                                                .call
                                                .clone()
                                                .expect("dispatched call"),
                                            work: i,
                                        };
                                        self.pending =
                                            Some(Pending::Work(WorkPending {
                                                association: association
                                                    .clone(),
                                                _permit: permit,
                                            }));
                                        return Route::Pending(Observer(
                                            association,
                                        ));
                                    }
                                }
                            }
                        },
                        _ => Err(Refusal::Profile),
                    }
                } else {
                    Err(Refusal::Profile)
                }
            }
        };
        Route::Reply(result)
    }
}
enum Route {
    Reply(Result<Value, Refusal>),
    Encoded(Result<Value, String>),
    Pending(Observer),
    Metadata(MetadataTicket),
}

fn terminal_value(terminal: Terminal) -> Result<Value, String> {
    match terminal {
        Terminal::Text(text) => Ok(Value::text(&text)),
        Terminal::Error(error) => Err(format!("{error:?}")),
        Terminal::Abandoned => Err("Abandoned".into()),
        Terminal::Cancelled => Err("Cancelled".into()),
        Terminal::TimedOut => Err("TimedOut".into()),
    }
}
impl Execution {
    pub fn take_metadata_reply(
        &mut self,
        host: &Host,
        ticket: &MetadataTicket,
    ) -> Result<MetadataReply, MetadataError> {
        self.0.borrow_mut().take_metadata_reply(host, ticket)
    }
    pub fn publish_metadata(
        &mut self,
        host: &mut Host,
        reply: MetadataReply,
    ) -> Result<Progress, MetadataPublishError> {
        let mut running = self.0.borrow_mut();
        if let Err(error) = running.validate_submission(host, &reply) {
            return Err(MetadataPublishError {
                error,
                reply: Box::new(reply),
            });
        }
        let result = running.finish_metadata(host, &reply);
        drop(reply);
        let outcome = running.reply(result);
        Ok(running.pump(host, outcome))
    }
    pub fn cancel_metadata(
        &mut self,
        host: &mut Host,
        ticket: &MetadataTicket,
    ) -> Result<Progress, MetadataError> {
        let mut running = self.0.borrow_mut();
        running.metadata_cell(host, &ticket.0)?;
        running.pending = None;
        let outcome = running.reply(Err("Cancelled".into()));
        Ok(running.pump(host, outcome))
    }
    /// Observation never drives I/O. Wrong, duplicate and stale tokens leave the owed call intact.
    pub fn observe(
        &mut self,
        host: &mut Host,
        observer: &Observer,
    ) -> Result<Progress, Refusal> {
        let mut running = self.0.borrow_mut();
        let Some(result) = running.pending_answer(host, observer)? else {
            return Ok(Progress::Pending(observer.clone()));
        };
        let outcome = running.reply(result);
        Ok(running.pump(host, outcome))
    }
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
        Ok(running.pump(host, outcome))
    }
}

// Short names track Context, Host, streams and Work. Each test keeps
// one complete Work protocol scenario and its assertions together.
#[allow(clippy::many_single_char_names, clippy::too_many_lines)]
#[cfg(test)]
mod tests {
    use super::*;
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
        h.state.borrow_mut().next = u64::MAX;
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
        assert_eq!((&*call.namespace, &*call.label), ("app.work", "stream"));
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

    #[test]
    fn exact_monotonic_boundary_expires_at_equality() {
        let at = Instant::now();
        assert!(reached(at, at));
        assert!(!reached(
            at.checked_sub(Duration::from_nanos(1)).unwrap(),
            at
        ));
        assert!(reached(at + Duration::from_nanos(1), at));
    }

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
#[cfg(test)]
mod metadata_protocol_tests {
    use super::*;
    use crate::data::{DataGrants, DataLimits, SharedRecord};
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
