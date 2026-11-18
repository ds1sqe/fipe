//! One flat application scope over the checked Machine and Work routing.
use super::{
    refusal, Accounting, Book, Cause, Charge, Checked, Context, Deadline,
    Dimension, Fault, Host, Ledger, Limits, Machine, OperationOptions, Rc,
    RefCell, Refusal, ResourceDomain, Route, RunLimits, Running, Site, State,
    Timing, Value,
};
use fipe::{embed::Request, ir::Type, vm::Stop};
#[cfg(feature = "native-io")]
mod native_io;
#[cfg(feature = "native-io")]
use super::{native_io::LIMIT, Observer};
#[cfg(feature = "data")]
mod data;
#[cfg(any(feature = "native-io", feature = "data"))]
use super::Pending;

#[derive(Clone, Debug, PartialEq)]
pub enum TaskEnd {
    Computed { value: Value, site: Site },
    Fault { fault: Fault, source: Rc<str> },
    Cancelled { site: Site },
    TimedOut { site: Site },
}
#[derive(Clone, Debug, PartialEq)]
pub struct TaskReport {
    pub id: u64,
    pub end: TaskEnd,
    pub publications: u64,
    pub timing: Timing,
    pub fuel_used: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub enum FailureClassification {
    RecoverableErr {
        task: u64,
        payload: Value,
        site: Site,
    },
    ExecutionFault {
        task: u64,
    },
}
#[derive(Clone, Debug, PartialEq)]
pub struct ScopeStatus {
    pub closed: bool,
    pub failures: Vec<FailureClassification>,
    pub tasks: usize,
    pub physical: usize,
}
pub enum Join {
    Pending(ScopeStatus),
    Done(ScopeStatus),
}
pub enum ScopedProgress {
    Yielded,
    Waiting,
    Done(TaskReport),
}
/// Exact scope/task association; callers cannot manufacture a task from a slot.
#[derive(Clone)]
pub struct Task {
    issuer: ResourceDomain,
    id: u64,
}
struct Entry {
    id: u64,
    running: Rc<RefCell<Running>>,
    end: Option<TaskEnd>,
    site: Site,
    schema: Type,
    deadline: Option<Deadline>,
    timing: Timing,
    requested: Option<Cause>,
    _charge: Charge,
}
/// Owner-thread scope; native ownership remains retained by Work/Retirement after wrapper loss.
pub struct Scope {
    state: Rc<RefCell<State>>,
    issuer: ResourceDomain,
    id: u64,
    generation: u64,
    local: Book,
    limits: Limits,
    entries: Vec<Entry>,
    failures: Vec<FailureClassification>,
    closed: bool,
    sealed: bool,
    cursor: usize,
}
impl Host {
    pub fn scope(&mut self, local: Limits) -> Result<Scope, Refusal> {
        let mut state = self.state.borrow_mut();
        let global =
            Ledger::limits(state.budget.as_ref().ok_or(Refusal::Profile)?);
        let limits = global.tighten(&local);
        if limits.stops == 0
            || limits.attempts == 0
            || limits.deliveries == 0
            || limits.observations == 0
        {
            return Err(Refusal::Profile);
        }
        let id = state.next_scope.checked_add(1).ok_or(Refusal::Exhausted)?;
        state.next_scope = id;
        Ok(Scope {
            state: self.state.clone(),
            issuer: ResourceDomain::new(),
            id,
            generation: state.generation,
            local: Ledger::new(local),
            limits,
            entries: vec![],
            failures: vec![],
            closed: false,
            sealed: false,
            cursor: 0,
        })
    }
}
impl Scope {
    fn host(&self, host: &Host) -> Result<(), Refusal> {
        if !Rc::ptr_eq(&self.state, &host.state) {
            return Err(Refusal::Issuer);
        }
        Ok(())
    }
    fn index(&self, task: &Task) -> Result<usize, Refusal> {
        if task.issuer != self.issuer {
            return Err(Refusal::Association);
        }
        self.entries
            .iter()
            .position(|e| e.id == task.id)
            .ok_or(Refusal::Association)
    }
    #[must_use]
    pub fn accounting(&self) -> Accounting {
        Ledger::accounting(&self.local)
    }
    // Keep the admission order together across the optional operation facets.
    #[allow(clippy::too_many_lines)]
    pub fn execute(
        &mut self,
        context: &mut Context,
        host: &mut Host,
        checked: &Checked,
        input: Option<Value>,
        options: OperationOptions,
    ) -> Result<(Task, ScopedProgress), Refusal> {
        self.host(host)?;
        let identity = context.shared.borrow().identity.clone();
        if identity != checked.context {
            return Err(Refusal::Context);
        }
        let mut state = self.state.borrow_mut();
        if state.context.as_ref().is_some_and(|c| c != &identity)
            || state.generation != self.generation
        {
            return Err(Refusal::Context);
        }
        if let Some(input) = &input {
            state.scoped_input(input)?;
        }
        let (admitted, deadline) = match options {
            OperationOptions::None => (state.clock.now(), None),
            OperationOptions::After(duration) => {
                let (admitted, deadline) = state.deadline_after(duration)?;
                (Ok(admitted), Some(deadline))
            }
            OperationOptions::At(deadline) => {
                state
                    .clock
                    .validate(&deadline)
                    .map_err(|_| Refusal::Clock)?;
                (state.clock.now(), Some(deadline))
            }
        };
        if self.closed {
            return Err(Refusal::Closed);
        }
        let id = (self.entries.len() as u64)
            .checked_add(1)
            .ok_or(Refusal::Exhausted)?;
        let charge = Charge::reserve(
            state.budget.as_ref().unwrap(),
            Some(&self.local),
            &[(Dimension::Tasks, 1)],
        )?;
        drop(state);
        let mut machine =
            Machine::new(context.profile.clone(), Some(self.limits.fuel));
        let limits = RunLimits::default();
        match input {
            Some(input) => {
                machine.begin_with_input(&checked.code, input, limits)
            }
            None => machine.begin(&checked.code, limits),
        }
        .map_err(|error| refusal(&error))?;
        let (site, mut schema) = {
            let view = machine.view().expect("begun run");
            let tables = view.tables();
            let node = &tables.nodes[view.bodies()[view.main()].node];
            (
                Site {
                    source: checked.source.clone(),
                    namespace: node.namespace,
                    span: node.span,
                },
                node.ty.clone(),
            )
        };
        if let Type::Function { result, .. } = schema {
            schema = *result;
        }
        let running = Rc::new(RefCell::new(Running {
            machine,
            source: checked.source.clone(),
            context: identity.clone(),
            #[cfg(any(feature = "native-io", feature = "data"))]
            execution: ResourceDomain::new(),
            call: None,
            pending: None,
            valid: true,
        }));
        let mut shared = context.shared.borrow_mut();
        shared.executions.retain(|e| e.strong_count() > 0);
        shared.executions.push(Rc::downgrade(&running));
        drop(shared);
        self.state.borrow_mut().context = Some(identity);
        self.entries.push(Entry {
            id,
            running,
            end: None,
            site,
            schema,
            deadline: deadline.clone(),
            timing: Timing {
                admitted,
                deadline,
                checkpoint: None,
            },
            requested: None,
            _charge: charge,
        });
        let task = Task {
            issuer: self.issuer.clone(),
            id,
        };
        self.checkpoint(self.entries.len() - 1);
        Ok((task.clone(), self.progress(self.index(&task)?)))
    }
    fn progress(&self, i: usize) -> ScopedProgress {
        let entry = &self.entries[i];
        match &entry.end {
            Some(end) => ScopedProgress::Done(TaskReport {
                id: entry.id,
                end: end.clone(),
                publications: 1,
                timing: entry.timing.clone(),
                fuel_used: entry.running.borrow().machine.charged(),
            }),
            None if entry.running.borrow().pending.is_some() => {
                ScopedProgress::Waiting
            }
            None => ScopedProgress::Yielded,
        }
    }
    fn checkpoint(&mut self, i: usize) {
        let entry = &mut self.entries[i];
        if entry.end.is_some() {
            return;
        }
        let mut end = entry.requested.map(|cause| {
            if cause == Cause::Deadline {
                TaskEnd::TimedOut {
                    site: entry.site.clone(),
                }
            } else {
                TaskEnd::Cancelled {
                    site: entry.site.clone(),
                }
            }
        });
        if end.is_none() {
            if let Some(deadline) = &entry.deadline {
                match self.state.borrow_mut().clock.is_due(deadline) {
                    Ok(false) => {}
                    Ok(true) => {
                        entry.requested = Some(Cause::Deadline);
                        end = Some(TaskEnd::TimedOut {
                            site: entry.site.clone(),
                        });
                    }
                    Err(error) => {
                        end = Some(TaskEnd::Fault {
                            fault: entry.site.clock_fault(error),
                            source: entry.site.source.clone(),
                        });
                    }
                }
            }
        }
        if end.is_none() && !entry.running.borrow().valid {
            entry.requested = Some(Cause::ScopeExit);
            end = Some(TaskEnd::Cancelled {
                site: entry.site.clone(),
            });
        }
        if let Some(end) = end {
            self.finish_task(i, end);
        }
    }

    fn finish_task(&mut self, i: usize, end: TaskEnd) {
        let entry = &mut self.entries[i];
        let fault = matches!(end, TaskEnd::Fault { .. });
        let mut running = entry.running.borrow_mut();
        running.pending = None;
        running.call = None;
        running.machine.abandon();
        entry.timing.checkpoint = Some(self.state.borrow_mut().clock.now());
        entry.end = Some(end);
        drop(running);
        if fault {
            self.failures
                .push(FailureClassification::ExecutionFault { task: entry.id });
            self.stop(Cause::SiblingFailed);
        }
    }

    fn stop(&mut self, cause: Cause) {
        self.closed = true;
        for i in 0..self.entries.len() {
            if self.entries[i].requested.is_none() {
                self.entries[i].requested = Some(cause);
            }
            self.checkpoint(i);
        }
        #[cfg(feature = "native-io")]
        let mut state = self.state.borrow_mut();
        #[cfg(feature = "native-io")]
        for i in 0..state.native.works.len() {
            if state.native.works[i].scope == Some(self.id) {
                state.request_stop(i, cause);
                state.checkpoint(i);
            }
        }
    }
    pub fn cancel(&mut self, host: &mut Host) -> Result<ScopeStatus, Refusal> {
        self.host(host)?;
        if !self.state.borrow().cancel_granted {
            return Err(Refusal::Grant);
        }
        for entry in &mut self.entries {
            if entry.end.is_none() && entry.requested.is_none() {
                entry.requested = Some(Cause::Requested);
            }
        }
        #[cfg(feature = "native-io")]
        let state = self.state.borrow();
        #[cfg(feature = "native-io")]
        for i in 0..state.native.works.len() {
            if state.native.works[i].scope == Some(self.id) {
                state.request_stop(i, Cause::Requested);
            }
        }
        #[cfg(feature = "native-io")]
        drop(state);
        self.closed = true;
        Ok(self.status())
    }
    pub fn close(&mut self, host: &mut Host) -> Result<ScopeStatus, Refusal> {
        self.host(host)?;
        self.stop(Cause::ScopeExit);
        self.sealed = true;
        Ok(self.status())
    }
    #[must_use]
    pub fn status(&self) -> ScopeStatus {
        #[cfg(feature = "native-io")]
        let state = self.state.borrow();
        #[cfg(feature = "native-io")]
        let physical = state
            .native
            .works
            .iter()
            .filter(|w| w.scope == Some(self.id) && w.job.is_some())
            .count()
            + state
                .native
                .debt
                .iter()
                .filter(|d| d.scope == Some(self.id))
                .count();
        #[cfg(not(feature = "native-io"))]
        let physical = 0;
        ScopeStatus {
            closed: self.closed,
            failures: self.failures.clone(),
            tasks: self.entries.iter().filter(|e| e.end.is_none()).count(),
            physical,
        }
    }
    pub fn join(&mut self, host: &mut Host) -> Result<Join, Refusal> {
        self.host(host)?;
        if !self.sealed {
            self.close(host)?;
        }
        self.drive(host)?;
        let status = self.status();
        Ok(if status.tasks == 0 && status.physical == 0 {
            Join::Done(status)
        } else {
            Join::Pending(status)
        })
    }
    pub fn observe(
        &mut self,
        host: &mut Host,
        task: &Task,
    ) -> Result<ScopedProgress, Refusal> {
        self.host(host)?;
        let i = self.index(task)?;
        self.drive(host)?;
        Ok(self.progress(i))
    }
    /// One Host pass shares stop/observation/delivery allowances among runnable tasks.
    // One pass with shared allowances; splitting it would thread them through.
    #[allow(clippy::too_many_lines)]
    pub fn drive(&mut self, host: &mut Host) -> Result<(), Refusal> {
        self.host(host)?;
        {
            let mut state = host.state.borrow_mut();
            state.pass_attempts = Some(self.limits.attempts);
            #[cfg(feature = "native-io")]
            {
                state.native.pass_started = [false; LIMIT];
                for i in 0..state.native.works.len() {
                    state.checkpoint(i);
                }
            }
        }
        #[cfg(feature = "native-io")]
        {
            let faults: Vec<_> = host
                .state
                .borrow()
                .native
                .works
                .iter()
                .filter(|w| w.scope == Some(self.id))
                .filter_map(|w| {
                    let Some(super::Terminal::ClockFault(error)) =
                        w.status.terminal
                    else {
                        return None;
                    };
                    Some((w.task?, w.status.start.clone(), error))
                })
                .collect();
            for (task, site, error) in faults {
                if let Some(i) =
                    self.entries.iter().position(|entry| entry.id == task)
                {
                    if self.entries[i].end.is_none()
                        && self.entries[i].requested.is_none()
                    {
                        // Publish the owner's fault before stopping its siblings.
                        self.finish_task(
                            i,
                            TaskEnd::Fault {
                                fault: site.clock_fault(error),
                                source: site.source,
                            },
                        );
                    } else {
                        self.checkpoint(i);
                    }
                }
                if !self.failures.iter().any(|f| matches!(f, FailureClassification::ExecutionFault { task: id } if *id == task)) {
                    self.failures.push(FailureClassification::ExecutionFault { task });
                    self.stop(Cause::SiblingFailed);
                }
            }
        }
        let count = self.entries.len();
        let mut stops = 0;
        #[cfg(any(feature = "native-io", feature = "data"))]
        let mut observations = 0;
        #[cfg(any(feature = "native-io", feature = "data"))]
        let mut deliveries = 0;
        #[cfg(not(any(feature = "native-io", feature = "data")))]
        let deliveries = 0;
        for offset in 0..count {
            let i = (self.cursor + offset) % count;
            self.checkpoint(i);
            if self.entries[i].end.is_some() || stops >= self.limits.stops {
                continue;
            }
            let deadline = self.entries[i].deadline.clone();
            host.state.borrow_mut().active_scope = Some((
                self.id,
                self.local.clone(),
                deadline,
                self.entries[i].id,
            ));
            let handle = self.entries[i].running.clone();
            let mut running = handle.borrow_mut();
            #[cfg(feature = "native-io")]
            if let Some(observer) = match &running.pending {
                Some(Pending::Work(pending)) => {
                    Some(Observer(pending.association.clone()))
                }
                #[cfg(feature = "data")]
                Some(Pending::Metadata(_)) => None,
                None => None,
            } {
                if observations >= self.limits.observations
                    || deliveries >= self.limits.deliveries
                {
                    host.state.borrow_mut().active_scope = None;
                    continue;
                }
                observations += 1;
                match running.pending_answer(host, &observer) {
                    Ok(Some(result)) => {
                        running.answer(result).or_else(|e| abort(host, e))?;
                        deliveries += 1;
                    }
                    Ok(None) => {
                        host.state.borrow_mut().active_scope = None;
                        continue;
                    }
                    Err(_) => {
                        drop(running);
                        host.state.borrow_mut().active_scope = None;
                        self.entries[i].requested = Some(Cause::ScopeExit);
                        self.checkpoint(i);
                        continue;
                    }
                }
            }
            #[cfg(feature = "data")]
            {
                let metadata = match &running.pending {
                    Some(Pending::Metadata(pending)) => Some(pending.0.clone()),
                    _ => None,
                };
                if let Some(cell) = metadata {
                    if observations >= self.limits.observations
                        || deliveries >= self.limits.deliveries
                        || cell.borrow().queued.is_none()
                    {
                        host.state.borrow_mut().active_scope = None;
                        continue;
                    }
                    let reply =
                        cell.borrow_mut().queued.take().expect("queued reply");
                    observations += 1;
                    let result = running.finish_metadata(host, &reply);
                    drop(reply);
                    running.answer(result).or_else(|e| abort(host, e))?;
                    deliveries += 1;
                }
            }
            // A deferred request stays owed and undispatched: the next
            // `next_stop` reports it again without stepping.
            let stop = running.machine.next_stop(RunLimits::default()).unwrap();
            stops += 1;
            drop(running);
            self.checkpoint(i);
            if self.entries[i].end.is_some() {
                host.state.borrow_mut().active_scope = None;
                continue;
            }
            let mut running = handle.borrow_mut();
            let mut end = None;
            match stop {
                Stop::Before(node) | Stop::After(node, _) => {
                    let view = running.machine.view().expect("begun run");
                    let node = &view.tables().nodes[node];
                    self.entries[i].site = Site {
                        source: running.source.clone(),
                        namespace: node.namespace,
                        span: node.span,
                    };
                }
                Stop::Request(request) => {
                    let (route, data_request) = match &request {
                        Request::Call { declaration, .. } => {
                            let view =
                                running.machine.view().expect("begun run");
                            let tables = view.tables();
                            let declaration =
                                &tables.declarations[*declaration];
                            (
                                declaration.label.clone(),
                                tables.namespaces[declaration.namespace]
                                    == "app.data",
                            )
                        }
                        Request::File { .. } => (String::new(), false),
                    };
                    let deferred = (route.starts_with("start_")
                        && host.state.borrow().pass_attempts == Some(0))
                        || ((route == "wait" || data_request)
                            && deliveries >= self.limits.deliveries);
                    if !deferred {
                        match running.dispatch(host) {
                            #[cfg(feature = "native-io")]
                            Route::Pending(_) => {}
                            #[cfg(feature = "data")]
                            Route::Metadata(_) => {}
                            Route::Reply(result) => running
                                .answer(result.map_err(|e| format!("{e:?}")))
                                .or_else(|e| abort(host, e))?,
                            #[cfg(any(
                                feature = "native-io",
                                feature = "data"
                            ))]
                            Route::Encoded(result) => {
                                running
                                    .answer(result)
                                    .or_else(|e| abort(host, e))?;
                                deliveries += 1;
                            }
                        }
                    }
                }
                Stop::Done(result) => {
                    end = Some(match result {
                        Ok(value) => TaskEnd::Computed {
                            value,
                            site: self.entries[i].site.clone(),
                        },
                        Err(fault) => TaskEnd::Fault {
                            fault,
                            source: running.source.clone(),
                        },
                    });
                }
            }
            drop(running);
            host.state.borrow_mut().active_scope = None;
            if let Some(end) = end {
                let fault = matches!(end, TaskEnd::Fault { .. });
                self.entries[i].timing.checkpoint =
                    Some(host.state.borrow_mut().clock.now());
                self.entries[i].end = Some(end);
                if fault {
                    self.failures.push(FailureClassification::ExecutionFault {
                        task: self.entries[i].id,
                    });
                    self.stop(Cause::SiblingFailed);
                }
            }
        }
        if count > 0 {
            self.cursor = (self.cursor + 1) % count;
        }
        host.drive();
        host.state.borrow_mut().pass_attempts = None;
        Ok(())
    }
    /// Classify only this original checked task's stored Prelude `Result::Err`.
    pub fn report_err(
        &mut self,
        host: &mut Host,
        task: &Task,
    ) -> Result<ScopeStatus, Refusal> {
        self.host(host)?;
        let i = self.index(task)?;
        if self.sealed {
            return Err(Refusal::Closed);
        }
        if self.failures.iter().any(|failure| matches!(failure, FailureClassification::RecoverableErr { task: id, .. } if *id == task.id)) { return Ok(self.status()); }
        let entry = &self.entries[i];
        let Some(TaskEnd::Computed {
            value: Value::Record(record),
            site,
        }) = &entry.end
        else {
            return Err(Refusal::Type);
        };
        let Type::Meaning { index, .. } = &entry.schema else {
            return Err(Refusal::Type);
        };
        let running = entry.running.borrow();
        let view = running.machine.view().ok_or(Refusal::Type)?;
        let tables = view.tables();
        let meaning = tables.meanings.get(*index).ok_or(Refusal::Type)?;
        if Some(meaning.namespace) != tables.prelude_namespace
            || meaning.label != "Result"
            || record.meaning != *index
        {
            return Err(Refusal::Type);
        }
        let constructor = meaning
            .constructors
            .get(record.constructor)
            .ok_or(Refusal::Type)?;
        if constructor.label != "Err"
            || constructor.fields.len() != 1
            || record.fields.len() != 1
        {
            return Err(Refusal::Type);
        }
        let failure = FailureClassification::RecoverableErr {
            task: task.id,
            payload: record.fields[0].clone(),
            site: site.clone(),
        };
        drop(view);
        drop(running);
        self.failures.push(failure);
        self.stop(Cause::SiblingFailed);
        Ok(self.status())
    }
}
/// End a pass early on a refusal, releasing its per-pass Host state.
fn abort(host: &Host, error: Refusal) -> Result<(), Refusal> {
    let mut state = host.state.borrow_mut();
    state.active_scope = None;
    state.pass_attempts = None;
    Err(error)
}
impl Drop for Scope {
    fn drop(&mut self) {
        self.stop(Cause::ScopeExit);
    }
}

#[cfg(all(test, feature = "data"))]
mod metadata_tests {
    use super::*;
    use crate::data::{DataGrants, DataLimits, MetadataError, SharedRecord};
    fn setup() -> (SharedRecord, Context, Host, Scope, Task) {
        let r = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
        let mut h = Host::with_limits(Limits::default()).unwrap();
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
        let mut scope = h.scope(Limits::default()).unwrap();
        let checked = c.prepare("data.read_schema (data.request_schema (data.record \"r\")) \"counter\"").unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
            .unwrap();
        for _ in 0..100 {
            if scope.metadata_ticket(&h, &task).is_ok() {
                return (r, c, h, scope, task);
            }
            scope.drive(&mut h).unwrap();
        }
        panic!("metadata stop")
    }
    #[test]
    fn queued_metadata_requires_both_budgets_and_cancellation_wins() {
        for cause in [
            Cause::Requested,
            Cause::Deadline,
            Cause::SiblingFailed,
            Cause::ScopeExit,
        ] {
            let (r, _c, mut h, mut scope, task) = setup();
            let ticket = scope.metadata_ticket(&h, &task).unwrap();
            let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
            assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
            for (observations, deliveries) in [(0, 1), (1, 0)] {
                scope.limits.observations = observations;
                scope.limits.deliveries = deliveries;
                scope.drive(&mut h).unwrap();
                assert_eq!(r.status().unwrap().successful_reads(), 0);
                assert!(scope.entries[0].running.borrow().pending.is_some());
                assert!(h.state.borrow().active_scope.is_none());
            }
            scope.limits.observations = 1;
            scope.limits.deliveries = 1;
            if cause == Cause::Deadline {
                scope.entries[0].deadline =
                    Some(h.deadline_after(std::time::Duration::ZERO).unwrap());
            } else {
                scope.entries[0].requested = Some(cause);
            }
            scope.drive(&mut h).unwrap();
            assert!(scope.entries[0].running.borrow().pending.is_none());
            assert_eq!(
                r.status().unwrap().accounting().live(Dimension::CopyBytes),
                0
            );
            assert_eq!(r.status().unwrap().successful_reads(), 0);
            assert!(scope.metadata_ticket(&h, &task).is_err());
        }
    }
    #[test]
    fn metadata_clock_fault_abandons_queued_reply_before_delivery() {
        let (record, _context, mut host, mut scope, task) = setup();
        scope.entries[0].deadline = Some(
            host.deadline_after(std::time::Duration::from_secs(60))
                .unwrap(),
        );
        let ticket = scope.metadata_ticket(&host, &task).unwrap();
        let reply = scope.take_metadata_reply(&host, &task, &ticket).unwrap();
        assert!(scope.publish_metadata(&mut host, &task, reply).is_ok());
        host.set_clock_available(false);
        scope.drive(&mut host).unwrap();
        let ScopedProgress::Done(result) =
            scope.observe(&mut host, &task).unwrap()
        else {
            panic!("published task fault")
        };
        let TaskEnd::Fault { fault, .. } = &result.end else {
            panic!("clock fault")
        };
        assert_eq!(
            fault.reason,
            fipe::value::Reason::Host("Unavailable".into())
        );
        assert_eq!(result.publications, 1);
        assert!(scope.entries[0].running.borrow().pending.is_none());
        assert_eq!(record.status().unwrap().successful_reads(), 0);
        assert_eq!(
            record
                .status()
                .unwrap()
                .accounting()
                .live(Dimension::CopyBytes),
            0
        );
        assert!(scope.metadata_ticket(&host, &task).is_err());
        host.set_clock_available(true);
        let ScopedProgress::Done(recovered) =
            scope.observe(&mut host, &task).unwrap()
        else {
            panic!("retained task fault")
        };
        assert_eq!(recovered, result);
    }

    #[test]
    fn scope_stop_abandons_the_waiting_run() {
        let (_r, _c, mut h, mut scope, _task) = setup();
        assert!(!scope.entries[0]
            .running
            .borrow()
            .machine
            .frames()
            .is_empty());
        scope.close(&mut h).unwrap();
        // Clearing the fixture's own call is not enough: Core's run ends too.
        assert!(scope.entries[0]
            .running
            .borrow()
            .machine
            .frames()
            .is_empty());
        assert!(!scope.entries[0].running.borrow_mut().machine.abandon());
    }
    #[test]
    fn a_call_core_refuses_ends_the_pass_with_a_clear_refusal() {
        let (_r, _c, mut h, mut scope, task) = setup();
        let ticket = scope.metadata_ticket(&h, &task).unwrap();
        let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
        assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
        // The fixture still holds the call, but Core no longer owes it.
        scope.entries[0].running.borrow_mut().machine.abandon();
        assert_eq!(scope.drive(&mut h), Err(Refusal::Association));
        let state = h.state.borrow();
        assert!(state.active_scope.is_none());
        assert!(state.pass_attempts.is_none());
    }
    #[test]
    fn driving_after_an_answer_refusal_cancels_only_the_refused_task() {
        let (_r, mut c, mut h, mut scope, task) = setup();
        let checked = c.prepare("3").unwrap();
        let (sibling, _) = scope
            .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
            .unwrap();
        let ticket = scope.metadata_ticket(&h, &task).unwrap();
        let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
        assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
        scope.entries[0].running.borrow_mut().machine.abandon();
        assert_eq!(scope.drive(&mut h), Err(Refusal::Association));
        for _ in 0..100 {
            scope.drive(&mut h).unwrap();
            if scope.status().tasks == 0 {
                break;
            }
        }
        assert!(matches!(
            scope.observe(&mut h, &task).unwrap(),
            ScopedProgress::Done(TaskReport {
                end: TaskEnd::Cancelled { .. },
                publications: 1,
                ..
            })
        ));
        assert!(matches!(
            scope.observe(&mut h, &sibling).unwrap(),
            ScopedProgress::Done(TaskReport {
                end: TaskEnd::Computed {
                    value: Value::Int(3),
                    ..
                },
                ..
            })
        ));
        assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
    }
    #[test]
    fn scope_drop_and_missing_reply_have_no_implicit_publication() {
        let (r, _c, mut h, mut scope, task) = setup();
        let before = r.status().unwrap();
        for _ in 0..3 {
            scope.drive(&mut h).unwrap();
        }
        assert_eq!(r.status().unwrap(), before);
        let ticket = scope.metadata_ticket(&h, &task).unwrap();
        let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
        let history = reply.snapshot().clone();
        assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
        drop(scope);
        assert_eq!(r.status().unwrap().successful_reads(), 0);
        assert!(
            r.status().unwrap().accounting().live(Dimension::CopyBytes) > 0
        );
        drop(history);
        assert_eq!(
            r.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
    }
    #[test]
    fn metadata_task_pairing_preserves_rejected_reply() {
        let (_r, mut c, mut h, mut scope, task) = setup();
        let ticket = scope.metadata_ticket(&h, &task).unwrap();
        let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
        let checked = c.prepare("3").unwrap();
        let (other, _) = scope
            .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
            .unwrap();
        let Err(error) = scope.publish_metadata(&mut h, &other, reply) else {
            panic!("wrong task")
        };
        assert_eq!(error.error(), &MetadataError::Association);
        assert!(scope
            .publish_metadata(&mut h, &task, error.into_reply())
            .is_ok());
        for _ in 0..100 {
            scope.drive(&mut h).unwrap();
            if scope.entries[0].end.is_some() {
                break;
            }
        }
        assert!(matches!(
            scope.entries[0].end,
            Some(TaskEnd::Computed {
                value: Value::Int(2),
                ..
            })
        ));
    }
}
