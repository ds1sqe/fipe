//! One flat application scope over the checked Machine and Work routing.
use super::context::refusal;
use super::interface::{Class, Machine, Op, TimeOp};
use super::routing::{Route, Running};
use super::{
    Accounting, Cause, Charge, Checked, Context, Deadline, Dimension, Duration,
    Fault, Host, Ledger, Limits, OperationOptions, Rc, RefCell, Refusal,
    ResourceDomain, Site, State, Timing, Value,
};
use crate::io::{Budget, Caller, Kind};
use fipe_base::meter::RunLimits;
use fipe_embed::embed::{run::Stop, Request};
use fipe_hir::hir::Type;
use std::cell::RefMut;
#[cfg(feature = "native-io")]
mod native_io;
use super::Observer;
#[cfg(feature = "data")]
mod data;
#[cfg(all(test, feature = "native-io"))]
mod timer_pass_tests;
#[cfg(feature = "data")]
use super::routing::Pending;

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
    /// Published task Faults and explicitly reported Computed Prelude Errs, once per task.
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

struct Pass {
    stops: usize,
    observations: usize,
    deliveries: usize,
}

/// Owner-thread scope; native ownership remains retained by Work/Retirement after wrapper loss.
pub struct Scope {
    state: Rc<RefCell<State>>,
    issuer: ResourceDomain,
    id: u64,
    generation: u64,
    /// The caller-local Book, and whether this scope still starts work.
    pub(crate) caller: Rc<Caller>,
    limits: Limits,
    entries: Vec<Entry>,
    failures: Vec<FailureClassification>,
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
            caller: Caller::new(local),
            limits,
            entries: vec![],
            failures: vec![],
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
        Ledger::accounting(&self.caller.local)
    }
    /// Acquire this scope's io budget over the Host's global Book and this
    /// scope's Book. A closed or reset scope is `Closed`.
    pub fn budget(&self) -> Result<Budget, Kind> {
        let state = self.state.borrow();
        if !state.alive || state.generation != self.generation {
            return Err(Kind::Closed);
        }
        Budget::acquire(
            &state.domain,
            state.generation,
            state.budget.as_ref(),
            Some(&self.caller),
        )
    }
    pub fn execute(
        &mut self,
        context: &mut Context,
        host: &mut Host,
        checked: &Checked,
        input: Option<Value>,
        options: OperationOptions,
    ) -> Result<(Task, ScopedProgress), Refusal> {
        let (identity, id, charge, timing) =
            self.admit_task(context, host, checked, input.as_ref(), options)?;
        let (machine, site, schema) =
            self.begin_task(context, checked, input)?;
        let running = Rc::new(RefCell::new(Running {
            machine,
            code: checked.code.clone(),
            source: checked.source.clone(),
            context: identity.clone(),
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
            deadline: timing.deadline.clone(),
            timing,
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

    // Keep the admission order together across the optional operation facets.
    fn admit_task(
        &self,
        context: &Context,
        host: &Host,
        checked: &Checked,
        input: Option<&Value>,
        options: OperationOptions,
    ) -> Result<(ResourceDomain, u64, Charge, Timing), Refusal> {
        self.host(host)?;
        let identity = context.shared.borrow().identity.clone();
        if identity != checked.context {
            return Err(Refusal::Context);
        }
        let state = self.state.borrow();
        if state.context.as_ref().is_some_and(|c| c != &identity)
            || state.generation != self.generation
        {
            return Err(Refusal::Context);
        }
        if let Some(input) = input {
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
        if !self.caller.is_open() {
            return Err(Refusal::Closed);
        }
        let id = (self.entries.len() as u64)
            .checked_add(1)
            .ok_or(Refusal::Exhausted)?;
        let charge = Charge::reserve(
            state.budget.as_ref().unwrap(),
            Some(&self.caller.local),
            &[(Dimension::Tasks, 1)],
        )?;
        drop(state);
        Ok((
            identity,
            id,
            charge,
            Timing {
                admitted,
                deadline,
                checkpoint: None,
            },
        ))
    }

    fn begin_task(
        &self,
        context: &Context,
        checked: &Checked,
        input: Option<Value>,
    ) -> Result<(Machine, Site, Type), Refusal> {
        let mut machine =
            Machine::new(context.offers.clone(), Some(self.limits.fuel));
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
        Ok((machine, site, schema))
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
    #[deny(clippy::wildcard_enum_match_arm)]
    fn checkpoint(&mut self, i: usize) {
        let entry = &mut self.entries[i];
        if entry.end.is_some() {
            return;
        }
        let mut end = entry.requested.map(|cause| match cause {
            Cause::Deadline => TaskEnd::TimedOut {
                site: entry.site.clone(),
            },
            Cause::Requested
            | Cause::SiblingFailed
            | Cause::ScopeExit
            | Cause::ClockFault(_) => TaskEnd::Cancelled {
                site: entry.site.clone(),
            },
        });
        if end.is_none() {
            end = entry.running.borrow().pending_operation().and_then(|id| {
                let state = self.state.borrow();
                let work =
                    &state.operations.works[state.operation_index(id)?];
                if work.scope != Some(self.id) || work.task != Some(entry.id) {
                    return None;
                }
                let Some(super::Terminal::ClockFault(error)) =
                    work.status.terminal
                else {
                    return None;
                };
                let site = &work.status.start;
                Some(TaskEnd::Fault {
                    fault: site.clock_fault(error),
                    source: site.source.clone(),
                })
            });
        }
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
        let mut running = entry.running.borrow_mut();
        running.abandon_timer(entry.requested.unwrap_or(Cause::ScopeExit));
        running.pending = None;
        running.call = None;
        running.machine.abandon();
        drop(running);
        self.publish_task(i, end);
    }

    fn publish_task(&mut self, i: usize, end: TaskEnd) {
        let entry = &mut self.entries[i];
        // Both callers checkpoint first; publication precedes sibling cancellation.
        assert!(entry.end.is_none(), "task outcome already published");
        let fault = matches!(end, TaskEnd::Fault { .. });
        entry.timing.checkpoint = Some(self.state.borrow_mut().clock.now());
        entry.end = Some(end);
        if fault {
            self.failures
                .push(FailureClassification::ExecutionFault { task: entry.id });
            self.stop(Cause::SiblingFailed);
        }
    }

    fn stop(&mut self, cause: Cause) {
        self.caller.close();
        for i in 0..self.entries.len() {
            if self.entries[i].requested.is_none() {
                self.entries[i].requested = Some(cause);
            }
            self.checkpoint(i);
        }
        let mut state = self.state.borrow_mut();
        for i in 0..state.operations.works.len() {
            if state.operations.works[i].scope == Some(self.id) {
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
        let state = self.state.borrow();
        for i in 0..state.operations.works.len() {
            if state.operations.works[i].scope == Some(self.id) {
                state.request_stop(i, Cause::Requested);
            }
        }
        state.clock.native.wake();
        drop(state);
        self.caller.close();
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
        let physical = self.state.borrow().scope_physical(self.id);
        ScopeStatus {
            closed: !self.caller.is_open(),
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
    /// Park after a pass has no runnable tasks, including this Scope's earliest
    /// Standard task deadline in the Host's event wait.
    pub fn wait_for_event(
        &self,
        host: &Host,
        timeout: Option<Duration>,
    ) -> Result<(), Refusal> {
        self.host(host)?;
        let timeout = {
            let state = self.state.borrow();
            self.entries
                .iter()
                .filter(|entry| entry.end.is_none())
                .filter_map(|entry| entry.deadline.as_ref())
                .filter_map(|due| state.clock.park_timeout(due))
                .chain(timeout)
                .min()
        };
        host.wait_for_event(timeout);
        Ok(())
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
    pub fn drive(&mut self, host: &mut Host) -> Result<(), Refusal> {
        self.host(host)?;
        host.state.borrow_mut().begin_pass(self.limits.attempts);
        let count = self.entries.len();
        let mut pass = Pass {
            stops: 0,
            observations: 0,
            deliveries: 0,
        };
        for offset in 0..count {
            let i = (self.cursor + offset) % count;
            self.drive_task(host, i, &mut pass)?;
        }
        if count > 0 {
            self.cursor = (self.cursor + 1) % count;
        }
        host.drive();
        host.state.borrow_mut().pass_attempts = None;
        Ok(())
    }

    fn drive_task(
        &mut self,
        host: &Host,
        i: usize,
        pass: &mut Pass,
    ) -> Result<(), Refusal> {
        self.checkpoint(i);
        if self.entries[i].end.is_some() || pass.stops >= self.limits.stops {
            return Ok(());
        }
        let deadline = self.entries[i].deadline.clone();
        host.state.borrow_mut().active_scope = Some((
            self.id,
            self.caller.local.clone(),
            deadline,
            self.entries[i].id,
        ));
        let handle = self.entries[i].running.clone();
        let running = handle.borrow_mut();
        let Some(running) = self.deliver_pending(host, i, running, pass)?
        else {
            return Ok(());
        };
        #[cfg(feature = "data")]
        let Some(running) = self.deliver_metadata(host, running, pass)?
        else {
            return Ok(());
        };
        let mut running = running;
        // A deferred request stays owed and undispatched: the next
        // `next_stop` reports it again without stepping.
        let stop = running.machine.next_stop(RunLimits::default()).unwrap();
        pass.stops += 1;
        drop(running);
        self.checkpoint(i);
        if self.entries[i].end.is_some() {
            host.state.borrow_mut().active_scope = None;
            // The time ended during this step and the machine is abandoned,
            // so nothing else may hold the value of the stop.
            stop.release();
            return Ok(());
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
                self.dispatch_request(host, &mut running, request, pass)?;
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
            self.publish_task(i, end);
        }
        Ok(())
    }

    fn deliver_pending<'a>(
        &mut self,
        host: &Host,
        i: usize,
        mut running: RefMut<'a, Running>,
        pass: &mut Pass,
    ) -> Result<Option<RefMut<'a, Running>>, Refusal> {
        if let Some(observer) = running
            .pending_association()
            .map(|association| Observer(association.clone()))
        {
            if pass.observations >= self.limits.observations
                || pass.deliveries >= self.limits.deliveries
            {
                host.state.borrow_mut().active_scope = None;
                return Ok(None);
            }
            pass.observations += 1;
            match running.pending_answer(host, &observer) {
                Ok(Some(result)) => {
                    running.answer(result).or_else(|e| abort(host, e))?;
                    pass.deliveries += 1;
                }
                Ok(None) => {
                    host.state.borrow_mut().active_scope = None;
                    return Ok(None);
                }
                Err(_) => {
                    drop(running);
                    host.state.borrow_mut().active_scope = None;
                    self.entries[i].requested = Some(Cause::ScopeExit);
                    self.checkpoint(i);
                    return Ok(None);
                }
            }
        }
        Ok(Some(running))
    }

    #[cfg(feature = "data")]
    fn deliver_metadata<'a>(
        &self,
        host: &Host,
        mut running: RefMut<'a, Running>,
        pass: &mut Pass,
    ) -> Result<Option<RefMut<'a, Running>>, Refusal> {
        let metadata = match &running.pending {
            Some(Pending::Metadata(pending)) => Some(pending.0.clone()),
            _ => None,
        };
        if let Some(cell) = metadata {
            if pass.observations >= self.limits.observations
                || pass.deliveries >= self.limits.deliveries
                || cell.borrow().queued.is_none()
            {
                host.state.borrow_mut().active_scope = None;
                return Ok(None);
            }
            let reply = cell.borrow_mut().queued.take().expect("queued reply");
            pass.observations += 1;
            let result = running.finish_metadata(host, &reply);
            drop(reply);
            running.answer(result).or_else(|e| abort(host, e))?;
            pass.deliveries += 1;
        }
        Ok(Some(running))
    }

    fn request_class(running: &Running, request: &Request) -> Class {
        match request {
            Request::Call {
                declaration,
                arguments,
                ..
            } => {
                let view = running.machine.view().expect("begun run");
                let tables = view.tables();
                let declaration = &tables.declarations[*declaration];
                Op::lookup(
                    &tables.namespaces[declaration.namespace],
                    &declaration.label,
                )
                .map_or(Class::Inline, |op| {
                    if op == Op::Time(TimeOp::Sleep)
                        && arguments.as_slice() == [Value::Int(0)]
                    {
                        Class::Delivery
                    } else {
                        op.class()
                    }
                })
            }
            Request::File { .. } => Class::Inline,
        }
    }

    fn dispatch_request(
        &self,
        host: &Host,
        running: &mut Running,
        request: Request,
        pass: &mut Pass,
    ) -> Result<(), Refusal> {
        let class = Self::request_class(running, &request);
        let deferred = (class == Class::Attempt
            && host.state.borrow().pass_attempts == Some(0))
            || (class == Class::Delivery
                && pass.deliveries >= self.limits.deliveries);
        if !deferred {
            let route = running
                .dispatch(host, request)
                .or_else(|e| abort(host, e))?;
            match route {
                Route::Pending(_) => {}
                #[cfg(feature = "data")]
                Route::Metadata(_) => {}
                Route::Reply(result) => running
                    .answer(result.map_err(Refusal::label))
                    .or_else(|e| abort(host, e))?,
                Route::Encoded(result) => {
                    running.answer(result).or_else(|e| abort(host, e))?;
                    if class != Class::Attempt {
                        pass.deliveries += 1;
                    }
                }
            }
        }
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
fn abort<T>(host: &Host, error: Refusal) -> Result<T, Refusal> {
    let mut state = host.state.borrow_mut();
    state.active_scope = None;
    state.pass_attempts = None;
    Err(error)
}
impl Drop for Scope {
    fn drop(&mut self) {
        self.stop(Cause::ScopeExit);
        // A plain drop of these values could need a deep stack.
        for entry in self.entries.drain(..) {
            if let Some(TaskEnd::Computed { value, .. }) = entry.end {
                value.release();
            }
        }
        for failure in self.failures.drain(..) {
            if let FailureClassification::RecoverableErr { payload, .. } =
                failure
            {
                payload.release();
            }
        }
    }
}

#[cfg(all(test, feature = "data"))]
mod metadata_tests;

#[cfg(all(test, feature = "native-io"))]
mod producer_fault_tests;
