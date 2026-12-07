//! The `app.work` declarations and native read routing.
use super::{Association, Observer, Pending, Route, Running, WorkPending};
use crate::work::interface::{Call, WorkOp};
use crate::work::operations::LIMIT;
use crate::work::{Host, Rc, Refusal, State, Value};

pub(in crate::work) const API: &str = "pub type resource File\npub type resource Stream\npub type resource Work\npub type resource View\npub file: String -> File\npub stream: String -> Stream\npub start_read: File -> Work\npub start_stream_read: Stream -> Work\npub wait: Work -> String\npub view: String -> View\npub start_read_into: File -> View -> Work";

impl Running {
    pub(super) fn pending_read_answer(
        &mut self,
        state: &mut State,
        i: usize,
    ) -> Option<Result<Value, String>> {
        let result = if state.native.observe_granted {
            let terminal = state.operations.works[i].status.terminal.clone()?;
            state.deliver(i, terminal)
        } else {
            Err(format!("{:?}", Refusal::Grant))
        };
        self.pending = None;
        Some(result)
    }
    #[allow(clippy::too_many_lines)]
    pub(super) fn route_read(
        &mut self,
        host: &Host,
        call: &Call,
        op: WorkOp,
    ) -> Route {
        let arguments = &call.arguments;
        let result = {
            let mut state = host.state.borrow_mut();
            match op {
                WorkOp::View => match (&arguments[0], call.witness.clone()) {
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
                WorkOp::StartReadInto => {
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
                WorkOp::File | WorkOp::Stream => {
                    match (&arguments[0], call.witness.clone()) {
                        (Value::Text(name), Some(witness)) => {
                            state.acquire(name, op == WorkOp::File, &witness)
                        }
                        _ => Err(Refusal::Type),
                    }
                }
                WorkOp::StartRead | WorkOp::StartStreamRead => {
                    call.witness.clone().ok_or(Refusal::Type).and_then(
                        |witness| {
                            state.start(
                                &arguments[0],
                                op == WorkOp::StartRead,
                                &witness,
                                self.site(call),
                            )
                        },
                    )
                }
                WorkOp::Wait => match state.work(&arguments[0]) {
                    Err(error) => Err(error),
                    Ok(_) if !state.native.observe_granted => {
                        Err(Refusal::Grant)
                    }
                    Ok(i) => {
                        if let Some(terminal) =
                            state.operations.works[i].status.terminal.clone()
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
                                    work: state.operations.works[i].status.id,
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
            }
        };
        Route::Reply(result)
    }
}
