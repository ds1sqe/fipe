//! Selection and invocation of written members and supplied row targets.
use super::{Ctx, Invoke, Step};
use crate::{
    hir,
    value::{typework, Reason, Value},
};
use alloc::vec::Vec;

/// Call a member's written row on a receiver by its tag, the other
/// arguments before or after it as the row's receiver spot says; the
/// prelude's own rows and a derived row give `None`. `ty` is the
/// receiver's type only a checked machine has (see [`select_member`]).
pub(in crate::vm) fn member_call(
    ctx: &Ctx<'_>,
    member: Option<usize>,
    receiver: &Value,
    others: Vec<Value>,
    ty: Option<&hir::Type>,
) -> Step {
    invoke_step(member_invoke(ctx, member, receiver, others, (None, ty)))
}
pub(super) fn invoke_step(invoke: Result<Option<Invoke>, Reason>) -> Step {
    match invoke {
        Ok(Some(invoke)) => Step::Call(invoke),
        Ok(None) => Step::Fault(Reason::Message(
            "no written member for the value".into(),
        )),
        Err(reason) => Step::Fault(reason),
    }
}

/// Select `member`'s row for `receiver` by `shared`, a type both machines
/// have, or by `checked`, the receiver's type only a checked machine
/// has. The checked machine must pay the ordinary fuel: the selection
/// without `checked` is charged on both, and the refined one runs on
/// work that shares the proof quota but no fuel.
fn select_member(
    ctx: &Ctx<'_>,
    member: usize,
    receiver: &Value,
    (shared, checked): (Option<&hir::Type>, Option<&hir::Type>),
) -> Result<Option<crate::mir::dispatch::Selected>, Reason> {
    let select = |ty, work| {
        super::dispatch::select_for(
            ctx.tables,
            ctx.prelude,
            member,
            ty,
            Some(receiver),
            work,
        )
    };
    let ordinary = select(shared, ctx.work)?;
    let Some(checked) = checked else {
        return Ok(ordinary);
    };
    select(Some(checked), &ctx.work.independent())
}

pub(super) fn member_invoke(
    ctx: &Ctx<'_>,
    member: Option<usize>,
    receiver: &Value,
    args: Vec<Value>,
    ty: (Option<&hir::Type>, Option<&hir::Type>),
) -> Result<Option<Invoke>, Reason> {
    let mut args = crate::value::resource::Values(args);
    let Some(member) = member else {
        return Ok(None);
    };
    let Some(selected) = select_member(ctx, member, receiver, ty)? else {
        return Ok(None);
    };
    let row = &ctx.tables.dispatch[member].rows[selected.row];
    let spot = row.receiver_spot.unwrap_or(0).min(args.0.len());
    ctx.work.allocation(1, 1, 1)?;
    args.0.insert(spot, receiver.clone());
    let eq = Some(member) == ctx.natives.members.eq;
    let cmp = Some(member) == ctx.natives.members.cmp;
    if !super::dispatch::unpack(
        &mut args.0,
        spot,
        row,
        &selected.bindings,
        (eq, cmp),
        ctx.tables,
        ctx.work,
    )? {
        return Ok(Some(Invoke::Value(ctx.prelude.bool(false))));
    }
    // These are the complete callers: comparison/show walks, Len, Concat
    // and Sum Add; Concat has its call's own result.
    // A sort/count walk has no enclosing result, so its fixed scalar is explicit.
    let scalar = if eq {
        Some(ctx.prelude.bool)
    } else if cmp {
        Some(ctx.prelude.ordering)
    } else if Some(member) == ctx.natives.members.show {
        Some(ctx.prelude.string)
    } else if Some(member) == ctx.natives.members.len && ctx.result.is_none() {
        Some(ctx.prelude.integer)
    } else {
        None
    };
    let scalar = scalar
        .map(|identity| {
            identity.ok_or_else(|| {
                Reason::Message("missing supplied member result meaning".into())
            })
        })
        .transpose()?;
    let fixed = hir::Type::Meaning {
        index: scalar.unwrap_or(0),
        arguments: Vec::new(),
    };
    let result = if scalar.is_some() {
        Some(&fixed)
    } else {
        ctx.result
    };
    supplied_target(
        ctx,
        row,
        &selected.bindings,
        core::mem::take(&mut args.0),
        result,
        (member, selected.row),
    )
}

/// Builtin declarations retain intrinsic fallbacks, never recursive interception.
fn supplied(target: &hir::Implementation, ctx: &Ctx<'_>) -> bool {
    matches!(target, hir::Implementation::Definition { .. })
        || matches!(target,hir::Implementation::Declared(op) if ctx.natives.get(*op).is_none())
}
/// Whether `member` has a written row for `receiver`; `ty` as in
/// [`member_call`].
pub(in crate::vm) fn written_presence(
    ctx: &Ctx<'_>,
    member: Option<usize>,
    receiver: &Value,
    ty: Option<&hir::Type>,
) -> Result<Option<()>, Reason> {
    let Some(member) = member else {
        return Ok(None);
    };
    let Some(selected) = select_member(ctx, member, receiver, (None, ty))?
    else {
        return Ok(None);
    };
    Ok(
        supplied(&ctx.tables.dispatch[member].rows[selected.row].target, ctx)
            .then_some(()),
    )
}

/// Invoke a checked row using its caller's actual result, not cached Declaration.ty.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SuppliedRoute {
    Definition,
    Declared,
    Structural,
}

pub fn supplied_route(
    target: &hir::Implementation,
    mut native: impl FnMut(usize) -> Result<bool, Reason>,
) -> Result<SuppliedRoute, Reason> {
    Ok(match target {
        hir::Implementation::Definition { .. } => SuppliedRoute::Definition,
        hir::Implementation::Declared(op) if !native(*op)? => {
            SuppliedRoute::Declared
        }
        _ => SuppliedRoute::Structural,
    })
}

pub(in crate::vm) fn supplied_target(
    ctx: &Ctx<'_>,
    row: &hir::DispatchRow,
    bindings: &[(usize, hir::Type)],
    args: Vec<Value>,
    result: Option<&hir::Type>,
    location: (usize, usize),
) -> Result<Option<Invoke>, Reason> {
    let mut args = crate::value::resource::Values(args);
    let route =
        supplied_route(&row.target, |op| Ok(ctx.natives.get(op).is_some()))?;
    match &row.target {
        hir::Implementation::Definition { index, meanings } => {
            let shape = super::shape::InvocationShape::row(
                location,
                (row, bindings),
                args.0.len(),
                result,
                ctx.has_checked_context(),
                ctx.tables,
                ctx.work,
            )?;
            let mut copied = crate::hir::owned::Forest::default();
            for ty in meanings {
                ctx.work.edges(1)?;
                copied.0.push(typework::substitute_bindings(
                    ty, bindings, ctx.tables, ctx.work,
                )?);
            }
            Ok(Some(
                super::calls::definition_invoke(
                    ctx.program,
                    ctx.globals,
                    *index,
                    core::mem::take(&mut args.0),
                    core::mem::take(&mut copied.0),
                )
                .with_shape(shape),
            ))
        }
        hir::Implementation::Declared(op)
            if route == SuppliedRoute::Declared =>
        {
            let result = result.ok_or_else(|| {
                Reason::Message("missing actual supplied member result".into())
            })?;
            let mut copied = typework::materialize(
                result,
                &[],
                &[],
                ctx.tables,
                ctx.work,
                &mut Ok,
            )?;
            let result = copied.0.pop().expect("supplied result");
            let shape = if ctx.has_checked_context() {
                super::shape::InvocationShape::selected(
                    row,
                    bindings,
                    args.0.len(),
                    result,
                    ctx.tables,
                    &ctx.work.independent(),
                )?
            } else {
                super::shape::InvocationShape::result_only(result)
            };
            Ok(Some(Invoke::Declared {
                declaration: *op,
                args: core::mem::take(&mut args.0),
                shape,
            }))
        }
        _ => Ok(None),
    }
}
