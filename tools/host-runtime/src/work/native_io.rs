//! Native endpoints, read work and physical debt.
use super::{
    io, reached, Book, Call, Cancel, CancelStatus, Cause, Charge, Control,
    Dimension, Drive, Execution, Host, Instant, Ledger, Pending, Progress, Rc,
    RefCell, Refusal, ResourceDomain, Retirement, Route, Running, Site,
    Snapshot, State, Status, Terminal, Timing, Value, Weak, WorkOutcome,
};
pub use crate::buffer::Buffer;
use crate::buffer::View;
use crate::{Owner, Ownership, ReadJob};
use fipe::admission::CallId;
use fipe::value::resource::ResourceType;
use std::{io::Read, os::unix::net::UnixStream, path::PathBuf};
pub(super) const LIMIT: usize = 4;
pub(super) const API: &str = "pub type resource File\npub type resource Stream\npub type resource Work\npub type resource View\npub file: String -> File\npub stream: String -> Stream\npub start_read: File -> Work\npub start_stream_read: Stream -> Work\npub wait: Work -> String\npub view: String -> View\npub start_read_into: File -> View -> Work";
#[derive(Clone)]
pub struct Retired {
    pub status: Status,
    pub result: Result<Vec<u8>, io::ErrorKind>,
    pub native: crate::Retirement,
}
/// Semantic UTF-8 text, retaining its controlled copy occupancy across report clones.
#[derive(Clone)]
pub struct Text {
    pub(super) value: Rc<str>,
    pub(super) charge: Option<Rc<Charge>>,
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
pub enum NativeRead {
    Bytes(Snapshot),
    Error(io::ErrorKind),
}
pub(super) struct PhysicalRead {
    pub(super) read: NativeRead,
}
#[derive(Clone)]
pub struct WorkReport {
    pub status: Status,
    pub native: Option<crate::Retirement>,
    pub outcome: Option<WorkOutcome>,
    pub timing: Timing,
    pub(super) physical: Option<Rc<PhysicalRead>>,
}
impl WorkReport {
    #[must_use]
    pub fn physical_read(&self) -> Option<&NativeRead> {
        self.physical.as_ref().map(|p| &p.read)
    }
}
pub(super) struct ViewEntry {
    pub(super) name: String,
    pub(super) view: View,
    pub(super) witness: Option<ResourceType>,
    pub(super) granted: bool,
}
pub(super) enum Provider {
    File { owner: Box<Owner>, path: PathBuf },
    Stream(Option<UnixStream>),
}
pub(super) struct Endpoint {
    pub(super) name: String,
    pub(super) provider: Provider,
    pub(super) witness: Option<ResourceType>,
    pub(super) start_granted: bool,
    pub(super) closed: bool,
    pub(super) busy: bool,
}
pub(super) enum Job {
    File(ReadJob),
    Stream { stream: UnixStream, bytes: [u8; 3] },
}
pub(super) struct Work {
    pub(super) status: Status,
    pub(super) witness: ResourceType,
    pub(super) endpoint: usize,
    pub(super) job: Option<Job>,
    pub(super) control: Rc<RefCell<Control>>,
    pub(super) scope: Option<u64>,
    pub(super) charge: Option<Charge>,
    pub(super) attempt_quantum: usize,
}
pub(super) struct Debt {
    pub(super) status: Status,
    pub(super) job: ReadJob,
    pub(super) retirement: crate::Retirement,
    pub(super) control: Rc<RefCell<Control>>,
    pub(super) charge: Option<Charge>,
    pub(super) scope: Option<u64>,
}
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Association {
    pub(super) execution: ResourceDomain,
    pub(super) context: ResourceDomain,
    pub(super) host: ResourceDomain,
    pub(super) generation: u64,
    /// The owed call: Core refuses a reply to any other or a stale one.
    pub(super) call: CallId,
    pub(super) work: usize,
}
/// Opaque cloneable token; only its exact still-pending execution can consume it once.
#[derive(Clone)]
pub struct Observer(pub(super) Association);
pub(super) struct WorkPending {
    pub(super) association: Association,
    pub(super) _permit: Rc<()>,
}

#[derive(Default)]
pub(super) struct NativeState {
    pub(super) next: u64,
    pub(super) endpoints: Vec<Endpoint>,
    pub(super) works: Vec<Work>,
    pub(super) debt: Vec<Debt>,
    pub(super) observers: Vec<Weak<()>>,
    pub(super) observe_granted: bool,
    pub(super) fail_setup: bool,
    pub(super) views: Vec<ViewEntry>,
    pub(super) cursor: usize,
    pub(super) pass_started: [bool; LIMIT],
}
impl State {
    pub(super) fn physical_reads(&self) -> usize {
        self.native.debt.len()
            + self.native.works.iter().filter(|w| w.job.is_some()).count()
    }
    pub(super) fn invalidate_reads(&mut self) -> Vec<Status> {
        self.native.observers.clear();
        for i in 0..self.native.works.len() {
            if self.native.works[i].scope.is_some() {
                self.request_stop(i, Cause::ScopeExit);
                self.checkpoint(i);
            }
        }
        let mut abandoned = Vec::new();
        for mut work in self.native.works.drain(..) {
            if work.status.terminal.is_none() {
                work.status.terminal = Some(Terminal::Abandoned);
            }
            if let Some(Job::File(job)) = work.job.take() {
                let Provider::File { owner, .. } =
                    &self.native.endpoints[work.endpoint].provider
                else {
                    unreachable!()
                };
                self.native.debt.push(Debt {
                    status: work.status.clone(),
                    job,
                    retirement: owner.retirement(),
                    control: work.control.clone(),
                    charge: work.charge.take(),
                    scope: work.scope,
                });
            }
            work.status.physical = matches!(
                self.native.endpoints[work.endpoint].provider,
                Provider::File { .. }
            ) && work.status.physical;
            work.control.borrow_mut().status.physical = work.status.physical;
            abandoned.push(work.status);
        }
        // Returned WouldBlock holds no kernel access. Dropping its job stops future attempts.
        self.native.endpoints.clear();
        self.native.views.clear();
        self.context = None;
        self.native.observe_granted = false;
        abandoned
    }
    // One retirement pass over every Work; the steps share its quantum.
    #[allow(clippy::too_many_lines)]
    pub(super) fn drive_reads(&mut self) -> Drive {
        let mut report = Drive::default();
        let quantum = self
            .budget
            .as_ref()
            .map_or(LIMIT, |b| Ledger::limits(b).attempts.min(LIMIT));
        let count = self.native.works.len();
        let mut attempts = 0;
        let mut scope_attempts: Vec<(Option<u64>, usize)> = vec![];
        for offset in 0..count {
            let i = (self.native.cursor + offset) % count;
            self.checkpoint(i);
            if matches!(self.native.works[i].job, Some(Job::Stream { .. })) {
                if self.pass_attempts.is_some() && self.native.pass_started[i] {
                    continue;
                }
                let scope = self.native.works[i].scope;
                let used = scope_attempts
                    .iter()
                    .find(|s| s.0 == scope)
                    .map_or(0, |s| s.1);
                if used >= self.native.works[i].attempt_quantum {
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
            let Some(job) = self.native.works[i].job.take() else {
                continue;
            };
            match job {
                Job::File(job) if !job.is_finished() => {
                    self.native.works[i].job = Some(Job::File(job));
                }
                Job::File(job) => {
                    let result = job.finish().result;
                    self.publish(i, result);
                    report.retired += 1;
                    report.published += usize::from(
                        self.native.works[i].status.publications == 1
                            && self.native.works[i]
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
                    self.native.works[i].status.attempts =
                        self.native.works[i].status.attempts.saturating_add(1);
                    match stream.read(&mut bytes) {
                        Err(error)
                            if error.kind() == io::ErrorKind::WouldBlock =>
                        {
                            self.native.works[i].job =
                                Some(Job::Stream { stream, bytes });
                        }
                        result => {
                            let endpoint = &mut self.native.endpoints
                                [self.native.works[i].endpoint];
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
            self.native.cursor = (self.native.cursor + 1) % count;
        }
        let mut i = 0;
        while i < self.native.debt.len() {
            if self.native.debt[i].job.is_finished() {
                let mut debt = self.native.debt.remove(i);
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
    pub(super) fn request_stop(&self, i: usize, cause: Cause) {
        let mut c = self.native.works[i].control.borrow_mut();
        if c.outcome.is_none() && c.status.requested.is_none() {
            c.status.requested = Some(cause);
        }
    }
    pub(super) fn checkpoint(&mut self, i: usize) {
        let due = self.native.works[i]
            .control
            .borrow()
            .timing
            .deadline
            .is_some_and(|at| reached(Instant::now(), at));
        if due {
            self.request_stop(i, Cause::Deadline);
        }
        let cause = self.native.works[i].control.borrow().status.requested;
        if let Some(cause) = cause {
            if self.native.works[i].status.terminal.is_none() {
                let timeout = cause == Cause::Deadline;
                self.native.works[i].status.terminal = Some(if timeout {
                    Terminal::TimedOut
                } else {
                    Terminal::Cancelled
                });
                self.native.works[i].status.publications += 1;
                let mut c = self.native.works[i].control.borrow_mut();
                c.outcome = Some(if timeout {
                    WorkOutcome::TimedOut
                } else {
                    WorkOutcome::Cancelled
                });
                c.status.acknowledged = true;
                c.timing.checkpoint = Some(Instant::now());
                drop(c);
                if matches!(self.native.works[i].job, Some(Job::Stream { .. }))
                {
                    if let Some(Job::Stream { stream, .. }) =
                        self.native.works[i].job.take()
                    {
                        let endpoint = &mut self.native.endpoints
                            [self.native.works[i].endpoint];
                        if !endpoint.closed {
                            endpoint.provider = Provider::Stream(Some(stream));
                        }
                    }
                    self.native.works[i].status.physical = false;
                    self.native.works[i].control.borrow_mut().status.physical =
                        false;
                    self.native.works[i].charge.take();
                    self.native.endpoints[self.native.works[i].endpoint].busy =
                        false;
                }
            }
        }
    }
    pub(super) fn physical_result(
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
    pub(super) fn publish(
        &mut self,
        i: usize,
        result: Result<Vec<u8>, io::ErrorKind>,
    ) {
        self.checkpoint(i);
        let work = &mut self.native.works[i];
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
        self.native.endpoints[work.endpoint].busy = false;
    }
    pub(super) fn deliver(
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
        self.native.works[i].status.deliveries += 1;
        terminal_value(terminal)
    }
    pub(super) fn key(&self, witness: &ResourceType, slot: u64) -> Value {
        let mut key = self.generation.to_le_bytes().to_vec();
        key.extend(slot.to_le_bytes());
        self.domain.issue(witness, Rc::from(key))
    }
    pub(super) fn identity(
        &self,
        value: &Value,
    ) -> Result<(u64, ResourceType), Refusal> {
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
    pub(super) fn work(&self, value: &Value) -> Result<usize, Refusal> {
        let (id, witness) = self.identity(value)?;
        let i = self
            .native
            .works
            .iter()
            .position(|w| w.status.id == id)
            .ok_or(Refusal::Key)?;
        if witness != self.native.works[i].witness {
            return Err(Refusal::Type);
        }
        Ok(i)
    }
    pub(super) fn scoped_input(&self, value: &Value) -> Result<(), Refusal> {
        let check = |value: &Value| {
            let (id, ty) = self.identity(value)?;
            if self
                .native
                .works
                .iter()
                .any(|w| w.status.id == id && w.witness == ty)
            {
                return Ok(());
            }
            let i = usize::try_from(id).map_err(|_| Refusal::Key)?;
            match self.native.views.get(i) {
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
    pub(super) fn acquire(
        &mut self,
        name: &str,
        file: bool,
        witness: &ResourceType,
    ) -> Result<Value, Refusal> {
        let i = self
            .native
            .endpoints
            .iter()
            .position(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        let endpoint = &mut self.native.endpoints[i];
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
    pub(super) fn start(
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
    pub(super) fn start_into(
        &mut self,
        value: &Value,
        file: bool,
        witness: &ResourceType,
        site: Site,
        view: Option<&Value>,
    ) -> Result<Value, Refusal> {
        let (slot, ty) = self.identity(value)?;
        let i = usize::try_from(slot).map_err(|_| Refusal::Key)?;
        let endpoint = self.native.endpoints.get(i).ok_or(Refusal::Key)?;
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
            let entry = self.native.views.get(index).ok_or(Refusal::Key)?;
            if entry.witness.as_ref() != Some(&ty) {
                return Err(Refusal::Type);
            }
            Some(index)
        } else {
            None
        };
        if !endpoint.start_granted
            || view_index.is_some_and(|i| !self.native.views[i].granted)
        {
            return Err(Refusal::Grant);
        }
        if endpoint.closed {
            return Err(Refusal::Closed);
        }
        if endpoint.busy {
            return Err(Refusal::Busy);
        }
        let id = self.native.next.checked_add(1).ok_or(Refusal::Exhausted)?;
        if self.native.works.len() == LIMIT || self.physical() == LIMIT {
            return Err(Refusal::Limit);
        }
        let deadline = self.active_scope.as_ref().and_then(|s| s.2);
        if deadline.is_some_and(|at| Instant::now() >= at) {
            return Err(Refusal::Closed);
        }
        let lease = match view_index {
            Some(i) => Some(self.native.views[i].view.lease()?),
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
        let len =
            view_index.map_or(3, |i| self.native.views[i].view.len) as u64;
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
        self.native.works.push(Work {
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
        if self.native.fail_setup {
            self.native.fail_setup = false;
            self.native.works.pop();
            return Err(Refusal::Setup);
        }
        let endpoint = &mut self.native.endpoints[i];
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
                self.native.works.pop();
                return Err(error);
            }
        };
        if let Some(charge) = &mut charge {
            charge.commit(Dimension::HandoffBytes, len);
        }
        self.native.works.last_mut().unwrap().charge = charge;
        self.native.next = id;
        if let Some(left) = self.pass_attempts.as_mut() {
            *left -= 1;
        }
        endpoint.busy = true;
        let index = self.native.works.len() - 1;
        if self.pass_attempts.is_some() {
            self.native.pass_started[index] = true;
        }
        match job {
            Job::Stream {
                mut stream,
                mut bytes,
            } => match stream.read(&mut bytes) {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.native.works[index].job =
                        Some(Job::Stream { stream, bytes });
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
            job @ Job::File(_) => self.native.works[index].job = Some(job),
        }
        self.native.works[index].status.physical =
            self.native.works[index].job.is_some();
        self.native.works[index]
            .control
            .borrow_mut()
            .status
            .physical = self.native.works[index].job.is_some();
        Ok(self.key(witness, id))
    }
}
impl Host {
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
    pub(super) fn register_local_view(
        &self,
        name: &str,
        buffer: &Buffer,
        offset: usize,
        len: usize,
        local: Option<&Book>,
    ) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        if state.native.views.iter().any(|v| v.name == name) {
            return Err(Refusal::Name);
        }
        let view = buffer.view(
            state.budget.as_ref().ok_or(Refusal::Profile)?,
            local,
            offset,
            len,
        )?;
        state.native.views.push(ViewEntry {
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
            .native
            .views
            .iter_mut()
            .find(|v| v.name == name)
            .ok_or(Refusal::Name)?
            .granted = granted;
        Ok(())
    }
    pub fn cancel_handle(&self, value: &Value) -> Result<Cancel, Refusal> {
        let state = self.state.borrow();
        let i = state.work(value)?;
        if state.budget.is_none() {
            return Err(Refusal::Profile);
        }
        Ok(Cancel {
            state: self.state.clone(),
            control: state.native.works[i].control.clone(),
        })
    }
    pub fn outcome(&self, value: &Value) -> Result<WorkReport, Refusal> {
        let state = self.state.borrow();
        let work = &state.native.works[state.work(value)?];
        if !state.native.observe_granted {
            return Err(Refusal::Grant);
        }
        let control = work.control.borrow();
        Ok(WorkReport {
            status: work.status.clone(),
            native: match &state.native.endpoints[work.endpoint].provider {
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
    pub(super) fn register(
        &self,
        name: &str,
        provider: Provider,
    ) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        if state.native.endpoints.iter().any(|e| e.name == name) {
            return Err(Refusal::Name);
        }
        if state.native.endpoints.len() == LIMIT {
            return Err(Refusal::Limit);
        }
        state.native.endpoints.push(Endpoint {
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
            .native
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
        self.state.borrow_mut().native.observe_granted = granted;
    }
    pub fn close(&mut self, name: &str) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        let e = state
            .native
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
        self.state.borrow_mut().native.fail_setup = true;
    }
    #[cfg(any(test, feature = "test-support"))]
    pub fn inject_cleanup_failure(
        &mut self,
        name: &str,
    ) -> Result<(), Refusal> {
        let mut state = self.state.borrow_mut();
        let e = state
            .native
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
            .native
            .endpoints
            .iter()
            .find(|e| e.name == name)
            .ok_or(Refusal::Name)?;
        let Provider::File { owner, .. } = &e.provider else {
            return Err(Refusal::Type);
        };
        Ok(owner.retirement())
    }
}
impl Retirement {
    #[must_use]
    pub fn pending(&self) -> Vec<Status> {
        self.0
            .borrow()
            .native
            .debt
            .iter()
            .map(|d| d.status.clone())
            .collect()
    }
}
impl Running {
    pub(super) fn pending_answer(
        &mut self,
        host: &Host,
        observer: &Observer,
    ) -> Result<Option<Result<Value, String>>, Refusal> {
        let association = match &self.pending {
            Some(Pending::Work(pending)) => Some(&pending.association),
            _ => None,
        };
        if !self.valid || association != Some(&observer.0) {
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
        let result = if state.native.observe_granted {
            let Some(terminal) = state.native.works[i].status.terminal.clone()
            else {
                return Ok(None);
            };
            state.deliver(i, terminal)
        } else {
            Err(format!("{:?}", Refusal::Grant))
        };
        self.pending = None;
        Ok(Some(result))
    }
    #[allow(clippy::too_many_lines)]
    pub(super) fn route_read(&mut self, host: &Host, call: &Call) -> Route {
        let arguments = &call.arguments;
        let route = (&*call.namespace, &*call.label);
        let result = {
            let mut state = host.state.borrow_mut();
            match route.1 {
                "view" => match (&arguments[0], call.witness.clone()) {
                    (Value::Text(name), Some(witness)) => {
                        let index = state
                            .native
                            .views
                            .iter()
                            .position(|v| v.name == name.as_str())
                            .ok_or(Refusal::Name);
                        match index {
                            Err(error) => Err(error),
                            Ok(i) => {
                                let v = &mut state.native.views[i];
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
                        (Value::Text(name), Some(witness)) => {
                            state.acquire(name, route.1 == "file", &witness)
                        }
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
                    Ok(_) if !state.native.observe_granted => {
                        Err(Refusal::Grant)
                    }
                    Ok(i) => {
                        if let Some(terminal) =
                            state.native.works[i].status.terminal.clone()
                        {
                            return Route::Encoded(state.deliver(i, terminal));
                        }
                        {
                            state
                                .native
                                .observers
                                .retain(|p| p.strong_count() > 0);
                            if state.native.observers.len() == LIMIT {
                                Err(Refusal::Limit)
                            } else {
                                let permit = Rc::new(());
                                state
                                    .native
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
                                        association: association.clone(),
                                        _permit: permit,
                                    }));
                                return Route::Pending(Observer(association));
                            }
                        }
                    }
                },
                _ => Err(Refusal::Profile),
            }
        };
        Route::Reply(result)
    }
}
impl Execution {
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
}

impl Host {
    pub fn status(&self, work: &Value) -> Result<Status, Refusal> {
        let state = self.state.borrow();
        Ok(state.native.works[state.work(work)?].status.clone())
    }
}
impl Retirement {
    #[must_use]
    pub fn status(&self) -> Vec<Status> {
        let state = self.0.borrow();
        state
            .native
            .works
            .iter()
            .map(|w| w.status.clone())
            .chain(state.native.debt.iter().map(|d| d.status.clone()))
            .collect()
    }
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
