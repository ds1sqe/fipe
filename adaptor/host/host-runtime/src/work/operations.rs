//! Common operation entries, cancellation checkpoints and retirement debt.
#[cfg(feature = "native-io")]
use super::native_io::{
    NativeDebt, NativeJob, NativeState, PhysicalRead, ReadWork,
};
use super::timer::{Timer, TimerJob, RECHECK};
use super::{
    CancelStatus, Cause, Charge, Drive, Rc, RefCell, Refusal, Site, State,
    Status, Terminal, Timing, WorkOutcome,
};
use crate::time::{Error, TimerWait};

pub(super) const LIMIT: usize = 4;

pub(super) struct Control {
    pub(super) status: CancelStatus,
    pub(super) timing: Timing,
    pub(super) outcome: Option<WorkOutcome>,
    pub(super) timer_wait: Option<TimerWait>,
    #[cfg(feature = "native-io")]
    pub(super) physical: Option<Rc<PhysicalRead>>,
}
impl Control {
    pub(super) fn request_stop(&mut self, cause: Cause) {
        if self.outcome.is_none() && self.status.requested.is_none() {
            self.status.requested = Some(cause);
            if let Some(timer) = &self.timer_wait {
                timer.stop();
            }
        }
    }
}

pub(super) enum WorkKind {
    Timer(Box<Timer>),
    #[cfg(feature = "native-io")]
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    Read(ReadWork),
}
#[cfg(feature = "native-io")]
impl WorkKind {
    pub(super) const fn read(&self) -> Option<&ReadWork> {
        match self {
            Self::Read(read) => Some(read),
            Self::Timer(_) => None,
        }
    }
}

impl WorkKind {
    #[cfg_attr(not(feature = "native-io"), allow(clippy::unnecessary_wraps))]
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn timer(&self) -> Option<&Timer> {
        match self {
            Self::Timer(timer) => Some(timer.as_ref()),
            #[cfg(feature = "native-io")]
            Self::Read(_) => None,
        }
    }
    #[cfg_attr(not(feature = "native-io"), allow(clippy::unnecessary_wraps))]
    pub(super) fn timer_mut(&mut self) -> Option<&mut Timer> {
        match self {
            Self::Timer(timer) => Some(timer),
            #[cfg(feature = "native-io")]
            Self::Read(_) => None,
        }
    }
}
pub(super) enum Job {
    Timer(TimerJob),
    #[cfg(feature = "native-io")]
    Read(NativeJob),
}
pub(super) struct Work {
    pub(super) status: Status,
    pub(super) kind: WorkKind,
    pub(super) job: Option<Job>,
    pub(super) control: Rc<RefCell<Control>>,
    pub(super) scope: Option<u64>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) task: Option<u64>,
    pub(super) charge: Option<Charge>,
}
impl Work {
    pub(super) fn set_physical(&mut self, physical: bool) {
        self.status.physical = physical;
        self.control.borrow_mut().status.physical = physical;
    }

    fn abandon(
        mut self,
        #[cfg(feature = "native-io")] native: &NativeState,
    ) -> (Status, Option<Debt>) {
        if self.status.terminal.is_none() {
            self.status.terminal = Some(Terminal::Abandoned);
        }
        let (job, physical) = match self.kind {
            #[cfg(feature = "native-io")]
            WorkKind::Read(read) => {
                let (job, file) =
                    native.abandon_read(read.endpoint, self.job.take());
                (job.map(DebtJob::Read), file && self.status.physical)
            }
            WorkKind::Timer(original) => match self.job.take() {
                Some(Job::Timer(job)) => {
                    job.stop();
                    (
                        Some(DebtJob::Timer {
                            job,
                            _original: original,
                        }),
                        true,
                    )
                }
                _ => (None, false),
            },
        };
        let debt = job.map(|job| Debt {
            status: self.status.clone(),
            job,
            control: self.control.clone(),
            charge: self.charge.take(),
            scope: self.scope,
        });
        self.status.physical = physical;
        self.control.borrow_mut().status.physical = physical;
        (self.status, debt)
    }
}

#[cfg_attr(not(feature = "native-io"), derive(Clone, Copy))]
pub(super) enum Completion {
    #[cfg(feature = "native-io")]
    Read(Result<Vec<u8>, std::io::ErrorKind>),
    Timer(Result<(), Error>),
}

pub(super) enum DebtJob {
    #[cfg(feature = "native-io")]
    Read(NativeDebt),
    Timer {
        job: TimerJob,
        _original: Box<Timer>,
    },
}
impl DebtJob {
    fn is_finished(&self) -> bool {
        match self {
            #[cfg(feature = "native-io")]
            Self::Read(read) => read.job.is_finished(),
            Self::Timer { job, .. } => job.is_finished(),
        }
    }
}

pub(super) struct Debt {
    pub(super) status: Status,
    pub(super) job: DebtJob,
    pub(super) control: Rc<RefCell<Control>>,
    pub(super) charge: Option<Charge>,
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) scope: Option<u64>,
}
impl Debt {
    fn retire(
        self,
        #[cfg(feature = "native-io")] budgeted: bool,
        #[cfg(feature = "native-io")] report: &mut Drive,
    ) {
        let Self {
            #[cfg(feature = "native-io")]
            status,
            job,
            control,
            charge,
            ..
        } = self;
        match job {
            #[cfg(feature = "native-io")]
            DebtJob::Read(read) => read.retire(
                Status {
                    physical: false,
                    ..status
                },
                &control,
                charge,
                budgeted,
                report,
            ),
            DebtJob::Timer { job, _original } => {
                let _ = job.finish();
                let mut control = control.borrow_mut();
                control.status.physical = false;
                control.timer_wait = None;
                drop(charge);
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Operations {
    pub(super) works: Vec<Work>,
    pub(super) debt: Vec<Debt>,
    pub(super) next: u64,
    pub(super) pass_started: [bool; LIMIT],
    cursor: usize,
}
impl State {
    pub(super) fn operation_index(&self, id: u64) -> Option<usize> {
        self.operations
            .works
            .iter()
            .position(|work| work.status.id == id)
    }

    pub(super) fn remove_operation(&mut self, i: usize) {
        self.operations.works.remove(i);
        if i < self.operations.cursor {
            self.operations.cursor -= 1;
        }
        let flags = &mut self.operations.pass_started;
        flags.copy_within(i + 1..LIMIT, i);
        flags[LIMIT - 1] = false;
    }

    pub(super) fn publish_completion(
        &mut self,
        i: usize,
        completion: Completion,
    ) {
        match completion {
            #[cfg(feature = "native-io")]
            Completion::Read(read) => self.publish(i, read),
            Completion::Timer(result) => self.publish_timer(i, result),
        }
    }

    pub(super) fn any_timer(&self, test: impl Fn(&TimerJob) -> bool) -> bool {
        self.operations.works.iter().any(|work| {
            matches!(&work.job, Some(Job::Timer(job)) if test(job))
        }) || self.operations.debt.iter().any(|debt| {
            matches!(&debt.job, DebtJob::Timer { job, .. } if test(job))
        })
    }

    pub(super) fn park_timeout(
        &self,
        limit: Option<super::Duration>,
    ) -> Option<super::Duration> {
        let recheck =
            self.any_timer(TimerJob::needs_recheck).then_some(RECHECK);
        self.operations
            .works
            .iter()
            .filter(|work| work.status.terminal.is_none())
            .filter_map(|work| {
                work.control
                    .borrow()
                    .timing
                    .deadline
                    .as_ref()
                    .and_then(|due| self.clock.park_timeout(due))
            })
            .chain(recheck)
            .chain(limit)
            .min()
    }

    pub(super) fn physical(&self) -> usize {
        self.operations.debt.len()
            + self
                .operations
                .works
                .iter()
                .filter(|w| w.job.is_some())
                .count()
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn scope_physical(&self, scope: u64) -> usize {
        self.operations
            .works
            .iter()
            .filter(|w| w.scope == Some(scope) && w.job.is_some())
            .count()
            + self
                .operations
                .debt
                .iter()
                .filter(|d| d.scope == Some(scope))
                .count()
    }
    pub(super) fn next_operation(&self) -> Result<u64, Refusal> {
        let id = self
            .operations
            .next
            .checked_add(1)
            .ok_or(Refusal::Exhausted)?;
        if self.operations.works.len() == LIMIT || self.physical() == LIMIT {
            return Err(Refusal::Limit);
        }
        Ok(id)
    }
    pub(super) fn enter_operation(
        &mut self,
        id: u64,
        site: Site,
        kind: WorkKind,
        timing: Timing,
    ) {
        self.operations.works.push(Work {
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
            kind,
            job: None,
            control: Rc::new(RefCell::new(Control {
                status: CancelStatus {
                    requested: None,
                    acknowledged: false,
                    physical: false,
                },
                timing,
                outcome: None,
                timer_wait: None,
                #[cfg(feature = "native-io")]
                physical: None,
            })),
            scope: self.active_scope.as_ref().map(|s| s.0),
            task: self.active_scope.as_ref().map(|s| s.3),
            charge: None,
        });
    }
    pub(super) fn request_stop(&self, i: usize, cause: Cause) {
        self.operations.works[i]
            .control
            .borrow_mut()
            .request_stop(cause);
    }
    pub(super) fn checkpoint(&mut self, i: usize) {
        let work = &self.operations.works[i];
        if work.status.terminal.is_some() {
            return;
        }
        let control = work.control.clone();
        let requested = control.borrow().status.requested;
        let deadline = control.borrow().timing.deadline.clone();
        let mut terminal = requested.map(|cause| match cause {
            Cause::Deadline => Terminal::TimedOut,
            Cause::ClockFault(error) => Terminal::ClockFault(error),
            _ => Terminal::Cancelled,
        });
        if terminal.is_none() {
            if let Some(deadline) = &deadline {
                match self.clock.is_due(deadline) {
                    Ok(false) => {}
                    Ok(true) => terminal = Some(Terminal::TimedOut),
                    Err(error) => terminal = Some(Terminal::ClockFault(error)),
                }
            }
        }
        if let Some(terminal) = terminal {
            self.request_stop(
                i,
                match terminal {
                    Terminal::ClockFault(error) => Cause::ClockFault(error),
                    _ => Cause::Deadline,
                },
            );
            let work = &mut self.operations.works[i];
            let outcome = match terminal {
                Terminal::TimedOut => WorkOutcome::TimedOut,
                Terminal::ClockFault(error) => {
                    let site = &work.status.start;
                    WorkOutcome::Fault {
                        fault: site.clock_fault(error),
                        source: site.source.clone(),
                    }
                }
                _ => WorkOutcome::Cancelled,
            };
            work.status.terminal = Some(terminal);
            work.status.publications += 1;
            let mut c = control.borrow_mut();
            c.outcome = Some(outcome);
            c.status.acknowledged = true;
            c.timing.checkpoint = Some(self.clock.now());
            drop(c);
            if let Some(job) = work.job.take() {
                match job {
                    #[cfg(feature = "native-io")]
                    Job::Read(job) => self.native.cancel_read(work, job),
                    job @ Job::Timer(_) => work.job = Some(job),
                }
            }
        }
    }
    #[cfg_attr(not(feature = "runner"), expect(dead_code))]
    pub(super) fn begin_pass(&mut self, attempts: usize) {
        self.pass_attempts = Some(attempts);
        self.operations.pass_started.fill(false);
        for i in 0..self.operations.works.len() {
            self.checkpoint(i);
        }
    }
    pub(super) fn drive(&mut self) -> Drive {
        let mut report = Drive::default();
        #[cfg(feature = "native-io")]
        let mut read_pass = self.read_pass();
        let count = self.operations.works.len();
        for offset in 0..count {
            let i = (self.operations.cursor + offset) % count;
            self.checkpoint(i);
            match self.operations.works[i].kind {
                WorkKind::Timer(_) => self.drive_timer(i, &mut report),
                #[cfg(feature = "native-io")]
                WorkKind::Read(_) => {
                    self.drive_read(i, &mut read_pass, &mut report);
                }
            }
        }
        if count > 0 {
            self.operations.cursor = (self.operations.cursor + 1) % count;
        }
        for debt in self
            .operations
            .debt
            .extract_if(.., |debt| debt.job.is_finished())
        {
            debt.retire(
                #[cfg(feature = "native-io")]
                self.budget.is_some(),
                #[cfg(feature = "native-io")]
                &mut report,
            );
            report.retired += 1;
        }
        self.reclaim_timers();
        report.pending = self.physical();
        report
    }
    pub(super) fn invalidate_operations(&mut self) -> Vec<Status> {
        #[cfg(feature = "native-io")]
        self.native.observers.clear();
        for i in 0..self.operations.works.len() {
            if self.operations.works[i].scope.is_some() {
                self.request_stop(i, Cause::ScopeExit);
                self.checkpoint(i);
            }
        }
        let mut abandoned = Vec::new();
        for work in self.operations.works.drain(..) {
            let (status, job) = work.abandon(
                #[cfg(feature = "native-io")]
                &self.native,
            );
            self.operations.debt.extend(job);
            abandoned.push(status);
        }
        #[cfg(feature = "native-io")]
        self.native.invalidate();
        abandoned
    }
}
