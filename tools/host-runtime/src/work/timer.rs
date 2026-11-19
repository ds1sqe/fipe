//! Timer admission, original-call delivery and native job ownership.
use super::{
    operations::{Completion, Job, WorkKind},
    routing::{Association, Pending},
    time::TimeReply,
    Call, Cancel, Cause, Charge, Dimension, Drive, Executable, Execution, Host,
    Observer, Rc, RefCell, Refusal, Request, Retirement, Route, Running, State,
    Terminal, Timing, Value, Weak, WorkOutcome,
};
use crate::time::{Error, Failure, TimerWait};
use std::{thread, time::Duration};

pub(super) struct TimerPending {
    pub(super) association: Association,
    host: Weak<RefCell<State>>,
}

pub(super) struct Timer {
    association: Association,
    schema: TimeReply,
    _request: Request,
    _code: Executable,
    abandoned: bool,
}

pub(super) struct TimerJob {
    wait: TimerWait,
    worker: Option<thread::JoinHandle<Result<(), Error>>>,
}

impl TimerJob {
    fn start(wait: TimerWait) -> Result<Self, Error> {
        let native = wait.clone();
        #[cfg(test)]
        wait.record_spawn();
        let worker = thread::Builder::new()
            .spawn(move || native.run())
            .map_err(|_| Error::Provider)?;
        Ok(Self {
            wait,
            worker: Some(worker),
        })
    }

    pub(super) fn stop(&self) {
        self.wait.stop();
    }

    pub(super) fn is_finished(&self) -> bool {
        self.wait.completed()
            && self
                .worker
                .as_ref()
                .is_some_and(thread::JoinHandle::is_finished)
    }

    pub(super) fn can_wake(&self) -> bool {
        self.wait.can_wake()
    }

    pub(super) fn needs_recheck(&self) -> bool {
        self.wait.completed()
    }

    pub(super) fn finish(mut self) -> Result<(), Error> {
        let result = self
            .worker
            .take()
            .expect("retained timer worker")
            .join()
            .unwrap_or(Err(Error::Provider));
        #[cfg(test)]
        self.wait.record_join();
        result
    }
}

impl Drop for TimerJob {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            // Last owner gone without a Retirement. Normal drives join only finished workers.
            self.stop();
            let _ = worker.join();
        }
    }
}

impl Host {
    /// Make the timer service available or unavailable independently of observation.
    pub fn set_timer_available(&self, available: bool) {
        self.state
            .borrow()
            .clock
            .native
            .set_timer_available(available);
    }

    /// Park after a drive when the caller has no runnable work. Clock changes,
    /// stop requests and timer completions are coalesced until the next park.
    /// A stopped custom-clock timer returns control to its owner so the
    /// embedding can supply new ticks. Standard deadlines and signalled timer
    /// workers can shorten `timeout`. The caller drives native I/O readiness.
    pub fn wait_for_event(&self, timeout: Option<Duration>) {
        self.retirement().wait_for_event(timeout);
    }
}

impl Retirement {
    /// Park for engine notifications while retaining the cleanup owner.
    pub fn wait_for_event(&self, timeout: Option<Duration>) {
        let (clock, timeout) = {
            let state = self.0.borrow();
            let can_wake = state.any_timer(TimerJob::can_wake);
            if state.clock.is_custom() && !can_wake {
                return;
            }
            let timeout = state.park_timeout(timeout);
            if timeout.is_none() && !can_wake {
                return;
            }
            (state.clock.native.clone(), timeout)
        };
        clock.park(timeout);
    }
}

impl Execution {
    /// Get the common cancellation control for the exact pending timer.
    pub fn timer_cancel(
        &self,
        host: &Host,
        observer: &Observer,
    ) -> Result<Cancel, Refusal> {
        let running = self.0.borrow();
        let Some(Pending::Timer(pending)) = &running.pending else {
            return Err(Refusal::Association);
        };
        if pending.association != observer.0
            || !pending.host.ptr_eq(&Rc::downgrade(&host.state))
        {
            return Err(Refusal::Association);
        }
        let state = host.state.borrow();
        let i = state
            .operation_index(observer.0.work)
            .ok_or(Refusal::Association)?;
        Ok(Cancel {
            state: host.state.clone(),
            control: state.operations.works[i].control.clone(),
        })
    }
}

impl Drop for Execution {
    fn drop(&mut self) {
        self.0.borrow().abandon_timer(Cause::ScopeExit);
    }
}

impl Running {
    pub(super) fn route_sleep(
        &mut self,
        host: &Host,
        call: &Call,
        request: Request,
    ) -> Route {
        let Some(schema) = &call.time_reply else {
            return Route::Encoded(Err("InvalidTimeSchema".into()));
        };
        let nanos = match call.arguments.as_slice() {
            [Value::Int(value)] => u64::try_from(*value).ok(),
            [Value::Big(value)] if !value.negative => value.magnitude.to_u64(),
            _ => None,
        };
        let Some(nanos) = nanos else {
            return Route::Encoded(Err("MalformedDuration".into()));
        };
        let mut state = host.state.borrow_mut();
        if let Err(error) = state.clock.access(
            state.time_grants.timer,
            state.clock.native.timer_available(),
        ) {
            return Route::Encoded(schema.encode(Err(error.into())));
        }
        let deadline = state.active_scope.as_ref().and_then(|s| s.2.clone());
        if let Some(deadline) = &deadline {
            match state.clock.is_due(deadline) {
                Ok(false) => {}
                Ok(true) => return Route::Encoded(Err("TimedOut".into())),
                Err(error) => return Route::Encoded(Err(format!("{error:?}"))),
            }
        }
        if nanos == 0 {
            return Route::Encoded(schema.encode(Ok(Value::Unit)));
        }
        let (admitted, due) = match state.clock.due_after(nanos) {
            Ok(due) => due,
            Err(error) => {
                return Route::Encoded(schema.encode(Err(error.into())))
            }
        };
        let id = match state.next_operation() {
            Ok(id) => id,
            Err(error) => return Route::Reply(Err(error)),
        };
        let charge = match state
            .budget
            .as_ref()
            .map(|global| {
                Charge::reserve(
                    global,
                    state.active_scope.as_ref().map(|s| &s.1),
                    &[(Dimension::PhysicalJobs, 1)],
                )
            })
            .transpose()
        {
            Ok(charge) => charge,
            Err(error) => return Route::Reply(Err(error.into())),
        };
        let association = Association {
            execution: self.execution.clone(),
            context: self.context.clone(),
            host: state.domain.clone(),
            generation: state.generation,
            call: self.call.clone().expect("dispatched sleep"),
            work: id,
        };
        state.enter_operation(
            id,
            self.site(call),
            WorkKind::Timer(Box::new(Timer {
                association: association.clone(),
                schema: schema.clone(),
                _request: request,
                _code: self.code.clone(),
                abandoned: false,
            })),
            Timing {
                admitted: Ok(admitted),
                deadline,
                checkpoint: None,
            },
        );
        let wait = state.clock.timer_wait(&due);
        let job = match TimerJob::start(wait.clone()) {
            Ok(job) => job,
            Err(error) => {
                state.operations.works.pop();
                return Route::Encoded(schema.encode(Err(error.into())));
            }
        };
        if let Some(left) = &mut state.pass_attempts {
            *left -= 1;
        }
        state.operations.next = id;
        let work = state.operations.works.last_mut().expect("admitted timer");
        work.control.borrow_mut().timer_wait = Some(wait);
        work.charge = charge;
        work.job = Some(Job::Timer(job));
        work.set_physical(true);
        self.pending = Some(Pending::Timer(TimerPending {
            association: association.clone(),
            host: Rc::downgrade(&host.state),
        }));
        Route::Pending(Observer(association))
    }

    pub(super) fn pending_timer_answer(
        &mut self,
        state: &mut State,
        i: usize,
        observer: &Observer,
    ) -> Result<Option<Result<Value, String>>, Refusal> {
        let work = &state.operations.works[i];
        let timer = work.kind.timer().ok_or(Refusal::Association)?;
        if timer.association != observer.0 || timer.abandoned {
            return Err(Refusal::Association);
        }
        let result = match work.status.terminal {
            None => return Ok(None),
            Some(Terminal::Timer(result)) => timer
                .schema
                .encode(result.map(|()| Value::Unit).map_err(Failure::from)),
            Some(Terminal::TimedOut) => Err("TimedOut".into()),
            Some(Terminal::Cancelled) => Err("Cancelled".into()),
            Some(Terminal::ClockFault(error)) => Err(format!("{error:?}")),
            _ => return Err(Refusal::Association),
        };
        self.pending = None;
        let work = &mut state.operations.works[i];
        work.status.deliveries += 1;
        if work.job.is_none() {
            state.remove_operation(i);
        } else {
            work.kind.timer_mut().expect("validated timer").abandoned = true;
        }
        Ok(Some(result))
    }

    pub(super) fn abandon_timer(&self, cause: Cause) {
        let Some(Pending::Timer(pending)) = &self.pending else {
            return;
        };
        let Some(host) = pending.host.upgrade() else {
            return;
        };
        let mut state = host.borrow_mut();
        if state.generation != pending.association.generation {
            return;
        }
        let Some(i) = state.operation_index(pending.association.work) else {
            return;
        };
        let Some(timer) = state.operations.works[i].kind.timer_mut() else {
            return;
        };
        timer.abandoned = true;
        state.request_stop(i, cause);
        state.checkpoint(i);
        if state.operations.works[i].job.is_none() {
            state.remove_operation(i);
        }
    }
}

impl State {
    pub(super) fn drive_timer(&mut self, i: usize, report: &mut Drive) {
        if matches!(&self.operations.works[i].job, Some(Job::Timer(job)) if job.is_finished())
        {
            let Some(Job::Timer(job)) = self.operations.works[i].job.take()
            else {
                unreachable!("finished timer")
            };
            self.publish_completion(i, Completion::Timer(job.finish()));
            report.retired += 1;
            report.published += usize::from(matches!(
                self.operations.works[i].status.terminal,
                Some(Terminal::Timer(_))
            ));
        }
    }

    pub(super) fn publish_timer(
        &mut self,
        i: usize,
        result: Result<(), Error>,
    ) {
        self.checkpoint(i);
        let work = &mut self.operations.works[i];
        if work.status.terminal.is_none() {
            let result = work
                .control
                .borrow()
                .timer_wait
                .as_ref()
                .expect("timer wait retained through join")
                .access()
                .and(result);
            work.status.terminal = Some(Terminal::Timer(result));
            work.status.publications += 1;
            let mut control = work.control.borrow_mut();
            control.outcome = Some(WorkOutcome::Timer(result));
            control.timing.checkpoint = Some(self.clock.now());
        }
        work.set_physical(false);
        work.control.borrow_mut().timer_wait = None;
        drop(work.charge.take());
    }

    pub(super) fn reclaim_timers(&mut self) {
        for i in (0..self.operations.works.len()).rev() {
            let work = &self.operations.works[i];
            if work.job.is_none()
                && matches!(&work.kind, WorkKind::Timer(timer) if timer.abandoned)
            {
                self.remove_operation(i);
            }
        }
    }
}

#[cfg(test)]
mod tests;
