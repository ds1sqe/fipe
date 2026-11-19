//! Checked dispatch and pending variants for the selected facets.
use super::interface::Op;
use super::Call;
#[cfg(any(feature = "native-io", feature = "data"))]
use super::Site;
use super::{
    refusal, Fault, Host, Machine, Outcome, Rc, Refusal, Reply, ResourceDomain,
    RunError, RunLimits, Value,
};
#[cfg(feature = "data")]
use super::{MetadataPending, MetadataTicket};
#[cfg(feature = "native-io")]
use super::{Observer, WorkPending};
use fipe::admission::CallId;
pub(super) enum Pending {
    #[cfg(feature = "native-io")]
    Work(WorkPending),
    #[cfg(feature = "data")]
    Metadata(MetadataPending),
}
pub(super) struct Running {
    pub(super) machine: Machine,
    pub(super) source: Rc<str>,
    pub(super) context: ResourceDomain,
    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) execution: ResourceDomain,
    /// The dispatched call still owed a reply.
    pub(super) call: Option<CallId>,
    pub(super) pending: Option<Pending>,
    pub(super) valid: bool,
}
pub enum Progress {
    Done(Result<Value, Fault>),
    #[cfg(feature = "native-io")]
    Pending(Observer),
    #[cfg(feature = "data")]
    Metadata(MetadataTicket),
}
impl Running {
    pub(super) const fn pending_operation(&self) -> Option<usize> {
        match &self.pending {
            #[cfg(feature = "native-io")]
            Some(Pending::Work(pending)) => Some(pending.association.work),
            _ => None,
        }
    }

    #[cfg(any(feature = "native-io", feature = "data"))]
    pub(super) fn site(&self, call: &Call) -> Site {
        Site {
            source: self.source.clone(),
            namespace: call.namespace_index,
            span: call.span,
        }
    }
    /// Dispatch the owed request to its entry, then route its description.
    pub(super) fn dispatch(&mut self, host: &Host) -> Route {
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
    ) -> Progress {
        loop {
            match outcome {
                Outcome::Done(result) => return Progress::Done(result),
                Outcome::Request(_) => match self.dispatch(host) {
                    #[cfg(feature = "data")]
                    Route::Metadata(ticket) => {
                        return Progress::Metadata(ticket)
                    }
                    #[cfg(feature = "native-io")]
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
    #[cfg_attr(
        not(any(feature = "native-io", feature = "data")),
        allow(clippy::unused_self, clippy::needless_pass_by_ref_mut)
    )]
    pub(super) fn route(&mut self, host: &Host, call: &Call) -> Route {
        let route = match call.op {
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
    #[cfg(feature = "native-io")]
    Pending(Observer),
    #[cfg(feature = "data")]
    Metadata(MetadataTicket),
}
