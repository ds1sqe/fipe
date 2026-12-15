//! Numeric operations copied from `vm/immediate/numbers.rs`.
use super::{fail, is_float, Faulted};
use fipe_value::value::{arith, float, Reason, Value};

#[derive(Clone, Copy)]
pub(super) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

pub(super) fn binary(
    op: Binary,
    arg: &mut impl FnMut(usize) -> Value,
    node: usize,
) -> Result<Value, Faulted> {
    let at = |reason: Reason| fail(node, reason);
    // `other: Self -> (self: Self)`: the receiver is spot 1.
    let (other, this) = (arg(0), arg(1));
    if is_float(&this) {
        match op {
            Binary::Add => float::add(&this, &other),
            Binary::Sub => float::sub(&this, &other),
            Binary::Mul => float::mul(&this, &other),
            Binary::Div => float::div(&this, &other),
            Binary::Rem => float::rem(&this, &other),
        }
        .map_err(at)
    } else {
        match op {
            Binary::Add => Ok(arith::add(&this, &other)),
            Binary::Sub => Ok(arith::sub(&this, &other)),
            Binary::Mul => Ok(arith::mul(&this, &other)),
            Binary::Div => arith::div(&this, &other),
            Binary::Rem => arith::rem(&this, &other),
        }
        .map_err(at)
    }
}
