//! Sequence callbacks, element access and transformations.
use super::{seq, Ctx, Step};
use crate::value::{resource::Values, Reason, Value};
use crate::vm::{
    order::{Count, Sort},
    pending::Pending,
};
use alloc::{rc::Rc, string::String, vec::Vec};

pub(super) fn fold(args: &mut Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    ctx.work.allocation(1, 1, 1)?;
    let (init, function) = (args.take(0), args.take(1));
    Pending::fold(init, function, &args.0[2])
}

pub(super) fn filter(args: &mut Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    ctx.work.allocation(2, seq(&args.0[1])?.len(), 1)?;
    let function = args.take(0);
    Pending::filter(function, &args.0[1])
}

pub(super) fn sum(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    ctx.work.allocation(1, 1, 1)?;
    Pending::sum(&args.0[0])
}

pub(super) fn count(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    ctx.work.allocation(1, 1, 1)?;
    Count::start(&args.0[0])
}

pub(super) fn sort(args: &mut Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    if ctx.work.is_bounded() {
        let count = seq(&args.0[2])?.len();
        ctx.work.allocation(
            4,
            ctx.work.product(count, 3)?,
            ctx.work.product(count, 2)?,
        )?;
    }
    let desc = prelude.is_true(&args.0[1]);
    let by = args.take(0);
    Sort::start(by, desc, &args.0[2])
}

pub(super) fn first(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    ctx.work.allocation(1, 1, 1)?;
    Ok(Step::Done(seq(&args.0[0])?.first().map_or_else(
        || prelude.nothing(),
        |first| prelude.just(first.clone()),
    )))
}

pub(super) fn head(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    if seq(&args.0[0])?.is_empty() {
        ctx.work.allocation(1, 25, 25)?;
    }
    seq(&args.0[0])?.first().cloned().map_or_else(
        || Err(Reason::Message(String::from("head of an empty sequence"))),
        |value| Ok(Step::Done(value)),
    )
}

pub(super) fn last(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    ctx.work.allocation(1, 1, 1)?;
    Ok(Step::Done(seq(&args.0[0])?.last().map_or_else(
        || prelude.nothing(),
        |last| prelude.just(last.clone()),
    )))
}

pub(super) fn nth(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    ctx.work.allocation(1, 1, 1)?;
    let at = match &args.0[0] {
        Value::Int(at) => usize::try_from(*at).ok(),
        _ => None,
    };
    let parts = seq(&args.0[1])?;
    Ok(Step::Done(
        at.and_then(|at| parts.get(at).cloned())
            .map_or_else(|| prelude.nothing(), |item| prelude.just(item)),
    ))
}

#[derive(Clone, Copy)]
pub(super) enum Slice {
    Take,
    Drop,
}

pub(super) fn slice(
    op: Slice,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let over = &args.0[1];
    let count = match &args.0[0] {
        Value::Int(count) => usize::try_from(*count).unwrap_or(0),
        _ => usize::MAX,
    };
    let parts = seq(over)?;
    let count = count.min(parts.len());
    let parts = match op {
        Slice::Take => &parts[..count],
        Slice::Drop => &parts[count..],
    };
    ctx.work.allocation(1, parts.len(), parts.len())?;
    Ok(Step::Done(Value::seq(parts.to_vec())))
}

pub(super) fn reverse(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let parts = seq(&args.0[0])?;
    ctx.work.allocation(1, parts.len(), parts.len())?;
    Ok(Step::Done(Value::seq(
        parts.iter().rev().cloned().collect(),
    )))
}

#[derive(Clone, Copy)]
pub(super) enum Pair {
    Enumerate,
    Zip,
}

pub(super) fn pair(
    op: Pair,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let left = seq(&args.0[0])?;
    let count = match op {
        Pair::Zip => left.len().min(seq(&args.0[1])?.len()),
        Pair::Enumerate => left.len(),
    };
    if ctx.work.is_bounded() {
        ctx.work.allocation(
            ctx.work.sum(count, 1)?,
            ctx.work.product(count, 3)?,
            count,
        )?;
    }
    let pairs = match op {
        Pair::Enumerate => left
            .iter()
            .enumerate()
            .map(|(index, item)| {
                Value::Tuple(Rc::new(alloc::vec![
                    Value::Int(i64::try_from(index).expect("a position fits")),
                    item.clone()
                ]))
            })
            .collect(),
        Pair::Zip => left
            .iter()
            .zip(seq(&args.0[1])?.iter())
            .map(|(a, b)| {
                Value::Tuple(Rc::new(alloc::vec![a.clone(), b.clone()]))
            })
            .collect(),
    };
    Ok(Step::Done(Value::seq(pairs)))
}

pub(super) fn flatten(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let over = seq(&args.0[0])?;
    if ctx.work.is_bounded() {
        ctx.work.proof(
            u64::try_from(over.len()).map_err(|_| ctx.work.overflow())?,
        )?;
        let mut count = 0;
        for inner in over.iter() {
            count = ctx.work.sum(count, seq(inner)?.len())?;
        }
        ctx.work
            .allocation(1, count, ctx.work.sum(count, over.len())?)?;
    }
    let mut joined = Vec::new();
    for inner in over.iter() {
        joined.extend(seq(inner)?.iter().cloned());
    }
    Ok(Step::Done(Value::seq(joined)))
}

pub(super) fn collect_results(
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let parts = seq(&args.0[0])?;
    let count = parts.len();
    ctx.work.allocation(2, ctx.work.sum(count, 1)?, count)?;
    Ok(Step::Done(collect(parts, prelude)))
}

/// The first `Err` of a sequence of results, else `Ok` of the payloads.
fn collect(over: &[Value], prelude: &crate::value::Prelude) -> Value {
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
