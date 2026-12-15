//! Mapping, chaining and choosing outcomes.
use super::{Ctx, Step};
use crate::value::{resource::Values, Reason, Value};
use crate::vm::{natives::Of, pending::Pending};

pub(super) fn map(args: &mut Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    match &args.0[1] {
        Value::Seq(parts) => ctx.work.allocation(2, parts.len(), 0)?,
        Value::Record(record) if record.constructor == 0 => {
            ctx.work.allocation(3, 2, 1)?;
        }
        _ => (),
    }
    let (function, over) = (args.take(0), args.take(1));
    Ok(Pending::map(function, over))
}

pub(super) fn pure(
    of: Of,
    args: &mut Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    ctx.work.allocation(1, 1, 1)?;
    Ok(Step::Done(match of {
        Of::Result => ctx.prelude.ok(args.take(0)),
        _ => ctx.prelude.just(args.take(0)),
    }))
}

pub(super) fn then(args: &mut Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    match &args.0[1] {
        Value::Record(record) if record.constructor == 0 => {
            ctx.work.allocation(0, 1, 1)?;
            let payload = record.fields[0].clone();
            Ok(Step::Start(Pending::Then(Some((args.take(0), payload)))))
        }
        _ => Ok(Step::Done(args.take(1))),
    }
}

pub(super) fn empty(ctx: &Ctx<'_>) -> Result<Step, Reason> {
    ctx.work.allocation(1, 0, 0)?;
    Ok(Step::Done(ctx.prelude.nothing()))
}

pub(super) fn or(args: &mut Values) -> Value {
    let take = usize::from(
        matches!(&args.0[1], Value::Record(record) if record.constructor == 0),
    );
    args.take(take)
}
