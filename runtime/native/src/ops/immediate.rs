//! What each native does, copied from `backend/vm/src/vm/immediate.rs`: the
//! value at once, or for a native that calls back into the program (`map`, a
//! walk meeting a written member), the rewrite in `higher` or `walk` that calls
//! machine code for each value it needs.
use super::{
    dispatch, fail,
    natives::{self, Native},
    priced, Ctx, Faulted,
};
use fipe_hir::hir;
use fipe_value::value::{text, Reason, Value};
use std::rc::Rc;

mod construction;
mod members;
mod numbers;
mod outcomes;
mod sequences;
mod strings;

/// The parts of a prelude list function's argument; a written `Items`
/// value a generic function passed on Faults.
pub fn seq(value: &Value) -> Result<&Rc<Vec<Value>>, Reason> {
    match value {
        Value::Seq(parts) => Ok(parts),
        _ => Err(Reason::Message(String::from(text::WRITTEN_ITEMS))),
    }
}

pub const fn is_float(value: &Value) -> bool {
    matches!(value, Value::F32(_) | Value::F64(_))
}

/// Whether a value is a leaf no written member can be met under
/// (`backend/vm/src/vm/step.rs`).
pub const fn leaf(value: &Value) -> bool {
    !matches!(
        value,
        Value::Resource(_)
            | Value::Record(_)
            | Value::Seq(_)
            | Value::Tuple(_)
            | Value::Packed(_)
    )
}

/// A native with its arguments at `node`, `result` its call's result
/// type: the value.
pub fn immediate(
    ctx: &Ctx,
    native: Native,
    mut args: Vec<Value>,
    result: Option<&hir::Type>,
    node: usize,
) -> Result<Value, Faulted> {
    let prelude = &*ctx.prelude;
    let mut arg =
        |index: usize| std::mem::replace(&mut args[index], Value::Unit);
    let at = |reason: Reason| fail(node, reason);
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
        | Native::Hypot => numbers::numeric_ops(native, &mut arg, node),
        Native::Eq | Native::Cmp | Native::Show => {
            members::structural(native, &mut arg, ctx, node)
        }
        Native::Len => members::len(&mut arg, ctx, result, node),
        Native::Concat => members::concat(&mut arg, ctx, result, node),
        Native::Literal(_)
        | Native::Read(_)
        | Native::Zero(_)
        | Native::Default(_) => {
            construction::construct(native, &mut arg, ctx, result, node)
        }
        Native::Map
        | Native::Pure(_)
        | Native::Then
        | Native::Empty
        | Native::Or => outcomes::outcome(native, &mut arg, ctx, node),
        Native::Fold
        | Native::Filter
        | Native::Sum
        | Native::Count
        | Native::Sort => {
            sequences::sequence_callbacks(native, &mut arg, ctx, result, node)
        }
        Native::First
        | Native::Head
        | Native::Last
        | Native::Nth
        | Native::Take
        | Native::Drop => {
            sequences::sequence_access(native, &mut arg, prelude, node)
        }
        Native::Reverse
        | Native::Enumerate
        | Native::Zip
        | Native::Flatten
        | Native::Collect => {
            sequences::reshape_sequence(native, &mut arg, prelude, node)
        }
        Native::Bytes | Native::Utf8 | Native::Lower | Native::Upper => {
            Ok(strings::text_conversion(native, &mut arg, prelude))
        }
        Native::Lines | Native::Words | Native::Split | Native::Join => {
            strings::text_parts(native, &mut arg, node)
        }
        Native::Contains
        | Native::StartsWith
        | Native::EndsWith
        | Native::Replace => {
            Ok(strings::text_search(native, &mut arg, prelude))
        }
        Native::Not => Ok(prelude.bool(!prelude.is_true(&arg(0)))),
        Native::Fault => {
            let Value::Text(message) = arg(0) else {
                unreachable!("text")
            };
            Err(at(Reason::Message(String::clone(&message))))
        }
        Native::Log | Native::Sequence | Native::To => Ok(arg(0)),
        Native::Try => Ok(prelude.ok(arg(0))),
    }
}
