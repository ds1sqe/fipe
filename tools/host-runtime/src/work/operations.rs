//! Common operation entries, cancellation checkpoints and retirement debt.
#[cfg(feature = "native-io")]
use super::native_io::{
    NativeDebt, NativeJob, NativeState, PhysicalRead, ReadWork,
};
use super::{
    CancelStatus, Cause, Charge, Drive, Rc, RefCell, Refusal, Site, State,
    Status, Terminal, Timing, WorkOutcome,
};

pub(super) const LIMIT: usize = 4;

pub(super) struct Control {
    pub(super) status: CancelStatus,
    pub(super) timing: Timing,
    pub(super) outcome: Option<WorkOutcome>,
    #[cfg(feature = "native-io")]
    pub(super) physical: Option<Rc<PhysicalRead>>,
}
impl Control {
    pub(super) const fn request_stop(&mut self, cause: Cause) {
        if self.outcome.is_none() && self.status.requested.is_none() {
            self.status.requested = Some(cause);
        }
    }
}

pub(super) enum WorkKind {
    #[cfg(feature = "native-io")]
    Read(ReadWork),
}
#[cfg(feature = "native-io")]
impl WorkKind {
    #[allow(
        clippy::unnecessary_wraps,
        reason = "lookup filters by operation kind"
    )]
    pub(super) const fn read(&self) -> Option<&ReadWork> {
        match self {
            Self::Read(read) => Some(read),
        }
    }
}

pub(super) enum Job {
    #[cfg(feature = "native-io")]
    Read(NativeJob),
}
pub(super) struct Work {
    pub(super) status: Status,
    pub(super) kind: WorkKind,
    pub(super) job: Option<Job>,
    pub(super) control: Rc<RefCell<Control>>,
    pub(super) scope: Option<u64>,
    pub(super) task: Option<u64>,
    pub(super) charge: Option<Charge>,
}
impl Work {
    pub(super) fn set_physical(&mut self, physical: bool) {
        self.status.physical = physical;
        self.control.borrow_mut().status.physical = physical;
    }

    #[cfg_attr(
        not(feature = "native-io"),
        allow(clippy::missing_const_for_fn, clippy::needless_pass_by_ref_mut)
    )]
    fn abandon_job(
        &mut self,
        #[cfg(feature = "native-io")] native: &NativeState,
    ) -> (Option<DebtJob>, bool) {
        match self.kind {
            #[cfg(feature = "native-io")]
            WorkKind::Read(ref read) => {
                let (job, file) =
                    native.abandon_read(read.endpoint, self.job.take());
                (job.map(DebtJob::Read), file && self.status.physical)
            }
        }
    }
}

pub(super) enum DebtJob {
    #[cfg(feature = "native-io")]
    Read(NativeDebt),
}
impl DebtJob {
    #[cfg_attr(not(feature = "native-io"), allow(clippy::missing_const_for_fn))]
    fn is_finished(&self) -> bool {
        match self {
            #[cfg(feature = "native-io")]
            Self::Read(read) => read.job.is_finished(),
            #[cfg(not(feature = "native-io"))]
            _ => unreachable!("no operation kinds"),
        }
    }
}
pub(super) struct Debt {
    pub(super) status: Status,
    pub(super) job: DebtJob,
    pub(super) control: Rc<RefCell<Control>>,
    pub(super) charge: Option<Charge>,
    pub(super) scope: Option<u64>,
}
impl Debt {
    fn retire(self, budgeted: bool, report: &mut Drive) {
        let Self {
            status,
            job,
            control,
            charge,
            ..
        } = self;
        let status = Status {
            physical: false,
            ..status
        };
        match (job, status, control, charge, budgeted, report) {
            #[cfg(feature = "native-io")]
            (
                DebtJob::Read(read),
                status,
                control,
                charge,
                budgeted,
                report,
            ) => read.retire(status, &control, charge, budgeted, report),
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
    pub(super) fn physical(&self) -> usize {
        self.operations.debt.len()
            + self
                .operations
                .works
                .iter()
                .filter(|w| w.job.is_some())
                .count()
    }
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
    // A build with no operation kinds has no callers that can admit an entry.
    #[cfg_attr(not(feature = "native-io"), allow(dead_code))]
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
    #[cfg_attr(not(feature = "native-io"), allow(dead_code))]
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
                }
            }
        }
    }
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
            #[cfg(feature = "native-io")]
            match self.operations.works[i].kind {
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
            debt.retire(self.budget.is_some(), &mut report);
            report.retired += 1;
        }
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
        for mut work in self.operations.works.drain(..) {
            if work.status.terminal.is_none() {
                work.status.terminal = Some(Terminal::Abandoned);
            }
            let (job, physical) = work.abandon_job(
                #[cfg(feature = "native-io")]
                &self.native,
            );
            if let Some(job) = job {
                self.operations.debt.push(Debt {
                    status: work.status.clone(),
                    job,
                    control: work.control.clone(),
                    charge: work.charge.take(),
                    scope: work.scope,
                });
            }
            work.set_physical(physical);
            abandoned.push(work.status);
        }
        #[cfg(feature = "native-io")]
        self.native.invalidate();
        abandoned
    }
}
