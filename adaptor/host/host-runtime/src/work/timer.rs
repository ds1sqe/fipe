//! Timer admission and native job ownership.
use super::{
    operations::{Completion, Job, WorkKind},
    Cause, Charge, Deadline, Dimension, Drive, Host, Rc, RefCell, Refusal,
    Retirement, Site, State, Terminal, Timing, Weak, WorkOutcome,
};
use crate::time::{Error, Failure, TimerWait};
use std::{thread, time::Duration};

/// How soon a driver rechecks a timer whose worker has not been joined.
pub(super) const RECHECK: Duration = Duration::from_millis(1);

pub(super) struct Timer {
    // The engine holds an erased value because it cannot name the runner's
    // types. The runner fills and reads it.
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) owner: Option<Box<dyn core::any::Any>>,
    pub(super) abandoned: bool,
}

/// Why a timer was not admitted: a time error the reply carries, or an
/// engine refusal.
pub(super) enum Admit {
    Time(Error),
    Refused(#[cfg_attr(not(feature = "runner"), expect(dead_code))] Refusal),
}

/// A sleep the engine runs for a call another machine owes, from
/// [`Host::start_sleep`]. Dropping it abandons the timer: the worker is
/// told to stop and the engine joins it on a later drive (D29).
pub struct Sleep {
    work: u64,
    generation: u64,
    host: Weak<RefCell<State>>,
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

    const fn due(&self) -> u64 {
        self.wait.due()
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

    /// Start a sleep of `nanos` for a call another machine owes, under
    /// this Host's timer grant, clock and `PhysicalJobs` budget. The
    /// caller drives this Host and reads [`Sleep::outcome`]. Errors
    /// precede any job: the grant and clock gates, then an
    /// unrepresentable due; an engine with no free operation slot or
    /// budget is `Unavailable`, and so is a worker that cannot spawn.
    ///
    /// # Errors
    /// The time [`Failure`] the owed call's reply carries.
    pub fn start_sleep(
        &self,
        nanos: u64,
        site: Site,
    ) -> Result<Sleep, Failure> {
        let mut state = self.state.borrow_mut();
        state.timer_access()?;
        let work = state.admit_timer(nanos, site, None, |_| None).map_err(
            |error| match error {
                Admit::Time(error) => error,
                Admit::Refused(_) => Error::Unavailable,
            },
        )?;
        Ok(Sleep {
            work,
            generation: state.generation,
            host: Rc::downgrade(&self.state),
        })
    }

    /// How long a driver waiting on its own event source may park: the
    /// earliest due of a live deadline or timer, or 1 ms while a timer
    /// is past its due or its signalled worker is not yet joined, so a
    /// polling driver never spins. `None` when nothing owned is due, or
    /// the clock is custom.
    #[must_use]
    pub fn park_timeout(&self) -> Option<Duration> {
        let state = self.state.borrow();
        let timers = state.operations.works.iter().filter_map(|work| {
            match &work.job {
                // Past due, the worker has yet to publish: recheck.
                Some(Job::Timer(job)) => state
                    .clock
                    .park_after(job.due())
                    .map(|wait| if wait.is_zero() { RECHECK } else { wait }),
                _ => None,
            }
        });
        timers.chain(state.park_timeout(None)).min()
    }
}

impl Sleep {
    /// The sleep's result once its worker has published and been
    /// joined by a drive; reading it removes the operation, so a later
    /// read is `None`. A sleep a `Context::reset` or the Host's drop
    /// abandoned never has one.
    #[must_use]
    pub fn outcome(&self) -> Option<Result<(), Error>> {
        let host = self.host.upgrade()?;
        let mut state = host.borrow_mut();
        if state.generation != self.generation {
            return None;
        }
        let i = state.operation_index(self.work)?;
        let work = &state.operations.works[i];
        let Some(Terminal::Timer(result)) = work.status.terminal else {
            return None;
        };
        if work.job.is_some() {
            return None;
        }
        state.remove_operation(i);
        Some(result)
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        if let Some(host) = self.host.upgrade() {
            host.borrow_mut().abandon_timer(
                self.generation,
                self.work,
                Cause::ScopeExit,
            );
        }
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

impl State {
    pub(super) fn timer_access(&self) -> Result<(), Error> {
        self.clock
            .access(self.time_grants.timer, self.clock.native.timer_available())
    }

    /// Admit a positive sleep after its access check: the due, an
    /// operation slot, the `PhysicalJobs` charge, then the worker. Each
    /// refusal leaves no operation behind. Returns the operation id.
    pub(super) fn admit_timer(
        &mut self,
        nanos: u64,
        site: Site,
        deadline: Option<Deadline>,
        owner: impl FnOnce(u64) -> Option<Box<dyn core::any::Any>>,
    ) -> Result<u64, Admit> {
        let (admitted, due) =
            self.clock.due_after(nanos).map_err(Admit::Time)?;
        let id = self.next_operation().map_err(Admit::Refused)?;
        let charge = self
            .budget
            .as_ref()
            .map(|global| {
                Charge::reserve(
                    global,
                    self.active_scope.as_ref().map(|s| &s.1),
                    &[(Dimension::PhysicalJobs, 1)],
                )
            })
            .transpose()
            .map_err(|error| Admit::Refused(error.into()))?;
        self.enter_operation(
            id,
            site,
            WorkKind::Timer(Box::new(Timer {
                owner: owner(id),
                abandoned: false,
            })),
            Timing {
                admitted: Ok(admitted),
                deadline,
                checkpoint: None,
            },
        );
        let wait = self.clock.timer_wait(&due);
        let job = match TimerJob::start(wait.clone()) {
            Ok(job) => job,
            Err(error) => {
                self.operations.works.pop();
                return Err(Admit::Time(error));
            }
        };
        if let Some(left) = &mut self.pass_attempts {
            *left -= 1;
        }
        self.operations.next = id;
        let work = self.operations.works.last_mut().expect("admitted timer");
        work.control.borrow_mut().timer_wait = Some(wait);
        work.charge = charge;
        work.job = Some(Job::Timer(job));
        work.set_physical(true);
        Ok(id)
    }

    /// Abandon the timer `work` of `generation`, if it is still owned:
    /// the worker is told to stop and a drive joins it.
    pub(super) fn abandon_timer(
        &mut self,
        generation: u64,
        work: u64,
        cause: Cause,
    ) {
        if self.generation != generation {
            return;
        }
        let Some(i) = self.operation_index(work) else {
            return;
        };
        let Some(timer) = self.operations.works[i].kind.timer_mut() else {
            return;
        };
        timer.abandoned = true;
        self.request_stop(i, cause);
        self.checkpoint(i);
        if self.operations.works[i].job.is_none() {
            self.remove_operation(i);
        }
    }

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
#[cfg(feature = "runner")]
mod tests;
