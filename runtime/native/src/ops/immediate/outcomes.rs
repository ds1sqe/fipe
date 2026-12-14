//! Outcome operations copied from `vm/immediate/outcomes.rs`.
use super::{Ctx, Faulted, Native};
use crate::ops::{calls, higher, natives::Of};
use fipe_value::value::Value;

pub(super) fn outcome(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let prelude = &*ctx.prelude;
    match native {
        Native::Map => {
            let (function, over) = (arg(0), arg(1));
            higher::map(ctx, &function, over, node)
        }
        Native::Pure(of) => Ok(match of {
            Of::Result => prelude.ok(arg(0)),
            _ => prelude.just(arg(0)),
        }),
        Native::Then => {
            let (function, over) = (arg(0), arg(1));
            match &over {
                Value::Record(record) if record.constructor == 0 => {
                    let payload = record.fields[0].clone();
                    calls::call_value(ctx, &function, vec![payload], node)
                }
                _ => Ok(over),
            }
        }
        Native::Empty => Ok(prelude.nothing()),
        Native::Or => {
            let (other, this) = (arg(0), arg(1));
            Ok(match &this {
                Value::Record(record) if record.constructor == 0 => this,
                _ => other,
            })
        }
        _ => unreachable!(),
    }
}
