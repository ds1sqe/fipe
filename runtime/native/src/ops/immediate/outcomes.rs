//! Outcome operations copied from `vm/immediate/outcomes.rs`.
use super::{Ctx, Faulted};
use crate::ops::{calls, higher, natives::Of};
use fipe_value::value::{Prelude, Value};

pub(super) fn map(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let (function, over) = (arg(0), arg(1));
    higher::map(ctx, &function, over, node)
}

pub(super) fn pure(
    of: Of,
    arg: &mut impl FnMut(usize) -> Value,
    prelude: &Prelude,
) -> Value {
    match of {
        Of::Result => prelude.ok(arg(0)),
        _ => prelude.just(arg(0)),
    }
}

pub(super) fn then(
    arg: &mut impl FnMut(usize) -> Value,
    ctx: &Ctx,
    node: usize,
) -> Result<Value, Faulted> {
    let (function, over) = (arg(0), arg(1));
    match &over {
        Value::Record(record) if record.constructor == 0 => {
            let payload = record.fields[0].clone();
            calls::call_value(ctx, &function, vec![payload], node)
        }
        _ => Ok(over),
    }
}

pub(super) fn or(arg: &mut impl FnMut(usize) -> Value) -> Value {
    let (other, this) = (arg(0), arg(1));
    match &this {
        Value::Record(record) if record.constructor == 0 => this,
        _ => other,
    }
}
