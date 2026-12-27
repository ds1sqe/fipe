//! Sleep routing, pending timer answers and timer cancellation.
#![deny(clippy::wildcard_enum_match_arm)]

use super::{Association, Observer, Pending, Route, Running};
use crate::time::Failure;
use crate::work::interface::Call;
use crate::work::time::TimeReply;
use crate::work::timer::Admit;
use crate::work::{
    Cancel, Cause, Execution, Host, Rc, RefCell, Refusal, State, Terminal,
    Value, Weak,
};
use fipe_admit::admit::Executable;
use fipe_embed::embed::Request;

pub(in crate::work) struct TimerPending {
    pub(super) association: Association,
    host: Weak<RefCell<State>>,
}

/// What only an engine-dispatched sleep owns: an external sleep's
/// driver keeps its own call and code alive.
pub(super) struct EngineOwner {
    association: Association,
    schema: TimeReply,
    request: Request,
    _code: Executable,
}

impl Drop for EngineOwner {
    fn drop(&mut self) {
        let stem = String::new();
        std::mem::replace(&mut self.request, Request::File { stem }).release();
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
        if let Err(error) = state.timer_access() {
            return Route::Encoded(schema.encode(Err(error.into())));
        }
        let deadline = state.active_scope.as_ref().and_then(|s| s.2.clone());
        if let Some(deadline) = &deadline {
            match state.clock.is_due(deadline) {
                Ok(false) => {}
                Ok(true) => return Route::Encoded(Err("TimedOut".into())),
                Err(error) => return Route::Encoded(Err(error.label().into())),
            }
        }
        if nanos == 0 {
            return Route::Encoded(schema.encode(Ok(Value::Unit)));
        }
        let (host_domain, generation) =
            (state.domain.clone(), state.generation);
        let association = |work| Association {
            execution: self.execution.clone(),
            context: self.context.clone(),
            host: host_domain.clone(),
            generation,
            call: self.call.clone().expect("dispatched sleep"),
            work,
        };
        let owner = |id| {
            Some(Box::new(EngineOwner {
                association: association(id),
                schema: schema.clone(),
                request,
                _code: self.code.clone(),
            }) as Box<dyn core::any::Any>)
        };
        let id =
            match state.admit_timer(nanos, self.site(call), deadline, owner) {
                Ok(id) => id,
                Err(Admit::Time(error)) => {
                    return Route::Encoded(schema.encode(Err(error.into())))
                }
                Err(Admit::Refused(error)) => return Route::Reply(Err(error)),
            };
        let association = association(id);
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
        let owner = timer
            .owner
            .as_ref()
            .and_then(|o| o.downcast_ref::<EngineOwner>())
            .ok_or(Refusal::Association)?;
        if owner.association != observer.0 || timer.abandoned {
            return Err(Refusal::Association);
        }
        let result = match work.status.terminal {
            None => return Ok(None),
            Some(Terminal::Timer(result)) => owner
                .schema
                .encode(result.map(|()| Value::Unit).map_err(Failure::from)),
            Some(Terminal::TimedOut) => Err("TimedOut".into()),
            Some(Terminal::Cancelled) => Err("Cancelled".into()),
            Some(Terminal::ClockFault(error)) => Err(error.label().into()),
            Some(
                Terminal::Text(_) | Terminal::Error(_) | Terminal::Abandoned,
            ) => return Err(Refusal::Association),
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

    pub(in crate::work) fn abandon_timer(&self, cause: Cause) {
        let Some(Pending::Timer(pending)) = &self.pending else {
            return;
        };
        if let Some(host) = pending.host.upgrade() {
            host.borrow_mut().abandon_timer(
                pending.association.generation,
                pending.association.work,
                cause,
            );
        }
    }
}
