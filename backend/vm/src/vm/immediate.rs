//! The natives that answer at once, and the first move of those that
//! call back: the value, or the state their frame starts in.
use super::{
    dispatch,
    natives::{self, Ctx, Native, Step},
    pending, step,
};
use crate::value::{float, text, Reason, Value};
use alloc::{rc::Rc, string::String, vec::Vec};

mod construction;
mod members;
mod numbers;
mod outcomes;
mod sequences;
mod strings;

pub(super) use members::{equal_leaf, order_leaf};
pub(super) use numbers::{arithmetic, Binary};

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

/// Whether `value` is no NaN and no infinity.
pub(super) const fn finite(value: &Value) -> bool {
    match value {
        Value::F32(n) => n.is_finite(),
        Value::F64(n) => n.is_finite(),
        _ => true,
    }
}

/// A native with its arguments: the value, or the frame to start.
pub(super) fn immediate(
    native: Native,
    args: Vec<Value>,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    use members::Comparison;
    use sequences::{Pair, Slice};
    use strings::{Case, Parts, Search};

    let prelude = ctx.prelude;
    let mut args = crate::value::resource::Values(args);
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Add => numbers::binary(Binary::Add, &args, ctx),
        Native::Sub => numbers::binary(Binary::Sub, &args, ctx),
        Native::Mul => numbers::binary(Binary::Mul, &args, ctx),
        Native::Div => numbers::binary(Binary::Div, &args, ctx),
        Native::Rem => numbers::binary(Binary::Rem, &args, ctx),
        Native::Round => done(float::round(&args.take(0))),
        Native::Trunc => done(float::trunc(&args.take(0))),
        Native::Floor => done(float::floor(&args.take(0))),
        Native::Ceil => done(float::ceil(&args.take(0))),
        Native::Sqrt => done(float::sqrt(&args.take(0))?),
        Native::Sin => done(float::sin(&args.take(0))?),
        Native::Cos => done(float::cos(&args.take(0))?),
        Native::Atan2 => done(float::atan2(&args.take(0), &args.take(1))?),
        Native::Hypot => done(float::hypot(&args.take(0), &args.take(1))?),
        Native::Eq => members::compare(Comparison::Eq, &mut args, ctx),
        Native::Cmp => members::compare(Comparison::Cmp, &mut args, ctx),
        Native::Show => members::show(&mut args, ctx),
        Native::Len => members::len(&args, ctx),
        Native::Concat => members::concat(&args, ctx),
        Native::Literal(of) => {
            done(construction::literal(of, &args.0[0], ctx)?)
        }
        Native::Read(of) => construction::read(of, &args.0[0], ctx),
        Native::Zero(of) => done(construction::zero(of)),
        Native::Default(_) => construction::default(ctx),
        Native::Map => outcomes::map(&mut args, ctx),
        Native::Pure(of) => outcomes::pure(of, &mut args, ctx),
        Native::Then => outcomes::then(&mut args, ctx),
        Native::Empty => outcomes::empty(ctx),
        Native::Or => done(outcomes::or(&mut args)),
        Native::Fold => sequences::fold(&mut args, ctx),
        Native::Filter => sequences::filter(&mut args, ctx),
        Native::Sum => sequences::sum(&args, ctx),
        Native::Count => sequences::count(&args, ctx),
        Native::Sort => sequences::sort(&mut args, ctx),
        Native::First => sequences::first(&args, ctx),
        Native::Head => sequences::head(&args, ctx),
        Native::Last => sequences::last(&args, ctx),
        Native::Nth => sequences::nth(&args, ctx),
        Native::Take => sequences::slice(Slice::Take, &args, ctx),
        Native::Drop => sequences::slice(Slice::Drop, &args, ctx),
        Native::Reverse => sequences::reverse(&args, ctx),
        Native::Enumerate => sequences::pair(Pair::Enumerate, &args, ctx),
        Native::Zip => sequences::pair(Pair::Zip, &args, ctx),
        Native::Flatten => sequences::flatten(&args, ctx),
        Native::Collect => sequences::collect_results(&args, ctx),
        Native::Bytes => strings::bytes(&args, ctx),
        Native::Utf8 => strings::utf8(&args, ctx),
        Native::Lower => strings::case(Case::Lower, &args, ctx),
        Native::Upper => strings::case(Case::Upper, &args, ctx),
        Native::Lines => strings::parts(Parts::Lines, &args, ctx),
        Native::Words => strings::parts(Parts::Words, &args, ctx),
        Native::Split => strings::parts(Parts::Split, &args, ctx),
        Native::Join => strings::join(&args, ctx),
        Native::Contains => strings::search(Search::Contains, &args, ctx),
        Native::StartsWith => strings::search(Search::StartsWith, &args, ctx),
        Native::EndsWith => strings::search(Search::EndsWith, &args, ctx),
        Native::Replace => strings::replace(&args, ctx),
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
