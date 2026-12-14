//! Arithmetic and floating-point operations.
use super::{is_float, limbs, Ctx, Native, Step};
use crate::value::{arith, float, resource::Values, Reason, Value};

pub(super) fn numeric_ops(
    native: Native,
    args: &mut Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Add | Native::Sub | Native::Mul | Native::Div | Native::Rem => {
            // `other: Self -> (self: Self)`: the receiver is spot 1.
            let (other, this) = (&args.0[0], &args.0[1]);
            arithmetic(native, this, other, ctx)?;
            let value = if is_float(this) {
                match native {
                    Native::Add => float::add(this, other)?,
                    Native::Sub => float::sub(this, other)?,
                    Native::Mul => float::mul(this, other)?,
                    Native::Div => float::div(this, other)?,
                    _ => float::rem(this, other)?,
                }
            } else {
                match native {
                    Native::Add => arith::add(this, other),
                    Native::Sub => arith::sub(this, other),
                    Native::Mul => arith::mul(this, other),
                    Native::Div => arith::div(this, other)?,
                    _ => arith::rem(this, other)?,
                }
            };
            done(value)
        }
        Native::Round => done(float::round(&args.take(0))),
        Native::Trunc => done(float::trunc(&args.take(0))),
        Native::Floor => done(float::floor(&args.take(0))),
        Native::Ceil => done(float::ceil(&args.take(0))),
        Native::Sqrt => done(float::sqrt(&args.take(0))?),
        Native::Sin => done(float::sin(&args.take(0))?),
        Native::Cos => done(float::cos(&args.take(0))?),
        Native::Atan2 => done(float::atan2(&args.take(0), &args.take(1))?),
        Native::Hypot => done(float::hypot(&args.take(0), &args.take(1))?),
        _ => unreachable!(),
    }
}

pub(in crate::vm) fn arithmetic(
    native: Native,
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
    limb_arithmetic(native, limbs(left), limbs(right), ctx)
}
pub(super) fn limb_arithmetic(
    native: Native,
    a: usize,
    b: usize,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    let inputs = ctx.work.sum(a, b)?;
    let (nodes, edges, work) = match native {
        Native::Add | Native::Sub => {
            let output = ctx.work.sum(a.max(b), 1)?;
            (
                3,
                ctx.work.sum(inputs, output)?,
                ctx.work.sum(inputs, ctx.work.product(output, 5)?)?,
            )
        }
        Native::Mul => (
            3,
            ctx.work.product(inputs, 2)?,
            ctx.work
                .sum(ctx.work.product(a, b)?, ctx.work.product(inputs, 3)?)?,
        ),
        _ => {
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
