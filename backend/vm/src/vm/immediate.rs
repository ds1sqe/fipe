//! The natives that answer at once, and the first move of those that
//! call back: the value, or the state their frame starts in.
use super::{
    dispatch,
    natives::{self, Ctx, Native, Step},
    pending, step,
};
use crate::value::{text, Reason, Value};
use alloc::{rc::Rc, string::String, vec::Vec};

mod construction;
mod members;
mod numbers;
mod outcomes;
mod sequences;
mod strings;

pub(super) use members::{equal_leaf, order_leaf};
pub(super) use numbers::arithmetic;

/// The parts of a prelude list function's argument. Inference refuses a
/// written `Items` claim at a prelude word, but a generic `Items<a> c`
/// function can still pass one on: that Faults here.
pub(super) fn seq(value: &Value) -> Result<&Rc<Vec<Value>>, Reason> {
    match value {
        Value::Seq(parts) => Ok(parts),
        _ => Err(Reason::Message(String::from(text::WRITTEN_ITEMS))),
    }
}

pub(super) const fn is_float(value: &Value) -> bool {
    matches!(value, Value::F32(_) | Value::F64(_))
}

/// A native with its arguments: the value, or the frame to start.
pub(super) fn immediate(
    native: Native,
    args: Vec<Value>,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let mut args = crate::value::resource::Values(args);
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Add
        | Native::Sub
        | Native::Mul
        | Native::Div
        | Native::Rem
        | Native::Round
        | Native::Trunc
        | Native::Floor
        | Native::Ceil
        | Native::Sqrt
        | Native::Sin
        | Native::Cos
        | Native::Atan2
        | Native::Hypot => numbers::numeric_ops(native, &mut args, ctx),
        Native::Eq | Native::Cmp | Native::Show => {
            members::structural(native, &mut args, ctx)
        }
        Native::Len => members::len(&args, ctx),
        Native::Concat => members::concat(&args, ctx),
        Native::Literal(_)
        | Native::Read(_)
        | Native::Zero(_)
        | Native::Default(_) => construction::construct(native, &args, ctx),
        Native::Map
        | Native::Pure(_)
        | Native::Then
        | Native::Empty
        | Native::Or => outcomes::outcome(native, &mut args, ctx),
        Native::Fold
        | Native::Filter
        | Native::Sum
        | Native::Count
        | Native::Sort => sequences::sequence_callbacks(native, &mut args, ctx),
        Native::First
        | Native::Head
        | Native::Last
        | Native::Nth
        | Native::Take
        | Native::Drop => sequences::sequence_access(native, &args, ctx),
        Native::Reverse
        | Native::Enumerate
        | Native::Zip
        | Native::Flatten
        | Native::Collect => sequences::reshape_sequence(native, &args, ctx),
        Native::Bytes | Native::Utf8 | Native::Lower | Native::Upper => {
            strings::text_conversion(native, &args, ctx)
        }
        Native::Lines | Native::Words | Native::Split | Native::Join => {
            strings::text_parts(native, &args, ctx)
        }
        Native::Contains
        | Native::StartsWith
        | Native::EndsWith
        | Native::Replace => strings::text_search(native, &args, ctx),
        Native::Not => {
            ctx.work.allocation(1, 0, 1)?;
            done(prelude.bool(!prelude.is_true(&args.0[0])))
        }
        Native::Fault => {
            let message = string(&args.0[0]);
            ctx.work.allocation(1, message.len(), message.len())?;
            Err(Reason::Message(String::from(message)))
        }
        Native::Log | Native::Sequence | Native::To => done(args.take(0)),
        Native::Try => {
            ctx.work.allocation(1, 1, 1)?;
            done(prelude.ok(args.take(0)))
        }
    }
}

fn limbs(value: &Value) -> usize {
    match value {
        Value::Big(big) => big.magnitude.bit_length().div_ceil(64),
        Value::Int(_) => 1,
        _ => unreachable!("integer"),
    }
}
fn string(value: &Value) -> &str {
    let Value::Text(text) = value else {
        unreachable!("text")
    };
    text
}
