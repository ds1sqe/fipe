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
use fipe_value::value::{float, text, Reason, Value};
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

/// Whether `value` is no NaN and no infinity.
pub(super) const fn finite(value: &Value) -> bool {
    match value {
        Value::F32(n) => n.is_finite(),
        Value::F64(n) => n.is_finite(),
        _ => true,
    }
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
    use members::Comparison;
    use numbers::Binary;

    let prelude = &*ctx.prelude;
    let mut arg =
        |index: usize| std::mem::replace(&mut args[index], Value::Unit);
    let at = |reason: Reason| fail(node, reason);
    match native {
        Native::Add => numbers::binary(Binary::Add, &mut arg, node),
        Native::Sub => numbers::binary(Binary::Sub, &mut arg, node),
        Native::Mul => numbers::binary(Binary::Mul, &mut arg, node),
        Native::Div => numbers::binary(Binary::Div, &mut arg, node),
        Native::Rem => numbers::binary(Binary::Rem, &mut arg, node),
        Native::Round => Ok(float::round(&arg(0))),
        Native::Trunc => Ok(float::trunc(&arg(0))),
        Native::Floor => Ok(float::floor(&arg(0))),
        Native::Ceil => Ok(float::ceil(&arg(0))),
        Native::Sqrt => float::sqrt(&arg(0)).map_err(at),
        Native::Sin => float::sin(&arg(0)).map_err(at),
        Native::Cos => float::cos(&arg(0)).map_err(at),
        Native::Atan2 => float::atan2(&arg(0), &arg(1)).map_err(at),
        Native::Hypot => float::hypot(&arg(0), &arg(1)).map_err(at),
        Native::Eq => members::compare(Comparison::Eq, &mut arg, ctx, node),
        Native::Cmp => members::compare(Comparison::Cmp, &mut arg, ctx, node),
        Native::Show => members::show(&mut arg, ctx, node),
        Native::Len => members::len(&mut arg, ctx, result, node),
        Native::Concat => members::concat(&mut arg, ctx, result, node),
        Native::Literal(of) => construction::literal(of, &arg(0), node),
        Native::Read(of) => construction::read(ctx, of, arg(0), result, node),
        Native::Zero(of) => Ok(construction::zero(of)),
        Native::Default(_) => Ok(Value::seq(Vec::new())),
        Native::Map => outcomes::map(&mut arg, ctx, node),
        Native::Pure(of) => Ok(outcomes::pure(of, &mut arg, prelude)),
        Native::Then => outcomes::then(&mut arg, ctx, node),
        Native::Empty => Ok(prelude.nothing()),
        Native::Or => Ok(outcomes::or(&mut arg)),
        Native::Fold => sequences::fold(&mut arg, ctx, node),
        Native::Filter => sequences::filter(&mut arg, ctx, node),
        Native::Sum => sequences::sum(&mut arg, ctx, result, node),
        Native::Count => sequences::count(&mut arg, ctx, node),
        Native::Sort => sequences::sort(&mut arg, ctx, node),
        Native::First => sequences::first(&mut arg, prelude, node),
        Native::Head => sequences::head(&mut arg, node),
        Native::Last => sequences::last(&mut arg, prelude, node),
        Native::Nth => sequences::nth(&mut arg, prelude, node),
        Native::Take => sequences::take(&mut arg, node),
        Native::Drop => sequences::drop(&mut arg, node),
        Native::Reverse => sequences::reverse(&mut arg, node),
        Native::Enumerate => sequences::enumerate(&mut arg, node),
        Native::Zip => sequences::zip(&mut arg, node),
        Native::Flatten => sequences::flatten(&mut arg, node),
        Native::Collect => sequences::collect_results(&mut arg, prelude, node),
        Native::Bytes => Ok(text::bytes(&arg(0))),
        Native::Utf8 => Ok(text::utf8(&arg(0), prelude)),
        Native::Lower => Ok(text::lower(&arg(0))),
        Native::Upper => Ok(text::upper(&arg(0))),
        Native::Lines => Ok(text::lines(&arg(0))),
        Native::Words => Ok(text::words(&arg(0))),
        Native::Split => Ok(text::split(&arg(0), &arg(1))),
        Native::Join => strings::join(&mut arg, node),
        Native::Contains => Ok(strings::contains(&mut arg, prelude)),
        Native::StartsWith => Ok(strings::starts_with(&mut arg, prelude)),
        Native::EndsWith => Ok(strings::ends_with(&mut arg, prelude)),
        Native::Replace => Ok(strings::replace(&mut arg)),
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
