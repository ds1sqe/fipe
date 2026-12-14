//! Sequence callbacks, element access and transformations.
use super::{seq, Ctx, Native, Step};
use crate::value::{resource::Values, Reason, Value};
use crate::vm::{
    order::{Count, Sort},
    pending::Pending,
};
use alloc::{rc::Rc, string::String, vec::Vec};

pub(super) fn sequence_callbacks(
    native: Native,
    args: &mut Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    match native {
        Native::Fold => {
            ctx.work.allocation(1, 1, 1)?;
            let (init, function) = (args.take(0), args.take(1));
            Pending::fold(init, function, &args.0[2])
        }
        Native::Filter => {
            ctx.work.allocation(2, seq(&args.0[1])?.len(), 1)?;
            let function = args.take(0);
            Pending::filter(function, &args.0[1])
        }
        Native::Sum => {
            ctx.work.allocation(1, 1, 1)?;
            Pending::sum(&args.0[0])
        }
        Native::Count => {
            ctx.work.allocation(1, 1, 1)?;
            Count::start(&args.0[0])
        }
        Native::Sort => {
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
        _ => unreachable!(),
    }
}

pub(super) fn sequence_access(
    native: Native,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::First => {
            ctx.work.allocation(1, 1, 1)?;
            done(seq(&args.0[0])?.first().map_or_else(
                || prelude.nothing(),
                |first| prelude.just(first.clone()),
            ))
        }
        Native::Head => {
            if seq(&args.0[0])?.is_empty() {
                ctx.work.allocation(1, 25, 25)?;
            }
            seq(&args.0[0])?.first().cloned().map_or_else(
                || {
                    Err(Reason::Message(String::from(
                        "head of an empty sequence",
                    )))
                },
                done,
            )
        }
        Native::Take | Native::Drop => {
            let over = &args.0[1];
            let count = match &args.0[0] {
                Value::Int(count) => usize::try_from(*count).unwrap_or(0),
                _ => usize::MAX,
            };
            let parts = seq(over)?;
            let count = count.min(parts.len());
            let parts = if native == Native::Take {
                &parts[..count]
            } else {
                &parts[count..]
            };
            ctx.work.allocation(1, parts.len(), parts.len())?;
            done(Value::seq(parts.to_vec()))
        }
        Native::Last => {
            ctx.work.allocation(1, 1, 1)?;
            done(seq(&args.0[0])?.last().map_or_else(
                || prelude.nothing(),
                |last| prelude.just(last.clone()),
            ))
        }
        Native::Nth => {
            ctx.work.allocation(1, 1, 1)?;
            let at = match &args.0[0] {
                Value::Int(at) => usize::try_from(*at).ok(),
                _ => None,
            };
            let parts = seq(&args.0[1])?;
            done(
                at.and_then(|at| parts.get(at).cloned()).map_or_else(
                    || prelude.nothing(),
                    |item| prelude.just(item),
                ),
            )
        }
        _ => unreachable!(),
    }
}

pub(super) fn reshape_sequence(
    native: Native,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Flatten => {
            let over = seq(&args.0[0])?;
            if ctx.work.is_bounded() {
                ctx.work.proof(
                    u64::try_from(over.len())
                        .map_err(|_| ctx.work.overflow())?,
                )?;
                let mut count = 0;
                for inner in over.iter() {
                    count = ctx.work.sum(count, seq(inner)?.len())?;
                }
                ctx.work.allocation(
                    1,
                    count,
                    ctx.work.sum(count, over.len())?,
                )?;
            }
            let mut joined = Vec::new();
            for inner in over.iter() {
                joined.extend(seq(inner)?.iter().cloned());
            }
            done(Value::seq(joined))
        }
        Native::Collect => {
            let parts = seq(&args.0[0])?;
            let count = parts.len();
            ctx.work.allocation(2, ctx.work.sum(count, 1)?, count)?;
            done(collect(parts, prelude))
        }
        Native::Reverse => {
            let parts = seq(&args.0[0])?;
            ctx.work.allocation(1, parts.len(), parts.len())?;
            done(Value::seq(parts.iter().rev().cloned().collect()))
        }
        Native::Enumerate | Native::Zip => {
            let left = seq(&args.0[0])?;
            let count = if native == Native::Zip {
                left.len().min(seq(&args.0[1])?.len())
            } else {
                left.len()
            };
            if ctx.work.is_bounded() {
                ctx.work.allocation(
                    ctx.work.sum(count, 1)?,
                    ctx.work.product(count, 3)?,
                    count,
                )?;
            }
            let pairs = if native == Native::Enumerate {
                left.iter()
                    .enumerate()
                    .map(|(index, item)| {
                        Value::Tuple(Rc::new(alloc::vec![
                            Value::Int(
                                i64::try_from(index).expect("a position fits")
                            ),
                            item.clone()
                        ]))
                    })
                    .collect()
            } else {
                left.iter()
                    .zip(seq(&args.0[1])?.iter())
                    .map(|(a, b)| {
                        Value::Tuple(Rc::new(alloc::vec![a.clone(), b.clone()]))
                    })
                    .collect()
            };
            done(Value::seq(pairs))
        }
        _ => unreachable!(),
    }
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
