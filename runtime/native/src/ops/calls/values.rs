//! Closure application and guard jobs copied from vm/calls/values.rs and vm/pending.rs.
use super::{
    copied_callable, copied_guarded_closure, copied_predicate_type, enter,
};
use crate::ops::{dispatch, fail, pay, predicates, priced, Ctx, Faulted};
use fipe_hir::hir;
use fipe_mir::mir;
use fipe_value::value::{Closure, Guard, Reason, Value};
use std::rc::Rc;

pub(in crate::ops) struct GuardJobs {
    pub(in crate::ops) owner: Option<Rc<Closure>>,
    pub(in crate::ops) indices: Vec<(usize, usize)>,
}
impl GuardJobs {
    pub(in crate::ops) fn select(
        closure: &Rc<Closure>,
        node: usize,
        mut select: impl FnMut(&Guard) -> Option<usize>,
    ) -> Result<Self, Faulted> {
        pay(
            u64::try_from(closure.guards.len()).unwrap_or(u64::MAX),
            node,
        )?;
        let mut indices = Vec::new();
        for (index, guard) in closure.guards.iter().enumerate() {
            if let Some(spot) = select(guard) {
                pay(1, node)?;
                indices.push((index, spot));
            }
        }
        let owner = if indices.is_empty() {
            None
        } else {
            pay(1, node)?;
            Some(closure.clone())
        };
        Ok(Self { owner, indices })
    }
    pub(in crate::ops) const fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Preserve prefix filling and the original closure's guarded witness copies.
fn partial_call(
    ctx: &Ctx,
    closure: &Rc<Closure>,
    mut args: Vec<Value>,
    node: usize,
) -> Result<Value, Faulted> {
    let mut meanings = dispatch::Types::default();
    for (position, ty) in closure.meanings.iter().enumerate() {
        if ctx
            .program
            .receiver_contexts
            .get(closure.body)
            .and_then(Option::as_ref)
            .and_then(|context| context.protocol_result.as_ref())
            .is_some_and(|result| result.meaning == position)
        {
            meanings.0.push(copied_callable(ctx, None, ty, true, node)?);
        } else if !closure.guards.is_empty() {
            let mut copied = copied_predicate_type(ctx, ty, &[], true, node)?;
            meanings.0.push(copied.0.pop().expect("partial meaning"));
        } else {
            meanings.0.push(priced::copied(ctx, ty, node)?);
        }
    }
    if !closure.guards.is_empty() {
        pay(1, node)?;
        pay(
            u64::try_from(closure.captures.len()).unwrap_or(u64::MAX),
            node,
        )?;
        pay(
            u64::try_from(closure.filled.len().saturating_add(args.len()))
                .unwrap_or(u64::MAX),
            node,
        )?;
    }
    let mut filled = closure.filled.clone();
    filled.append(&mut args);
    if ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.input_contract)
        .is_some_and(|entry| {
            closure.guards.iter().any(|guard| {
                guard.entry == entry
                    && guard.spot >= closure.filled.len()
                    && guard.spot < filled.len()
            })
        })
        && !admit_receiver(ctx, closure, &mut filled, node)?
    {
        return Ok(ctx.prelude.bool(false));
    }
    let guards = predicates::copy_guards(ctx, &closure.guards, node)?;
    let input = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.input_contract);
    let jobs = GuardJobs::select(closure, node, |guard| {
        (input == Some(guard.entry)
            && guard.spot >= closure.filled.len()
            && guard.spot < filled.len())
        .then_some(guard.spot)
    })?;
    let mut partial = Closure {
        body: closure.body,
        captures: closure.captures.clone(),
        meanings: std::mem::take(&mut meanings.0),
        filled,
        guards,
    };
    if let Some(owner) = jobs.owner {
        for (index, spot) in jobs.indices {
            let value = &mut partial.filled[spot];
            *value = super::entries::admit_argument(
                ctx,
                &owner.guards[index],
                value.clone(),
                node,
            )?;
        }
    }
    Ok(Value::Function(Rc::new(partial)))
}

/// Admit the assembled receiver before result projection or effectful guards.
pub(in crate::ops) fn admit_receiver(
    ctx: &Ctx,
    closure: &Closure,
    spots: &mut [Value],
    node: usize,
) -> Result<bool, Faulted> {
    if let Some(context) = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
    {
        let mut expected = dispatch::Types(vec![priced::copied(
            ctx,
            &closure.meanings[context.receiver_meaning],
            node,
        )?]);
        let mut row = hir::DispatchRow {
            input_contract: None,
            ty: hir::Type::Unit,
            declared_arity: None,
            receiver: expected.0.pop().expect("receiver witness"),
            receiver_spot: Some(0),
            argument: None,
            target: hir::Implementation::Derived {
                kind: hir::Derived::Default,
                ty: hir::Type::Unit,
            },
        };
        let admitted = priced::unpacked(
            ctx,
            spots,
            0,
            (&row, &[]),
            (
                context.comparison == mir::ReceiverComparison::Eq,
                context.comparison == mir::ReceiverComparison::Cmp,
            ),
            node,
        );
        expected
            .0
            .push(std::mem::replace(&mut row.receiver, hir::Type::Unit));
        return admitted;
    }
    Ok(true)
}

/// Peel only after receiver admission, retaining every discarded type guard.
fn peel_protocol_result(
    projected: &mut dispatch::Types,
    arity: usize,
    node: usize,
) -> Result<(), Faulted> {
    let mut discarded = dispatch::Types::default();
    for _ in 0..arity {
        pay(2, node)?;
        match std::mem::replace(&mut projected.0[0], hir::Type::Unit) {
            hir::Type::Function { parameter, result } => {
                discarded.0.push(*parameter);
                projected.0[0] = *result;
            }
            other => {
                projected.0[0] = other;
                return Err(fail(
                    node,
                    Reason::Defect("the method callable is not known".into()),
                ));
            }
        }
    }
    Ok(())
}

/// Eval/apply: fewer arguments than the closure still needs fill it
/// into a new closure; equal enter its body; more enter with the first
/// and apply the rest to the result. A full call tests its guarded
/// arguments first, the first guard first; a guard past the body's
/// parameters moves to the function the body returns.
///
/// # Errors
///
/// When a guard refutes its argument or the body Faults.
pub fn call_value(
    ctx: &Ctx,
    function: &Value,
    mut args: Vec<Value>,
    node: usize,
) -> Result<Value, Faulted> {
    let Value::Function(closure) = function else {
        unreachable!("a function value, not {function:?}")
    };
    let arity = ctx.program.bodies[closure.body].arity;
    let remaining = arity - closure.filled.len();
    if args.len() < remaining {
        return partial_call(ctx, closure, args, node);
    }
    let mut projected = dispatch::Types::default();
    let protocol = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.protocol_result.as_ref());
    let mut copied = priced_meanings(ctx, closure, protocol, node)?;
    if let Some(result) = protocol {
        projected.0.push(if ctx.charges {
            std::mem::replace(&mut copied.0[result.meaning], hir::Type::Unit)
        } else {
            let ty = &closure.meanings[result.meaning];
            copied_callable(ctx, None, ty, true, node)?
        });
    }
    let rest = args.split_off(remaining);
    let mut spots = closure.filled.clone();
    spots.append(&mut args);
    if !admit_receiver(ctx, closure, &mut spots, node)? {
        return Ok(ctx.prelude.bool(false));
    }
    if let Some(result) = protocol {
        peel_protocol_result(&mut projected, result.arity, node)?;
    }
    let beyond = GuardJobs::select(closure, node, |guard| {
        (guard.spot >= arity).then(|| guard.spot - arity)
    })?;
    admit_arguments(ctx, closure, &mut spots, node)?;
    let mut meanings = dispatch::Types::default();
    let returned = enter_closure(
        ctx,
        closure,
        &spots,
        protocol,
        &mut copied,
        &mut projected,
        &mut meanings,
    )?;
    let returned = match returned {
        Value::Function(closure) if !beyond.is_empty() => {
            let mut closure = copied_guarded_closure(ctx, &closure, node)?;
            append_deferred_guards(ctx, &mut closure, beyond, node)?;
            Value::Function(Rc::new(closure))
        }
        value => value,
    };
    if rest.is_empty() {
        Ok(returned)
    } else {
        call_value(ctx, &returned, rest, node)
    }
}

fn admit_arguments(
    ctx: &Ctx,
    closure: &Rc<Closure>,
    spots: &mut [Value],
    node: usize,
) -> Result<(), Faulted> {
    let input = ctx
        .program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.input_contract);
    let jobs = GuardJobs::select(closure, node, |guard| {
        ((input != Some(guard.entry) || guard.spot >= closure.filled.len())
            && guard.spot < spots.len())
        .then_some(guard.spot)
    })?;
    if let Some(owner) = jobs.owner {
        for (index, spot) in jobs.indices {
            let value = &mut spots[spot];
            *value = super::entries::admit_argument(
                ctx,
                &owner.guards[index],
                value.clone(),
                node,
            )?;
        }
    }
    Ok(())
}

fn enter_closure(
    ctx: &Ctx,
    closure: &Closure,
    spots: &[Value],
    protocol: Option<&mir::ReceiverResult>,
    copied: &mut dispatch::Types,
    projected: &mut dispatch::Types,
    meanings: &mut dispatch::Types,
) -> Result<Value, Faulted> {
    let hidden = if ctx.charges {
        if let Some(result) = protocol {
            copied.0[result.meaning] =
                projected.0.pop().expect("protocol result");
        }
        &copied.0
    } else {
        protocol.map_or_else(
            || &closure.meanings,
            |result| {
                for (position, ty) in closure.meanings.iter().enumerate() {
                    if position == result.meaning {
                        meanings
                            .0
                            .push(projected.0.pop().expect("protocol result"));
                    } else {
                        meanings.0.push(dispatch::copy(ty));
                    }
                }
                &meanings.0
            },
        )
    };
    enter(closure.body, spots, &closure.captures, hidden)
}

/// `call_meanings` at the full price: every witness copied before
/// admission, the checked callable among them; none at the ordinary price.
fn priced_meanings(
    ctx: &Ctx,
    closure: &Closure,
    protocol: Option<&mir::ReceiverResult>,
    node: usize,
) -> Result<dispatch::Types, Faulted> {
    let mut copied = dispatch::Types::default();
    if ctx.charges {
        for (position, ty) in closure.meanings.iter().enumerate() {
            copied.0.push(
                if protocol.is_some_and(|result| result.meaning == position) {
                    copied_callable(ctx, None, ty, true, node)?
                } else {
                    priced::copied(ctx, ty, node)?
                },
            );
        }
    }
    Ok(copied)
}

fn append_deferred_guards(
    ctx: &Ctx,
    closure: &mut Closure,
    beyond: GuardJobs,
    node: usize,
) -> Result<(), Faulted> {
    let filled = closure.filled.len();
    if let Some(owner) = beyond.owner {
        for (index, spot) in beyond.indices {
            let mut guard =
                predicates::copy_guard(ctx, &owner.guards[index], node)?;
            guard.spot = spot.checked_add(filled).ok_or_else(|| {
                fail(node, Reason::Defect("guard spot overflow".into()))
            })?;
            closure.guards.push(guard);
        }
    }
    Ok(())
}
