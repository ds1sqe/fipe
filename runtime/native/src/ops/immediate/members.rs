//! Structural and written members copied from `vm/immediate/members.rs`.
use super::{leaf, Ctx, Faulted};
use crate::ops::{calls, walk};
use fipe_hir::hir;
use fipe_value::value::{structural, text, Value};

#[derive(Clone, Copy)]
pub(super) enum Comparison {
    Eq,
    Cmp,
}

pub(super) fn compare(
    op: Comparison,
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let prelude = &*ctx.prelude;
    let (other, this) = (arg(0), arg(1));
    if leaf(&this) && leaf(&other) {
        return Ok(match op {
            Comparison::Eq => prelude.bool(structural::eq(&this, &other)),
            Comparison::Cmp => prelude.ordering(structural::cmp(&this, &other)),
        });
    }
    match op {
        Comparison::Eq => walk::eq(ctx, this, other, node),
        Comparison::Cmp => walk::cmp(ctx, this, other, node),
    }
}

pub(super) fn show(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let value = arg(0);
    if leaf(&value) {
        return Ok(Value::text(&structural::show(&value, &ctx.tables())));
    }
    walk::show(ctx, value, node)
}

pub(super) fn len(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    let value = arg(0);
    match &value {
        Value::Text(_) => Ok(text::len(&value)),
        Value::Seq(parts) => {
            Ok(Value::Int(i64::try_from(parts.len()).expect("fits")))
        }
        // Any other value's meaning claims `Len` by a program's
        // member.
        _ => {
            let member = ctx.natives.members.len;
            let call = walk::member_call(
                ctx,
                member,
                &value,
                None,
                vec![],
                result,
                node,
            );
            calls::invoke(ctx, call?, node)
        }
    }
}

pub(super) fn concat(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    // `other: Self -> (self: Self)`: the receiver is spot 1.
    let (other, this) = (arg(0), arg(1));
    Ok(match (&this, &other) {
        (Value::Text(_), Value::Text(_)) => text::concat(&this, &other),
        (Value::Seq(a), Value::Seq(b)) => {
            let mut joined = Vec::with_capacity(a.len() + b.len());
            joined.extend(a.iter().cloned());
            joined.extend(b.iter().cloned());
            Value::seq(joined)
        }
        // Any other value's meaning claims `Concat` by a program's
        // member.
        _ => {
            let member = ctx.natives.members.concat;
            let call = walk::member_call(
                ctx,
                member,
                &this,
                None,
                vec![other],
                result,
                node,
            );
            return calls::invoke(ctx, call?, node);
        }
    })
}
