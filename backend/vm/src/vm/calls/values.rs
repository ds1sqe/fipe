//! Applying closure values, including receiver admission and partial calls.
use super::{BodyFrame, Fault, Flow, Frame, Machine, Pending, Return};
use crate::{
    hir,
    hir::Derived,
    mir,
    value::{typework, Closure, Reason, Value},
};
use alloc::{rc::Rc, vec::Vec};

#[must_use]
pub const fn receiver_row(receiver: hir::Type) -> hir::DispatchRow {
    hir::DispatchRow {
        input_contract: None,
        ty: hir::Type::Unit,
        declared_arity: None,
        receiver,
        receiver_spot: Some(0),
        argument: None,
        target: hir::Implementation::Derived {
            kind: Derived::Default,
            ty: hir::Type::Unit,
        },
    }
}

impl Machine {
    /// Peel only at full invocation; retain every temporary on failure.
    fn project_protocol_result(
        &mut self,
        meanings: &mut crate::hir::owned::Forest,
        result: &mir::ReceiverResult,
    ) -> Result<(), Reason> {
        let work = self.resource_work();
        let projected = peel_protocol_result(meanings, result, &work);
        self.pay(work.spent())?;
        let mut tail = projected?;
        meanings.0[result.meaning] = tail.0.pop().expect("protocol result");
        Ok(())
    }

    fn call_meanings(
        &mut self,
        program: &mir::Program,
        closure: &Closure,
        node: usize,
        guarded_partial: bool,
    ) -> Result<crate::hir::owned::Forest, Fault> {
        let callable = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.protocol_result.as_ref())
            .map(|result| result.meaning);
        let mut meanings = crate::hir::owned::Forest::default();
        let prefix = program.bodies[closure.body].hidden.len();
        for (position, ty) in closure.meanings.iter().enumerate() {
            if position >= prefix && !self.admission_shapes.is_empty() {
                let work = self.resource_work().independent();
                let mut copied = typework::materialize(
                    ty,
                    &[],
                    &[],
                    &program.tables.borrow(),
                    &work,
                    &mut Ok,
                )
                .map_err(|reason| Self::fault(program, node, reason))?;
                meanings.0.append(&mut copied.0);
            } else if callable == Some(position) || guarded_partial {
                let work = self.resource_work();
                let copied = {
                    let tables = program.tables.borrow();
                    typework::materialize(ty, &[], &[], &tables, &work, &mut Ok)
                };
                self.pay(work.spent())
                    .map_err(|reason| Self::fault(program, node, reason))?;
                let mut copied = copied
                    .map_err(|reason| Self::fault(program, node, reason))?;
                meanings.0.push(copied.0.pop().expect("callable witness"));
            } else {
                meanings.0.extend(
                    self.bound_types(program, core::slice::from_ref(ty), &[])
                        .map_err(|reason| Self::fault(program, node, reason))?,
                );
            }
        }
        Ok(meanings)
    }

    pub(in crate::vm) fn admit_receiver_only(
        &mut self,
        program: &mir::Program,
        context: &mir::ReceiverContext,
        meanings: &[hir::Type],
        spots: &mut [Value],
        node: usize,
    ) -> Result<bool, Fault> {
        let mut expected = crate::hir::owned::Forest(
            self.bound_types(
                program,
                core::slice::from_ref(&meanings[context.receiver_meaning]),
                &[],
            )
            .map_err(|reason| Self::fault(program, node, reason))?,
        );
        let mut row = receiver_row(expected.0.pop().expect("receiver witness"));
        let work = self.resource_work();
        let admitted = super::dispatch::unpack(
            spots,
            0,
            &row,
            &[],
            (
                context.comparison == mir::ReceiverComparison::Eq,
                context.comparison == mir::ReceiverComparison::Cmp,
            ),
            &program.tables.borrow(),
            &work,
        );
        expected
            .0
            .push(core::mem::replace(&mut row.receiver, hir::Type::Unit));
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        admitted.map_err(|reason| Self::fault(program, node, reason))
    }

    fn admit_call_receiver(
        &mut self,
        program: &mir::Program,
        context: &mir::ReceiverContext,
        meanings: &mut crate::hir::owned::Forest,
        spots: &mut [Value],
        back: Return,
        node: usize,
    ) -> Result<Option<Flow>, Fault> {
        if !self.admit_receiver_only(
            program,
            context,
            &meanings.0,
            spots,
            node,
        )? {
            return self
                .deliver(program, self.prelude().bool(false), back)
                .map(Some);
        }
        if let Some(result) = &context.protocol_result {
            self.project_protocol_result(meanings, result)
                .map_err(|reason| Self::fault(program, node, reason))?;
        }
        Ok(None)
    }

    fn prepay_partial_slots(
        &mut self,
        closure: &Closure,
        extra: usize,
    ) -> Result<(), Reason> {
        if closure.guards.is_empty() {
            return Ok(());
        }
        let work = self.resource_work();
        let paid = (|| {
            work.pay(1)?;
            work.pay(
                u64::try_from(closure.captures.len()).unwrap_or(u64::MAX),
            )?;
            work.pay(
                u64::try_from(closure.filled.len().saturating_add(extra))
                    .unwrap_or(u64::MAX),
            )
        })();
        self.pay(work.spent())?;
        paid
    }

    fn partial_call(
        &mut self,
        program: &mir::Program,
        closure: &Rc<Closure>,
        args: Vec<Value>,
        mut meanings: crate::hir::owned::Forest,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        self.prepay_partial_slots(closure, args.0.len())
            .map_err(|reason| Self::fault(program, node, reason))?;
        let mut filled = crate::value::resource::Values(closure.filled.clone());
        filled.0.append(&mut args.0);
        if let Some(context) = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
        {
            if context.input_contract.is_some_and(|entry| {
                closure.guards.iter().any(|guard| {
                    guard.entry == entry
                        && guard.spot >= closure.filled.len()
                        && guard.spot < filled.0.len()
                })
            }) && !self.admit_receiver_only(
                program,
                context,
                &meanings.0,
                &mut filled.0,
                node,
            )? {
                return self.deliver(program, self.prelude().bool(false), back);
            }
        }
        // Keep copied meanings owned until every fallible guard copy succeeds.
        let work = self.resource_work();
        let copied = super::resource::copy_guards(
            &closure.guards,
            &program.tables.borrow(),
            &work,
        );
        self.pay(work.spent())
            .map_err(|reason| Self::fault(program, node, reason))?;
        let guards =
            copied.map_err(|reason| Self::fault(program, node, reason))?;
        let input = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let guarded = self
            .guard_jobs(closure, |guard| {
                (input == Some(guard.entry)
                    && guard.spot >= closure.filled.len()
                    && guard.spot < filled.0.len())
                .then_some(guard.spot)
            })
            .map_err(|reason| Self::fault(program, node, reason))?;
        let partial = Value::Function(Rc::new(Closure {
            body: closure.body,
            captures: closure.captures.clone(),
            meanings: core::mem::take(&mut meanings.0),
            filled: core::mem::take(&mut filled.0),
            guards,
        }));
        if !guarded.is_empty() {
            let Value::Function(partial) = partial else {
                unreachable!()
            };
            let pending = super::pending::Arguments::partial(partial, guarded)
                .map_err(|reason| Self::fault(program, node, reason))?;
            super::frames::NativeFrame::reserve(
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
            self.frames.push(Frame::Native(super::frames::NativeFrame {
                node,
                pending: Pending::Arguments(pending),
                back,
                result: None,
            }));
            return Ok(Flow::Continue);
        }
        self.deliver(program, partial, back)
    }

    /// Eval/apply: fewer arguments than the closure still needs fill it
    /// into a new closure; equal enter its body; more enter with the
    /// first and apply the rest to the result.
    #[doc(hidden)]
    pub fn call_value(
        &mut self,
        program: &mir::Program,
        function: &Value,
        args: Vec<Value>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        self.call_value_shaped(program, function, args, None, back, node)
    }

    pub(in crate::vm) fn call_value_shaped(
        &mut self,
        program: &mir::Program,
        function: &Value,
        args: Vec<Value>,
        shape: Option<&super::shape::InvocationShape>,
        back: Return,
        node: usize,
    ) -> Result<Flow, Fault> {
        let mut args = crate::value::resource::Values(args);
        let Value::Function(closure) = function else {
            unreachable!("a function value, not {function:?}")
        };
        let arity = program.bodies[closure.body].arity;
        let remaining = arity - closure.filled.len();
        let mut meanings = self.call_meanings(
            program,
            closure,
            node,
            args.0.len() < remaining && !closure.guards.is_empty(),
        )?;
        self.checked_meanings(
            program,
            closure.body,
            &mut meanings,
            shape,
            closure.filled.len(),
            None,
        )
        .map_err(|reason| Self::fault(program, node, reason))?;
        if args.0.len() < remaining {
            return self.partial_call(
                program,
                closure,
                core::mem::take(&mut args.0),
                meanings,
                back,
                node,
            );
        }
        let work = self.resource_work().independent();
        BodyFrame::reserve(program, closure.body, &work)
            .map_err(|reason| Self::fault(program, node, reason))?;
        for count in [
            args.0.len() - remaining,
            closure.filled.len(),
            arity,
            closure.captures.len(),
        ] {
            work.edges(count)
                .and_then(|()| {
                    work.proof(
                        u64::try_from(count).map_err(|_| Reason::Budget)?,
                    )
                })
                .map_err(|reason| Self::fault(program, node, reason))?;
        }
        let mut rest =
            crate::value::resource::Values(args.0.split_off(remaining));
        let mut spots = crate::value::resource::Values(closure.filled.clone());
        spots.0.append(&mut args.0);
        if let Some(context) = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
        {
            if let Some(flow) = self.admit_call_receiver(
                program,
                context,
                &mut meanings,
                &mut spots.0,
                back,
                node,
            )? {
                return Ok(flow);
            }
        }
        let back = self.defer_apply(
            program,
            (closure, arity),
            (remaining, shape),
            &mut rest,
            &work,
            (back, node),
        )?;
        self.enter_closure(
            program,
            (closure, arity),
            &mut spots,
            &mut meanings,
            &work,
            (back, node),
        )
    }

    fn defer_apply(
        &mut self,
        program: &mir::Program,
        (closure, arity): (&Rc<Closure>, usize),
        (remaining, shape): (usize, Option<&super::shape::InvocationShape>),
        rest: &mut crate::value::resource::Values,
        work: &typework::Work,
        (back, node): (Return, usize),
    ) -> Result<Return, Fault> {
        // A guard past the body's parameters tests the function it
        // returns, at the spot that function takes.
        let beyond = self
            .guard_jobs(closure, |guard| {
                (guard.spot >= arity).then(|| guard.spot - arity)
            })
            .map_err(|reason| Self::fault(program, node, reason))?;
        let back = if rest.0.is_empty() && beyond.is_empty() {
            back
        } else {
            super::frames::NativeFrame::reserve(
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
            let remaining_shape = if let Some(shape) = shape {
                Some(
                    shape
                        .remainder(remaining, &program.tables.borrow(), work)
                        .map_err(|reason| Self::fault(program, node, reason))?,
                )
            } else {
                None
            };
            self.frames.push(Frame::Native(super::frames::NativeFrame {
                node,
                pending: Pending::Apply {
                    rest: (!rest.0.is_empty())
                        .then(|| core::mem::take(&mut rest.0)),
                    guards: beyond,
                },
                back,
                result: remaining_shape.map(Rc::new),
            }));
            Return::Resume
        };
        Ok(back)
    }

    fn enter_closure(
        &mut self,
        program: &mir::Program,
        (closure, arity): (&Rc<Closure>, usize),
        spots: &mut crate::value::resource::Values,
        meanings: &mut crate::hir::owned::Forest,
        work: &typework::Work,
        (back, node): (Return, usize),
    ) -> Result<Flow, Fault> {
        let input = program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let guarded = self
            .guard_jobs(closure, |guard| {
                ((input != Some(guard.entry)
                    || guard.spot >= closure.filled.len())
                    && guard.spot < spots.0.len())
                .then_some(guard.spot)
            })
            .map_err(|reason| Self::fault(program, node, reason))?;
        if !guarded.is_empty() {
            work.edges(spots.0.len())
                .and_then(|()| {
                    work.proof(
                        u64::try_from(spots.0.len())
                            .map_err(|_| Reason::Budget)?,
                    )
                })
                .map_err(|reason| Self::fault(program, node, reason))?;
        }
        if !guarded.is_empty() {
            super::frames::NativeFrame::reserve(
                &self.resource_work().independent(),
            )
            .map_err(|reason| Self::fault(program, node, reason))?;
        }
        let pending = (!guarded.is_empty())
            .then(|| super::pending::Arguments::new(spots.0.clone(), guarded));
        let frame = BodyFrame::new(
            program,
            closure.body,
            core::mem::take(&mut spots.0),
            closure.captures.clone(),
            core::mem::take(&mut meanings.0),
            back,
        );
        self.frames.push(Frame::Body(frame));
        if let Some(pending) = pending {
            self.frames.push(Frame::Native(super::frames::NativeFrame {
                node,
                pending: Pending::Arguments(pending),
                back: Return::Arguments {
                    body: closure.body,
                    arity,
                    node,
                },
                result: None,
            }));
        }
        Ok(Flow::Continue)
    }
}

/// Move the stored caller callable to its protocol result without publishing it.
/// The runtime pays before installing the returned root; graph callers use scratch.
pub fn peel_protocol_result(
    meanings: &mut crate::hir::owned::Forest,
    result: &mir::ReceiverResult,
    work: &typework::Work,
) -> Result<crate::hir::owned::Forest, Reason> {
    work.allocation(2, 1, 0)?;
    let source = meanings
        .0
        .get_mut(result.meaning)
        .ok_or_else(|| Reason::Host("missing method callable".into()))?;
    let mut tail = crate::hir::owned::Forest(alloc::vec![core::mem::replace(
        source,
        hir::Type::Unit
    )]);
    let mut discarded = crate::hir::owned::Forest::default();
    for _ in 0..result.arity {
        work.pay(2)?;
        work.edges(1)?;
        match core::mem::replace(&mut tail.0[0], hir::Type::Unit) {
            hir::Type::Function { parameter, result } => {
                discarded.0.push(*parameter);
                tail.0[0] = *result;
            }
            other => {
                tail.0[0] = other;
                return Err(Reason::Host(
                    "the method callable is not known".into(),
                ));
            }
        }
    }
    Ok(tail)
}
