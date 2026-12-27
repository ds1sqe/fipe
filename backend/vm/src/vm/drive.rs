//! Moving the run between frames: a returned value delivered to its
//! caller, a native frame resumed, started or answered.
use super::{
    calls::Invoke,
    frames::{BodyFrame, Frame, NativeFrame},
    natives::{Ctx, Step},
    pending::Pending,
    Fault, Flow, Machine, Return,
};
use crate::{hir, mir, value::Value};
use alloc::{rc::Rc, vec::Vec};

/// Where a native frame answers, its call site, and its call's result
/// type.
pub struct Start {
    back: Return,
    node: usize,
    result: Option<super::shape::InvocationShape>,
}

impl Start {
    pub fn new(back: Return, node: usize, result: Option<hir::Type>) -> Self {
        Self {
            back,
            node,
            result: result.map(super::shape::InvocationShape::result_only),
        }
    }
    pub(super) const fn shaped(
        back: Return,
        node: usize,
        result: Option<super::shape::InvocationShape>,
    ) -> Self {
        Self { back, node, result }
    }
}

impl Machine {
    /// Hand a finished frame's value to where its caller wanted it.
    pub(super) fn deliver(
        &mut self,
        program: &mir::Program,
        value: Value,
        back: Return,
    ) -> Result<Flow, Fault> {
        match back {
            Return::Finish => Ok(Flow::Done(value)),
            Return::Into {
                dest,
                block,
                statement,
            } => {
                if self.stepping {
                    self.landed(program, block, statement, &value);
                }
                let frame = self.top();
                frame.set_local(dest, value);
                frame.block = block;
                frame.statement = statement;
                Ok(Flow::Continue)
            }
            Return::Arguments { body, arity, node } => {
                let invalid = || {
                    Self::fault(
                        program,
                        node,
                        crate::value::Reason::Defect(
                            "invalid guarded arguments".into(),
                        ),
                    )
                };
                let Value::Tuple(values) = value else {
                    crate::value::resource::Values::drain(value);
                    return Err(invalid());
                };
                let mut values = crate::value::resource::Values(
                    Rc::try_unwrap(values).map_err(|_| invalid())?,
                );
                let end = arity.checked_add(1).ok_or_else(invalid)?;
                let shape = program.bodies.get(body).ok_or_else(invalid)?;
                if shape.arity != arity || values.0.len() != arity {
                    return Err(invalid());
                }
                let Some(Frame::Body(frame)) = self.frames.last_mut() else {
                    return Err(invalid());
                };
                if frame.body != body || end > frame.locals.len() {
                    return Err(invalid());
                }
                for (spot, value) in
                    core::mem::take(&mut values.0).into_iter().enumerate()
                {
                    frame.set_local(spot + 1, value);
                }
                Ok(Flow::Continue)
            }
            Return::Branch { pass, fail } => {
                let passed = self.prelude().is_true(&value);
                let frame = self.top();
                frame.block = if passed { pass } else { fail };
                frame.statement = 0;
                Ok(Flow::Continue)
            }
            Return::Resume => self.resume(program, Some(value)),
            Return::Continue => {
                crate::value::resource::Values::drain(value);
                Ok(Flow::Continue)
            }
            Return::Store(definition) => {
                self.store_global(definition, value);
                Ok(Flow::Continue)
            }
        }
    }

    /// Move the top native frame: start it, or give it the value it
    /// waited for; push what it calls, or pop it with its result.
    #[doc(hidden)]
    pub fn resume(
        &mut self,
        program: &mir::Program,
        returned: Option<Value>,
    ) -> Result<Flow, Fault> {
        let work = self.resource_work();
        let checked = self.has_checked_context();
        let (node, step) = {
            let natives = self.natives();
            let prelude = self.prelude();
            let tables = program.tables.borrow();
            let Some(Frame::Native(frame)) = self.frames.last_mut() else {
                unreachable!("a native frame is on top")
            };
            let ctx = Ctx {
                program,
                tables: &tables,
                prelude: &prelude,
                natives: &natives,
                globals: &self.globals,
                result: frame
                    .result
                    .as_deref()
                    .map(super::shape::InvocationShape::result),
                shape: if checked {
                    frame.result.as_deref()
                } else {
                    None
                },
                checked,
                work: &work,
            };
            let step = frame.pending.step(&ctx, returned);
            (frame.node, step)
        };
        if let Err(reason) = self.pay(work.spent()) {
            if let Step::Call(super::calls::Invoke::Body { meanings, .. }) =
                step
            {
                drop(crate::hir::owned::Forest(meanings));
            }
            return Err(Self::fault(program, node, reason));
        }
        match step {
            Step::Call(invoke) => {
                self.invoke(program, invoke, Return::Resume, node)
            }
            Step::Start(_) => unreachable!("a frame starts once"),
            Step::AdmitArgument { value, guard } => self
                .admit_argument(program, guard, value, node)
                .map_err(|reason| Self::fault(program, node, reason)),
            Step::Done(value) => {
                let Some(Frame::Native(frame)) = self.frames.pop() else {
                    unreachable!()
                };
                self.deliver(program, value, frame.back)
            }
            Step::Fault(reason) => Err(Self::fault(program, node, reason)),
        }
    }

    /// Start a native frame whose first move is now.
    #[doc(hidden)]
    pub fn start(
        &mut self,
        program: &mir::Program,
        pending: Pending,
        start: Start,
    ) -> Result<Flow, Fault> {
        NativeFrame::reserve(&self.resource_work().independent())
            .map_err(|reason| Self::fault(program, start.node, reason))?;
        self.frames.push(Frame::Native(NativeFrame {
            node: start.node,
            pending,
            back: start.back,
            result: start.result.map(Rc::new),
        }));
        self.resume(program, None)
    }

    /// Push what a native asked for.
    #[doc(hidden)]
    pub fn invoke(
        &mut self,
        program: &mir::Program,
        invoke: Invoke,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        match invoke {
            Invoke::Function(function, args, shape) => self.call_value_shaped(
                program,
                &function,
                args,
                shape.as_ref(),
                back,
                node,
            ),
            Invoke::Body {
                body,
                args,
                meanings,
                shape,
            } => {
                let mut meanings = crate::hir::owned::Forest(meanings);
                self.checked_meanings(
                    program,
                    body,
                    &mut meanings,
                    shape.as_ref(),
                    0,
                    None,
                )
                .map_err(|reason| Self::fault(program, node, reason))?;
                BodyFrame::reserve(
                    program,
                    body,
                    &self.resource_work().independent(),
                )
                .map_err(|reason| Self::fault(program, node, reason))?;
                let frame = BodyFrame::new(
                    program,
                    body,
                    args,
                    Vec::new(),
                    core::mem::take(&mut meanings.0),
                    back,
                );
                self.frames.push(Frame::Body(frame));
                Ok(Flow::Continue)
            }
            Invoke::Global { definition, shape } => {
                let body = program.globals[definition]
                    .expect("an unset value member has a computation body");
                let mut meanings = crate::hir::owned::Forest::default();
                self.checked_meanings(
                    program,
                    body,
                    &mut meanings,
                    shape.as_ref(),
                    0,
                    None,
                )
                .map_err(|reason| Self::fault(program, node, reason))?;
                let work = self.resource_work().independent();
                BodyFrame::reserve(program, body, &work)
                    .and_then(|()| NativeFrame::reserve(&work))
                    .map_err(|reason| Self::fault(program, node, reason))?;
                self.frames.push(Frame::Native(NativeFrame {
                    node,
                    pending: Pending::Global(definition),
                    back,
                    result: shape.map(Rc::new),
                }));
                self.frames.push(Frame::Body(BodyFrame::new(
                    program,
                    body,
                    Vec::new(),
                    Vec::new(),
                    core::mem::take(&mut meanings.0),
                    Return::Store(definition),
                )));
                Ok(Flow::Continue)
            }
            Invoke::Declared {
                declaration,
                args,
                shape,
            } => self.native_shaped(
                program,
                declaration,
                args,
                Some(shape),
                back,
                node,
            ),
            Invoke::Value(value) => self.deliver(program, value, back),
            Invoke::Native(pending) => {
                self.start(program, *pending, Start::new(back, node, None))
            }
        }
    }
}
