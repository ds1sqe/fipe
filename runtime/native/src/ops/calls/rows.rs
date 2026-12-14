//! Dispatch and row targets copied from vm/calls/rows.rs and vm/pending/invoke.rs.
use super::{call_value, copied_callable, invoke, native, Invoke};
use crate::{
    ops::{dispatch, fail, pay, priced, walk, Ctx, Faulted, Frame},
    start,
};
use fipe_hir::hir;
use fipe_mir::mir::{self, Callee, Operand, Terminator, Witness};
use fipe_value::value::{Closure, Reason, Value};
use std::rc::Rc;

/// Dispatch the checked call without changing its caller witness or receiver order.
pub(super) fn dispatched(
    ctx: &Ctx,
    frame: &Frame,
    (terminator, mut copied): (&Terminator, dispatch::Types),
    operand: Option<&Value>,
    mut args: Vec<Value>,
    mut result: dispatch::Types,
    node: usize,
) -> Result<Value, Faulted> {
    let program = &ctx.program;
    let Terminator::Call {
        callee: Callee::Dispatch { member, witness },
        args: source_args,
        ..
    } = terminator
    else {
        unreachable!("a dispatch call site")
    };
    // Call.meanings carries the checked caller C for every value
    // dispatch, even when the selected row will not retain it.
    let mut transported = dispatch::Types::default();
    if matches!(witness, Witness::Value(_)) {
        assert!(!copied.0.is_empty(), "checked dispatch callable");
        transported.0.push(copied.0.swap_remove(0));
    }
    let ty = dispatch::Types(match witness {
        Witness::Value(Operand::Local(local)) => {
            vec![frame.local_type_priced(ctx, *local, node)?]
        }
        Witness::Value(_) => Vec::new(),
        Witness::Meaning(ty) => vec![frame.substitute_priced(ctx, ty, node)?],
    });
    let selected = priced::selected(ctx, *member, ty.0.first(), operand, node)?;
    let Some(selected) = selected else {
        let label = ctx.tables().dispatch[*member].label.clone();
        return Err(fail(
            node,
            Reason::Message(format!(
                "no implementation of {label} for the value"
            )),
        ));
    };
    if let Witness::Value(receiver) = witness {
        let mut positions =
            source_args
                .iter()
                .enumerate()
                .filter_map(|(spot, operand)| {
                    (operand == receiver).then_some(spot)
                });
        let from = positions.next().expect("a receiver is an argument");
        assert!(positions.next().is_none(), "a receiver operand is unique");
        if let Some(adapter) =
            program.receiver_adapters.iter().find(|adapter| {
                adapter.member == *member && adapter.row == selected.row
            })
        {
            return adapter_call(
                ctx,
                adapter,
                &selected,
                &mut transported,
                args,
                from,
                node,
            );
        }
        let to = ctx.tables().dispatch[*member].rows[selected.row]
            .receiver_spot
            .expect("a value row has a receiver");
        if from < to {
            args[from..=to].rotate_left(1);
        } else {
            args[to..=from].rotate_right(1);
        }
    }
    row(
        ctx,
        *member,
        &selected,
        args,
        result.0.pop().expect("result"),
        node,
    )
}

/// Keep the selected table borrow and temporary guards through adapter invocation.
fn adapter_call(
    ctx: &Ctx,
    adapter: &mir::ReceiverAdapter,
    selected: &dispatch::Selected,
    transported: &mut dispatch::Types,
    mut args: Vec<Value>,
    from: usize,
    node: usize,
) -> Result<Value, Faulted> {
    let program = &ctx.program;
    let context = program.receiver_contexts[adapter.body]
        .as_ref()
        .expect("adapter context");
    let mut callable = dispatch::Types::default();
    if context.protocol_result.is_some() {
        callable
            .0
            .push(transported.0.pop().expect("transported callable"));
    }
    let tables = ctx.tables();
    let row = &tables.dispatch[adapter.member].rows[selected.row];
    let mut meanings = dispatch::Types(vec![priced::bound(
        ctx,
        &row.receiver,
        &selected.bindings,
        node,
    )?]);
    let mut operation = dispatch::Types::default();
    if let hir::Implementation::Definition { meanings: raw, .. } = &row.target {
        for ty in raw {
            operation
                .0
                .push(priced::bound(ctx, ty, &selected.bindings, node)?);
        }
    } else {
        let end = context
            .protocol_result
            .as_ref()
            .map_or(program.bodies[adapter.body].hidden.len(), |result| {
                result.meaning
            });
        let hidden = &program.bodies[adapter.body].hidden[1..end];
        for id in &context.input_parameters {
            pay(
                u64::try_from(selected.bindings.len()).unwrap_or(u64::MAX),
                node,
            )?;
            if !selected.bindings.iter().any(|(bound, _)| bound == id) {
                return Err(fail(
                    node,
                    Reason::Host("missing predicate witness".into()),
                ));
            }
        }
        pay(u64::try_from(hidden.len()).unwrap_or(u64::MAX), node)?;
        for id in hidden.iter().copied() {
            operation.0.push(priced::bound(
                ctx,
                &hir::Type::Parameter(id),
                &selected.bindings,
                node,
            )?);
        }
    }
    pay(u64::try_from(operation.0.len()).unwrap_or(u64::MAX), node)?;
    meanings.0.append(&mut operation.0);
    if context.protocol_result.is_some() {
        pay(1, node)?;
        meanings.0.push(callable.0.pop().expect("checked callable"));
    }
    args[..=from].rotate_right(1);
    let function = super::entries::receiver_closure(
        ctx,
        Closure {
            body: adapter.body,
            captures: Vec::new(),
            meanings: std::mem::take(&mut meanings.0),
            filled: Vec::new(),
            guards: Vec::new(),
        },
        node,
    )?;
    call_value(ctx, &function, args, node)
}

/// A selected row's target with the arguments in hand.
fn row(
    ctx: &Ctx,
    member: usize,
    selected: &dispatch::Selected,
    mut args: Vec<Value>,
    result: hir::Type,
    node: usize,
) -> Result<Value, Faulted> {
    let mut result = dispatch::Types(vec![result]);
    let eq = ctx.natives.members.eq == Some(member);
    let cmp = ctx.natives.members.cmp == Some(member);
    let (target, receiver_spot, unpacked) = {
        let tables = ctx.tables();
        let row = &tables.dispatch[member].rows[selected.row];
        let unpacked = priced::unpacked(
            ctx,
            &mut args,
            row.receiver_spot.unwrap_or(0),
            (row, &selected.bindings),
            (eq, cmp),
            node,
        );
        (row.target.clone(), row.receiver_spot, unpacked)
    };
    if !unpacked? {
        return Ok(ctx.prelude.bool(false));
    }
    match target {
        hir::Implementation::Field(index) => {
            let receiver = args.remove(receiver_spot.unwrap_or(0));
            let value = super::field(&receiver, index);
            if args.is_empty() {
                Ok(value)
            } else {
                call_value(ctx, &value, args, node)
            }
        }
        hir::Implementation::Declared(declaration) => {
            native(ctx, (declaration, None), args, result.0.pop(), node)
        }
        hir::Implementation::Derived { kind, ty } => {
            let ty = priced::bound(ctx, &ty, &selected.bindings, node)?;
            walk::derived(ctx, kind, args, ty, node)
        }
        hir::Implementation::Definition { index, meanings } => {
            let mut copied = dispatch::Types::default();
            for ty in &meanings {
                copied.0.push(priced::bound(
                    ctx,
                    ty,
                    &selected.bindings,
                    node,
                )?);
            }
            let call = definition_invoke(
                ctx,
                index,
                args,
                std::mem::take(&mut copied.0),
            );
            invoke(ctx, call, node)
        }
    }
}

/// Supplied rows exclude intrinsic declarations and derived fallbacks.
pub(in crate::ops) fn supplied(
    ctx: &Ctx,
    target: &hir::Implementation,
) -> bool {
    matches!(target, hir::Implementation::Definition { .. })
        || matches!(target, hir::Implementation::Declared(op) if ctx.natives.get(*op).is_none())
}

/// A supplied row uses the caller's actual result, never a cached signature.
pub(in crate::ops) fn supplied_target(
    ctx: &Ctx,
    target: &hir::Implementation,
    bindings: &[(usize, hir::Type)],
    args: Vec<Value>,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Option<Invoke>, Faulted> {
    match target {
        hir::Implementation::Definition { index, meanings } => {
            let mut copied = dispatch::Types::default();
            for ty in meanings {
                copied.0.push(priced::bound(ctx, ty, bindings, node)?);
            }
            Ok(Some(definition_invoke(
                ctx,
                *index,
                args,
                std::mem::take(&mut copied.0),
            )))
        }
        hir::Implementation::Declared(declaration)
            if ctx.natives.get(*declaration).is_none() =>
        {
            let result = result.ok_or_else(|| {
                fail(
                    node,
                    Reason::Message(
                        "missing actual supplied member result".into(),
                    ),
                )
            })?;
            let result = dispatch::Types(vec![copied_callable(
                ctx, None, result, true, node,
            )?]);
            Ok(Some(Invoke::Declared {
                declaration: *declaration,
                args,
                result,
            }))
        }
        _ => Ok(None),
    }
}

/// How a definition row runs: its body with the arguments, or its
/// stored value applied to them (a member written as a value).
pub fn definition_invoke(
    ctx: &Ctx,
    index: usize,
    args: Vec<Value>,
    meanings: Vec<hir::Type>,
) -> Invoke {
    let mut meanings = dispatch::Types(meanings);
    if let Some(body) = ctx.program.definitions[index] {
        if args.len() != ctx.program.bodies[body].arity {
            return Invoke::Function(
                Value::Function(Rc::new(Closure {
                    body,
                    captures: Vec::new(),
                    meanings: std::mem::take(&mut meanings.0),
                    filled: Vec::new(),
                    guards: Vec::new(),
                })),
                args,
            );
        }
        return Invoke::Body {
            body,
            args,
            meanings,
        };
    }
    let stored = start::with(|state| state.globals.get(index).cloned());
    // Generic values need each use's witnesses; monomorphic ones share
    // the same global slot as a statically selected read.
    if let (Some(None) | None, Some(body)) =
        (&stored, ctx.program.globals[index])
    {
        if args.is_empty() {
            let tables = ctx.tables();
            let definition = &tables.definitions[index];
            if definition.parameters.is_empty() && definition.hidden.is_empty()
            {
                return Invoke::Global(index);
            }
            return Invoke::Body {
                body,
                args,
                meanings,
            };
        }
    }
    let value = stored
        .flatten()
        .unwrap_or_else(|| panic!("definition {index} has a body or a value"));
    if args.is_empty() {
        Invoke::Value(value)
    } else {
        Invoke::Function(value, args)
    }
}
