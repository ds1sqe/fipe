//! Sequence operations copied from `vm/immediate/sequences.rs`.
use super::{fail, seq, Ctx, Faulted};
use crate::ops::higher;
use fipe_hir::hir;
use fipe_value::value::{Prelude, Reason, Value};
use std::rc::Rc;

pub(super) fn fold(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let (init, function, over) = (arg(0), arg(1), arg(2));
    higher::fold(ctx, init, &function, &over, node)
}

pub(super) fn filter(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let (function, over) = (arg(0), arg(1));
    higher::filter(ctx, &function, &over, node)
}

pub(super) fn sum(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    higher::sum(ctx, &arg(0), result, node)
}

pub(super) fn count(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    higher::count(ctx, &arg(0), node)
}

pub(super) fn sort(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let (by, desc, over) = (arg(0), arg(1), arg(2));
    higher::sort(ctx, &by, ctx.prelude.is_true(&desc), &over, node)
}

pub(super) fn first(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    Ok(seq(&over)
        .map_err(at)?
        .first()
        .map_or_else(|| prelude.nothing(), |first| prelude.just(first.clone())))
}

pub(super) fn head(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    seq(&over).map_err(at)?.first().cloned().ok_or_else(|| {
        at(Reason::Message(String::from("head of an empty sequence")))
    })
}

pub(super) fn last(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    Ok(seq(&over)
        .map_err(at)?
        .last()
        .map_or_else(|| prelude.nothing(), |last| prelude.just(last.clone())))
}

pub(super) fn nth(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let (position, over) = (arg(0), arg(1));
    let position = match position {
        Value::Int(position) => usize::try_from(position).ok(),
        _ => None,
    };
    let parts = seq(&over).map_err(at)?;
    Ok(position
        .and_then(|position| parts.get(position).cloned())
        .map_or_else(|| prelude.nothing(), |item| prelude.just(item)))
}

pub(super) fn take(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let (count, over) = (arg(0), arg(1));
    let count = match count {
        Value::Int(count) => usize::try_from(count).unwrap_or(0),
        _ => usize::MAX,
    };
    let parts = seq(&over).map_err(at)?;
    Ok(Value::seq(parts.iter().take(count).cloned().collect()))
}

pub(super) fn drop(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let (count, over) = (arg(0), arg(1));
    let count = match count {
        Value::Int(count) => usize::try_from(count).unwrap_or(0),
        _ => usize::MAX,
    };
    let parts = seq(&over).map_err(at)?;
    Ok(Value::seq(parts.iter().skip(count).cloned().collect()))
}

pub(super) fn reverse(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    let parts = seq(&over).map_err(at)?;
    Ok(Value::seq(parts.iter().rev().cloned().collect()))
}

pub(super) fn enumerate(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    let pairs = seq(&over)
        .map_err(at)?
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let index = i64::try_from(index).expect("a position fits");
            Value::Tuple(Rc::new(vec![Value::Int(index), item.clone()]))
        })
        .collect();
    Ok(Value::seq(pairs))
}

pub(super) fn zip(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let (left, right) = (arg(0), arg(1));
    let pairs = seq(&left)
        .map_err(at)?
        .iter()
        .zip(seq(&right).map_err(at)?.iter())
        .map(|(a, b)| Value::Tuple(Rc::new(vec![a.clone(), b.clone()])))
        .collect();
    Ok(Value::seq(pairs))
}

pub(super) fn flatten(
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    let mut joined = Vec::new();
    for inner in seq(&over).map_err(at)?.iter() {
        joined.extend(seq(inner).map_err(at)?.iter().cloned());
    }
    Ok(Value::seq(joined))
}

pub(super) fn collect_results(
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    let over = arg(0);
    Ok(collect(seq(&over).map_err(at)?, prelude))
}

/// The first `Err` of a sequence of results, else `Ok` of the payloads.
fn collect(over: &[Value], prelude: &Prelude) -> Value {
    let mut payloads = Vec::with_capacity(over.len());
    for item in over {
        match item {
            Value::Record(record) if record.constructor == 0 => {
                payloads.push(record.fields[0].clone());
            }
            Value::Record(_) => return item.clone(),
            other => unreachable!("a result, not {other:?}"),
        }
    }
    prelude.ok(Value::seq(payloads))
}
