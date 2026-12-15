//! Arithmetic and floating-point operations.
use super::{is_float, limbs, Ctx, Step};
use crate::value::{arith, float, resource::Values, Reason, Value};

#[derive(Clone, Copy)]
pub(in crate::vm) enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

pub(super) fn binary(
    op: Binary,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    // `other: Self -> (self: Self)`: the receiver is spot 1.
    let (other, this) = (&args.0[0], &args.0[1]);
    arithmetic(op, this, other, ctx)?;
    let value = if is_float(this) {
        match op {
            Binary::Add => float::add(this, other)?,
            Binary::Sub => float::sub(this, other)?,
            Binary::Mul => float::mul(this, other)?,
            Binary::Div => float::div(this, other)?,
            Binary::Rem => float::rem(this, other)?,
        }
    } else {
        match op {
            Binary::Add => arith::add(this, other),
            Binary::Sub => arith::sub(this, other),
            Binary::Mul => arith::mul(this, other),
            Binary::Div => arith::div(this, other)?,
            Binary::Rem => arith::rem(this, other)?,
        }
    };
    Ok(Step::Done(value))
}

pub(in crate::vm) fn arithmetic(
    op: Binary,
    left: &Value,
    right: &Value,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    if !ctx.work.is_bounded() {
        return Ok(());
    }
    if is_float(left) {
        return ctx.work.allocation(0, 0, 1);
    }
    limb_arithmetic(op, limbs(left), limbs(right), ctx)
}
pub(super) fn limb_arithmetic(
    op: Binary,
    a: usize,
    b: usize,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    let inputs = ctx.work.sum(a, b)?;
    let (nodes, edges, work) = match op {
        Binary::Add | Binary::Sub => {
            let output = ctx.work.sum(a.max(b), 1)?;
            (
                3,
                ctx.work.sum(inputs, output)?,
                ctx.work.sum(inputs, ctx.work.product(output, 5)?)?,
            )
        }
        Binary::Mul => (
            3,
            ctx.work.product(inputs, 2)?,
            ctx.work
                .sum(ctx.work.product(a, b)?, ctx.work.product(inputs, 3)?)?,
        ),
        Binary::Div | Binary::Rem => {
            // Binary division visits 64 bits per dividend limb. Each bit can clone,
            // subtract and trim a remainder of at most divisor limbs + one.
            // Both quotient and remainder are constructed for Div and Rem.
            let bits = ctx.work.product(a, 64)?;
            let extent = ctx.work.product(bits, ctx.work.sum(b, 1)?)?;
            (
                ctx.work.sum(bits, 8)?,
                ctx.work.sum(extent, ctx.work.product(inputs, 4)?)?,
                ctx.work.sum(
                    ctx.work.product(extent, 6)?,
                    ctx.work.product(inputs, 4)?,
                )?,
            )
        }
    };
    ctx.work.allocation(nodes, edges, work)
}
