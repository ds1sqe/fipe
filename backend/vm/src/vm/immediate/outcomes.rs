//! Mapping, chaining and choosing outcomes.
use super::{Ctx, Native, Step};
use crate::value::{resource::Values, Reason, Value};
use crate::vm::{natives::Of, pending::Pending};

pub(super) fn outcome(
    native: Native,
    args: &mut Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Map => {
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
        Native::Pure(of) => {
            ctx.work.allocation(1, 1, 1)?;
            done(match of {
                Of::Result => prelude.ok(args.take(0)),
                _ => prelude.just(args.take(0)),
            })
        }
        Native::Then => match &args.0[1] {
            Value::Record(record) if record.constructor == 0 => {
                ctx.work.allocation(0, 1, 1)?;
                let payload = record.fields[0].clone();
                Ok(Step::Start(Pending::Then(Some((args.take(0), payload)))))
            }
            _ => done(args.take(1)),
        },
        Native::Empty => {
            ctx.work.allocation(1, 0, 0)?;
            done(prelude.nothing())
        }
        Native::Or => {
            let take = usize::from(
                matches!(&args.0[1], Value::Record(record) if record.constructor == 0),
            );
            done(args.take(take))
        }
        _ => unreachable!(),
    }
}
