//! Numeric operations copied from `vm/immediate/numbers.rs`.
use super::{fail, is_float, Faulted, Native};
use fipe_value::value::{arith, float, Reason, Value};

pub(super) fn numeric_ops(
    native: Native,
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    match native {
        Native::Add | Native::Sub | Native::Mul | Native::Div | Native::Rem => {
            // `other: Self -> (self: Self)`: the receiver is spot 1.
            let (other, this) = (arg(0), arg(1));
            if is_float(&this) {
                match native {
                    Native::Add => float::add(&this, &other),
                    Native::Sub => float::sub(&this, &other),
                    Native::Mul => float::mul(&this, &other),
                    Native::Div => float::div(&this, &other),
                    _ => float::rem(&this, &other),
                }
                .map_err(at)
            } else {
                match native {
                    Native::Add => Ok(arith::add(&this, &other)),
                    Native::Sub => Ok(arith::sub(&this, &other)),
                    Native::Mul => Ok(arith::mul(&this, &other)),
                    Native::Div => arith::div(&this, &other),
                    _ => arith::rem(&this, &other),
                }
                .map_err(at)
            }
        }
        Native::Round => Ok(float::round(&arg(0))),
        Native::Trunc => Ok(float::trunc(&arg(0))),
        Native::Floor => Ok(float::floor(&arg(0))),
        Native::Ceil => Ok(float::ceil(&arg(0))),
        Native::Sqrt => float::sqrt(&arg(0)).map_err(at),
        Native::Sin => float::sin(&arg(0)).map_err(at),
        Native::Cos => float::cos(&arg(0)).map_err(at),
        Native::Atan2 => float::atan2(&arg(0), &arg(1)).map_err(at),
        Native::Hypot => float::hypot(&arg(0), &arg(1)).map_err(at),
        _ => unreachable!(),
    }
}
