//! Checked dispatch and pending variants for the selected facets.
#[cfg(feature = "data")]
pub(super) mod data;
#[cfg(feature = "native-io")]
pub(super) mod native_io;
mod timer;
use super::context::refusal;
use super::interface::{Call, Machine, Op};
use super::{Execution, Fault, Host, Rc, Refusal, ResourceDomain, Site, Value};
#[cfg(feature = "data")]
use data::{MetadataPending, MetadataTicket};
use fipe_admit::admit::Executable;
use fipe_base::meter::{RunError, RunLimits};
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_host_contract::offers::CallId;
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Association {
    pub(super) execution: ResourceDomain,
    pub(super) context: ResourceDomain,
    pub(super) host: ResourceDomain,
    pub(super) generation: u64,
    /// The owed call: Core refuses a reply to any other or a stale one.
    pub(super) call: CallId,
    pub(super) work: u64,
}
/// Opaque cloneable token; only its exact still-pending execution can consume it once.
#[derive(Clone)]
pub struct Observer(pub(super) Association);
#[cfg(feature = "native-io")]
pub(super) struct WorkPending {
    pub(super) association: Association,
    pub(super) _permit: Rc<()>,
}

pub(super) enum Pending {
    Timer(timer::TimerPending),
    #[cfg(feature = "native-io")]
    Work(WorkPending),
    #[cfg(feature = "data")]
    Metadata(MetadataPending),
}
pub(super) struct Running {
    pub(super) machine: Machine,
    pub(super) code: Executable,
    pub(super) source: Rc<str>,
    pub(super) context: ResourceDomain,
    pub(super) execution: ResourceDomain,
    /// The dispatched call still owed a reply.
    pub(super) call: Option<CallId>,
    pub(super) pending: Option<Pending>,
    pub(super) valid: bool,
}
#[non_exhaustive]
pub enum Progress {
    Done(Result<Value, Fault>),
    Pending(Observer),
    #[cfg(feature = "data")]
    Metadata(MetadataTicket),
}
impl Running {
    pub(super) fn pending_operation(&self) -> Option<u64> {
        self.pending_association().map(|a| a.work)
    }

    pub(super) const fn pending_association(&self) -> Option<&Association> {
        match &self.pending {
            #[cfg(feature = "native-io")]
            Some(Pending::Work(pending)) => Some(&pending.association),
            Some(Pending::Timer(pending)) => Some(&pending.association),
            _ => None,
        }
    }

    pub(super) fn pending_answer(
        &mut self,
        host: &Host,
        observer: &Observer,
    ) -> Result<Option<Result<Value, String>>, Refusal> {
        if !self.valid
            || self.pending_association() != Some(&observer.0)
            || self.call.as_ref() != Some(&observer.0.call)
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
        let index = state
            .operation_index(observer.0.work)
            .ok_or(Refusal::Association)?;
        state.checkpoint(index);
        match &self.pending {
            #[cfg(feature = "native-io")]
            Some(Pending::Work(_)) => {
                Ok(self.pending_read_answer(&mut state, index))
            }
            Some(Pending::Timer(_)) => {
                self.pending_timer_answer(&mut state, index, observer)
            }
            _ => Err(Refusal::Association),
        }
    }

    pub(super) fn site(&self, call: &Call) -> Site {
        Site {
            source: self.source.clone(),
            namespace: call.namespace_index,
            span: call.span,
        }
    }
    /// Dispatch the owed request and route the description the handler returns.
    pub(super) fn dispatch(
        &mut self,
        host: &Host,
        request: Request,
    ) -> Result<Route, Refusal> {
        let (id, call) = self
            .machine
            .dispatch(&mut (), RunLimits::default())
            .map_err(|error| {
                // Nothing will answer the call; as in `answer`, the scope
                // must cancel at its next checkpoint.
                self.valid = false;
                refusal(&error)
            })?
            .into_parts();
        self.call = Some(id);
        Ok(self.route(host, &call, request))
    }
    /// Reply to the owed call and run on. A value Core refuses becomes a
    /// Host failure at the call.
    pub(super) fn reply(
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
    pub(super) fn answer(
        &mut self,
        result: Result<Value, String>,
    ) -> Result<(), Refusal> {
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
    pub(super) fn pump(
        &mut self,
        host: &Host,
        mut outcome: Outcome<Result<Value, Fault>>,
    ) -> Result<Progress, Refusal> {
        loop {
            match outcome {
                Outcome::Done(result) => return Ok(Progress::Done(result)),
                Outcome::Request(request) => match self
                    .dispatch(host, request)?
                {
                    #[cfg(feature = "data")]
                    Route::Metadata(ticket) => {
                        return Ok(Progress::Metadata(ticket))
                    }
                    Route::Pending(observer) => {
                        return Ok(Progress::Pending(observer))
                    }
                    Route::Encoded(result) => {
                        outcome = self.reply(result);
                    }
                    Route::Reply(result) => {
                        outcome = self.reply(result.map_err(Refusal::label));
                    }
                },
            }
        }
    }
    pub(super) fn route(
        &mut self,
        host: &Host,
        call: &Call,
        request: Request,
    ) -> Route {
        use super::interface::TimeOp;
        let route = match call.op {
            Op::Time(TimeOp::Sleep) => {
                Some(self.route_sleep(host, call, request))
            }
            Op::Time(op) => Some(Self::route_time(host, call, op)),
            #[cfg(feature = "native-io")]
            Op::Work(op) => Some(self.route_read(host, call, op)),
            #[cfg(feature = "data")]
            Op::Data(op) => Some(self.route_data(host, call, op)),
            #[cfg(not(all(feature = "native-io", feature = "data")))]
            _ => None,
        };
        route.unwrap_or(Route::Reply(Err(Refusal::Profile)))
    }
}
pub(super) enum Route {
    Reply(Result<Value, Refusal>),
    Encoded(Result<Value, String>),
    Pending(Observer),
    #[cfg(feature = "data")]
    Metadata(MetadataTicket),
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
        running.pump(host, outcome)
    }
}
