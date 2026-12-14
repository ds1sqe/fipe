//! Literals, reading, zero and default values.
use super::{limbs, numbers::limb_arithmetic, Ctx, Native, Step};
use crate::value::{arith, float, resource::Values, Reason, Value};
use crate::vm::{natives::Of, pending::Pending};
use alloc::vec::Vec;

pub(super) fn construct(
    native: Native,
    args: &Values,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let done = |value: Value| Ok(Step::Done(value));
    match native {
        Native::Literal(of) => {
            let form = &args.0[0];
            literal(of, form, ctx)?;
            let value = match of {
                Of::Integer => arith::literal(form)?,
                Of::F32 => float::literal(form, false)?,
                Of::F64 => float::literal(form, true)?,
                Of::Text | Of::Bytes | Of::Seq => match &form {
                    Value::Record(record) => record.fields[0].clone(),
                    other => unreachable!("a form, not {other:?}"),
                },
                other => unreachable!("a literal of {other:?}"),
            };
            done(value)
        }
        Native::Read(of) => {
            let text = &args.0[0];
            // The free `read` reads the meaning its call's result holds:
            // a number by its reader, a program's meaning by its member.
            let target = ctx.result.and_then(read_target);
            let of = match target {
                Some(ty) => match super::natives::of_type(ty, ctx.tables) {
                    Of::Other => {
                        if let Some(step) = written_read(ty, text, ctx)? {
                            return Ok(Pending::started(step));
                        }
                        Of::Other
                    }
                    of => of,
                },
                None => of,
            };
            let Value::Text(text) = text else {
                unreachable!("text")
            };
            numeric_parse(ctx, text.len(), matches!(of, Of::F32 | Of::F64))?;
            done(match of {
                Of::F32 => float::read(text, false, prelude),
                Of::F64 => float::read(text, true, prelude),
                _ => arith::read(text, prelude),
            })
        }
        Native::Zero(of) => done(match of {
            Of::F32 => Value::F32(0.0),
            Of::F64 => Value::F64(0.0),
            _ => arith::zero(),
        }),
        Native::Default(_) => {
            ctx.work.allocation(1, 0, 0)?;
            done(Value::seq(Vec::new()))
        }
        _ => unreachable!(),
    }
}

fn numeric_parse(
    ctx: &Ctx<'_>,
    size: usize,
    float: bool,
) -> Result<(), Reason> {
    if !ctx.work.is_bounded() {
        return Ok(());
    }
    // Debug escaping emits at most ten bytes per input scalar, plus quotes/prefix.
    // Both the temporary diagnostic and parse_error's owned Text copy are paid.
    let diagnostic = ctx.work.sum(ctx.work.product(size, 10)?, 18)?;
    let edges = ctx.work.sum(
        ctx.work.product(diagnostic, 2)?,
        ctx.work.sum(ctx.work.product(size, 2)?, 2)?,
    )?;
    let work = if float {
        // Pinned core dec2flt: <=256 shifts over <=768 stored decimal digits,
        // with <=3200 aggregate digit, carry, tail, lookup and trim visits per shift.
        ctx.work.sum(256 * 4 * 800, ctx.work.product(size, 4)?)?
    } else {
        ctx.work.sum(
            ctx.work.product(ctx.work.product(size, size)?, 2)?,
            ctx.work.product(size, 4)?,
        )?
    };
    ctx.work.allocation(
        if float { 5 } else { 4 },
        ctx.work.sum(edges, if float { 768 } else { 0 })?,
        work,
    )
}
fn literal(of: Of, form: &Value, ctx: &Ctx<'_>) -> Result<(), Reason> {
    if !ctx.work.is_bounded() || !matches!(of, Of::Integer | Of::F32 | Of::F64)
    {
        return Ok(());
    }
    let Value::Record(record) = form else {
        unreachable!("number form")
    };
    if of == Of::Integer && record.constructor == 0 {
        return Ok(());
    }
    let digits = &record.fields[0];
    let a = limbs(digits);
    let b = if record.constructor == 1 {
        limbs(&record.fields[1])
    } else {
        0
    };
    let inputs = ctx.work.sum(a, b)?;
    // Decimal Display clones limbs and collects base-10^19 chunks, before
    // show's text and the enclosing fraction spelling copy those bytes.
    let bytes = ctx.work.sum(ctx.work.product(inputs, 20)?, 3)?;
    ctx.work.allocation(
        10,
        ctx.work
            .sum(ctx.work.product(inputs, 3)?, ctx.work.product(bytes, 3)?)?,
        ctx.work.sum(
            ctx.work.product(ctx.work.product(inputs, inputs)?, 4)?,
            ctx.work.product(bytes, 3)?,
        )?,
    )?;
    numeric_parse(ctx, bytes, of != Of::Integer)?;
    if of == Of::Integer {
        let exponent = &record.fields[1];
        let shift = match exponent {
            Value::Int(value) => Some(value.unsigned_abs()),
            Value::Big(value) => value.magnitude.to_u64(),
            _ => unreachable!("integer exponent"),
        };
        // whole_of_fraction refuses larger shifts before constructing the scale.
        if let Some(shift) = shift.filter(|shift| *shift <= 4096) {
            let shift = usize::try_from(shift).expect("bounded shift");
            let scale = ctx.work.sum(shift.div_ceil(16), 1)?;
            let steps = ctx.work.product(shift, ctx.work.sum(scale, 1)?)?;
            ctx.work.allocation(
                ctx.work.sum(ctx.work.product(shift, 2)?, 1)?,
                ctx.work.product(steps, 2)?,
                ctx.work.product(steps, 3)?,
            )?;
            let negative = match exponent {
                Value::Int(value) => *value < 0,
                Value::Big(value) => value.negative,
                _ => unreachable!(),
            };
            limb_arithmetic(
                if negative { Native::Div } else { Native::Mul },
                a,
                scale,
                ctx,
            )?;
        }
    }
    Ok(())
}

/// The meaning `read` produces: `T` of its result `Result<T, ParseError>`.
fn read_target(result: &crate::hir::Type) -> Option<&crate::hir::Type> {
    match result {
        crate::hir::Type::Meaning { arguments, .. } => arguments.first(),
        _ => None,
    }
}

/// A program's `read` for a meaning that claims `Read` by one, called
/// with the text; `None` for a meaning the prelude reads.
fn written_read(
    ty: &crate::hir::Type,
    text: &Value,
    ctx: &Ctx<'_>,
) -> Result<Option<Step>, Reason> {
    if !matches!(ty, crate::hir::Type::Meaning { .. }) {
        return Ok(None);
    }
    let Some(member) = ctx.natives.members.read else {
        return Ok(None);
    };
    let Some(selected) = super::dispatch::select_for(
        ctx.tables,
        ctx.prelude,
        member,
        Some(ty),
        None,
        ctx.work,
    )?
    else {
        return Ok(None);
    };
    Ok(super::pending::supplied_target(
        ctx,
        &ctx.tables.dispatch[member].rows[selected.row],
        &selected.bindings,
        alloc::vec![text.clone()],
        ctx.result,
        (member, selected.row),
    )?
    .map(Step::Call))
}
