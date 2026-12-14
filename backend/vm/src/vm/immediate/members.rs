//! Structural comparisons, display, length and concatenation.
use super::{limbs, Ctx, Native, Step};
use crate::value::{
    resource::Values, structural, text, typework, Reason, Value,
};
use crate::vm::{pending::Pending, walk::Walk};
use alloc::{rc::Rc, vec::Vec};

pub(super) fn structural(
    native: Native,
    args: &mut Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Eq | Native::Cmp => {
            let (other, this) = (&args.0[0], &args.0[1]);
            if super::step::leaf(this) && super::step::leaf(other) {
                return done(if native == Native::Eq {
                    prelude.bool(equal_leaf(this, other, ctx)?)
                } else {
                    prelude.ordering(order_leaf(this, other, ctx)?)
                });
            }
            let ty = ctx.parameter(1)?;
            ctx.work.allocation(1, 1, 1)?;
            let (other, this) = (args.take(0), args.take(1));
            let walk = if native == Native::Eq {
                Walk::eq(this, other)
            } else {
                Walk::cmp(this, other)
            };
            Ok(Step::Start(Pending::Walk(walk.with_type(ty))))
        }
        Native::Show => {
            if super::step::leaf(&args.0[0]) {
                ctx.work.nodes(1)?;
                return done(Value::Text(Rc::new(
                    ctx.work.render(&args.0[0], ctx.tables)?,
                )));
            }
            let ty = ctx.parameter(0)?;
            ctx.work.allocation(1, 1, 1)?;
            Ok(Step::Start(Pending::Walk(
                Walk::show(args.take(0)).with_type(ty),
            )))
        }
        _ => unreachable!(),
    }
}

pub(super) fn len(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let done = |value: Value| Ok(Step::Done(value));
    let value = &args.0[0];
    match value {
        Value::Text(text) => {
            ctx.work.allocation(0, 0, text.len())?;
            done(text::len(value))
        }
        Value::Seq(parts) => {
            done(Value::Int(i64::try_from(parts.len()).expect("fits")))
        }
        _ => Ok(Pending::started(super::pending::member_call(
            ctx,
            ctx.natives.members.len,
            value,
            Vec::new(),
            ctx.shape.and_then(|shape| shape.parameters().first()),
        ))),
    }
}

pub(super) fn concat(args: &Values, ctx: &Ctx<'_>) -> Result<Step, Reason> {
    let done = |value: Value| Ok(Step::Done(value));
    // `other: Self -> (self: Self)`: the receiver is spot 1.
    let (other, this) = (&args.0[0], &args.0[1]);
    done(match (this, other) {
        (Value::Text(a), Value::Text(b)) => {
            if ctx.work.is_bounded() {
                let length = ctx.work.sum(a.len(), b.len())?;
                ctx.work.allocation(1, length, length)?;
            }
            text::concat(this, other)
        }
        (Value::Seq(a), Value::Seq(b)) => {
            let length = ctx.work.sum(a.len(), b.len())?;
            ctx.work.allocation(1, length, length)?;
            let mut joined = Vec::with_capacity(length);
            joined.extend(a.iter().cloned());
            joined.extend(b.iter().cloned());
            Value::seq(joined)
        }
        // Any other value's meaning claims `Concat` by a program's
        // member.
        _ => {
            return Ok(Pending::started(super::pending::member_call(
                ctx,
                ctx.natives.members.concat,
                this,
                alloc::vec![other.clone()],
                ctx.shape.and_then(|shape| shape.parameters().get(1)),
            )));
        }
    })
}

pub(in crate::vm) fn equal_leaf(
    left: &Value,
    right: &Value,
    ctx: &Ctx<'_>,
) -> Result<bool, Reason> {
    comparison(left, right, ctx)?;
    if ctx.work.is_bounded() {
        if let (Value::Meaning(left), Value::Meaning(right)) = (left, right) {
            return typework::equal_current(
                left.as_type(),
                right.as_type(),
                &ctx.work.independent(),
            );
        }
    }
    Ok(structural::eq(left, right))
}
pub(in crate::vm) fn order_leaf(
    left: &Value,
    right: &Value,
    ctx: &Ctx<'_>,
) -> Result<core::cmp::Ordering, Reason> {
    comparison(left, right, ctx)?;
    Ok(structural::cmp(left, right))
}
fn comparison(
    left: &Value,
    right: &Value,
    ctx: &Ctx<'_>,
) -> Result<(), Reason> {
    if ctx.work.is_bounded() {
        let (nodes, edges, work) = match (left, right) {
            (Value::Text(a), Value::Text(b)) => (2, 1, a.len().min(b.len())),
            (Value::Int(_) | Value::Big(_), Value::Int(_) | Value::Big(_)) => {
                let limbs = ctx.work.sum(limbs(left), limbs(right))?;
                // Cmp clones both Signed magnitudes; structural Eq owns its pair stack.
                (4, ctx.work.sum(limbs, 1)?, ctx.work.product(limbs, 3)?)
            }
            _ => (2, 1, 1),
        };
        ctx.work.allocation(nodes, edges, work)?;
    }
    Ok(())
}
