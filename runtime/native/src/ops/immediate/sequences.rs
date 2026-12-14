//! Sequence operations copied from `vm/immediate/sequences.rs`.
use super::{fail, seq, Ctx, Faulted, Native};
use crate::ops::higher;
use fipe_hir::hir;
use fipe_value::value::{Prelude, Reason, Value};
use std::rc::Rc;

pub(super) fn sequence_callbacks(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    let prelude = &*ctx.prelude;
    match native {
        Native::Fold => {
            let (init, function, over) = (arg(0), arg(1), arg(2));
            higher::fold(ctx, init, &function, &over, node)
        }
        Native::Filter => {
            let (function, over) = (arg(0), arg(1));
            higher::filter(ctx, &function, &over, node)
        }
        Native::Sum => higher::sum(ctx, &arg(0), result, node),
        Native::Count => higher::count(ctx, &arg(0), node),
        Native::Sort => {
            let (by, desc, over) = (arg(0), arg(1), arg(2));
            higher::sort(ctx, &by, prelude.is_true(&desc), &over, node)
        }
        _ => unreachable!(),
    }
}

pub(super) fn sequence_access(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    match native {
        Native::First => {
            let over = arg(0);
            Ok(seq(&over).map_err(at)?.first().map_or_else(
                || prelude.nothing(),
                |first| prelude.just(first.clone()),
            ))
        }
        Native::Head => {
            let over = arg(0);
            seq(&over).map_err(at)?.first().cloned().ok_or_else(|| {
                at(Reason::Message(String::from("head of an empty sequence")))
            })
        }
        Native::Take => {
            let (count, over) = (arg(0), arg(1));
            let count = match count {
                Value::Int(count) => usize::try_from(count).unwrap_or(0),
                _ => usize::MAX,
            };
            let parts = seq(&over).map_err(at)?;
            Ok(Value::seq(parts.iter().take(count).cloned().collect()))
        }
        Native::Drop => {
            let (count, over) = (arg(0), arg(1));
            let count = match count {
                Value::Int(count) => usize::try_from(count).unwrap_or(0),
                _ => usize::MAX,
            };
            let parts = seq(&over).map_err(at)?;
            Ok(Value::seq(parts.iter().skip(count).cloned().collect()))
        }
        Native::Last => {
            let over = arg(0);
            Ok(seq(&over).map_err(at)?.last().map_or_else(
                || prelude.nothing(),
                |last| prelude.just(last.clone()),
            ))
        }
        Native::Nth => {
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
        _ => unreachable!(),
    }
}

pub(super) fn reshape_sequence(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    match native {
        Native::Flatten => {
            let over = arg(0);
            let mut joined = Vec::new();
            for inner in seq(&over).map_err(at)?.iter() {
                joined.extend(seq(inner).map_err(at)?.iter().cloned());
            }
            Ok(Value::seq(joined))
        }
        Native::Collect => {
            let over = arg(0);
            Ok(collect(seq(&over).map_err(at)?, prelude))
        }
        Native::Reverse => {
            let over = arg(0);
            let parts = seq(&over).map_err(at)?;
            Ok(Value::seq(parts.iter().rev().cloned().collect()))
        }
        Native::Enumerate => {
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
        Native::Zip => {
            let (left, right) = (arg(0), arg(1));
            let pairs = seq(&left)
                .map_err(at)?
                .iter()
                .zip(seq(&right).map_err(at)?.iter())
                .map(|(a, b)| Value::Tuple(Rc::new(vec![a.clone(), b.clone()])))
                .collect();
            Ok(Value::seq(pairs))
        }
        _ => unreachable!(),
    }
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
