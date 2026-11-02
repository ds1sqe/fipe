//! The natives that answer at once, and the first move of those that
//! call back: the value, or the state their frame starts in.
use super::{
    natives::{Ctx, Native, Of, Step},
    order::{Count, Sort},
    pending::Pending,
    walk::Walk,
};
use crate::value::{arith, float, structural, text, Reason, Value};
use alloc::{rc::Rc, string::String, vec::Vec};

pub(super) fn seq(value: &Value) -> &Rc<Vec<Value>> {
    match value {
        Value::Seq(parts) => parts,
        other => unreachable!("a sequence, not {other:?}"),
    }
}

pub(super) const fn is_float(value: &Value) -> bool {
    matches!(value, Value::F32(_) | Value::F64(_))
}

/// A native with its arguments: the value, or the frame to start.
#[allow(clippy::too_many_lines)]
pub(super) fn immediate(
    native: Native,
    args: Vec<Value>,
    ctx: &Ctx<'_>,
) -> Result<Step, Reason> {
    let prelude = ctx.prelude;
    let mut args = crate::value::resource::Values(args);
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
        Native::Eq | Native::Cmp => {
            let (other, this) = (&args.0[0], &args.0[1]);
            if super::step::leaf(this) && super::step::leaf(other) {
                if ctx.work.is_bounded() {
                    let (nodes, edges, work) = match (this, other) {
                        (Value::Text(a), Value::Text(b)) => (2, 1, a.len().min(b.len())),
                        (Value::Int(_) | Value::Big(_), Value::Int(_) | Value::Big(_)) => {
                            let limbs = sum(ctx, limbs(this), limbs(other))?;
                            // Cmp clones both Signed magnitudes; structural Eq owns its pair stack.
                            (4, sum(ctx, limbs, 1)?, product(ctx, limbs, 3)?)
                        }
                        _ => (2, 1, 1),
                    };
                    reserve(ctx, nodes, edges, work)?;
                }
                return done(if native == Native::Eq {
                    prelude.bool(structural::eq(this, other))
                } else {
                    prelude.ordering(structural::cmp(this, other))
                });
            }
            let ty = ctx.parameter(1)?;
            reserve(ctx, 1, 1, 1)?;
            let (other, this) = (args.take(0), args.take(1));
            let walk = if native == Native::Eq { Walk::eq(this, other) } else { Walk::cmp(this, other) };
            Ok(Step::Start(Pending::Walk(walk.with_type(ty))))
        }
        Native::Show => {
            if super::step::leaf(&args.0[0]) {
                ctx.work.nodes(1)?;
                return done(Value::Text(Rc::new(ctx.work.render(&args.0[0], ctx.tables)?)));
            }
            let ty = ctx.parameter(0)?;
            reserve(ctx, 1, 1, 1)?;
            Ok(Step::Start(Pending::Walk(Walk::show(args.take(0)).with_type(ty))))
        }
        Native::Len => {
            let value = &args.0[0];
            match value {
                Value::Text(text) => {
                    reserve(ctx, 0, 0, text.len())?;
                    done(text::len(value))
                }
                Value::Seq(parts) => done(Value::Int(i64::try_from(parts.len()).expect("fits"))),
                _ => Ok(Pending::started(super::pending::member_call(
                    ctx, ctx.natives.members.len, value, Vec::new(),
                    ctx.shape.and_then(|shape| shape.parameters().first()),
                ))),
            }
        }
        Native::Not => {
            reserve(ctx, 1, 0, 1)?;
            done(prelude.bool(!prelude.is_true(&args.0[0])))
        }
        Native::Concat => {
            let (other, this) = (&args.0[0], &args.0[1]);
            done(match (this, other) {
                (Value::Text(a), Value::Text(b)) => {
                    if ctx.work.is_bounded() {
                        let length = sum(ctx, a.len(), b.len())?;
                        reserve(ctx, 1, length, length)?;
                    }
                    text::concat(this, other)
                }
                (Value::Seq(a), Value::Seq(b)) => {
                    let length = sum(ctx, a.len(), b.len())?;
                    reserve(ctx, 1, length, length)?;
                    let mut joined = Vec::with_capacity(length);
                    joined.extend(a.iter().cloned());
                    joined.extend(b.iter().cloned());
                    Value::seq(joined)
                }
                _ => unreachable!("a concat of one meaning"),
            })
        }
        Native::Literal(of) => {
            let form = &args.0[0];
            literal(of, form, ctx)?;
            let value = match of {
                Of::Integer => arith::literal(&form)?,
                Of::F32 => float::literal(&form, false)?,
                Of::F64 => float::literal(&form, true)?,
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
                        if let Some(step) = written_read(ty, &text, ctx)? {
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
                Of::F32 => float::read(&text, false, prelude),
                Of::F64 => float::read(&text, true, prelude),
                _ => arith::read(&text, prelude),
            })
        }
        Native::Zero(of) => done(match of {
            Of::F32 => Value::F32(0.0),
            Of::F64 => Value::F64(0.0),
            _ => arith::zero(),
        }),
        Native::Default(_) => {
            reserve(ctx, 1, 0, 0)?;
            done(Value::seq(Vec::new()))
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
        Native::Map => {
            match &args.0[1] {
                Value::Seq(parts) => reserve(ctx, 2, parts.len(), 0)?,
                Value::Record(record) if record.constructor == 0 => reserve(ctx, 3, 2, 1)?,
                _ => (),
            }
            let (function, over) = (args.take(0), args.take(1));
            Ok(Pending::map(function, over))
        }
        Native::Pure(of) => {
            reserve(ctx, 1, 1, 1)?;
            done(match of { Of::Result => prelude.ok(args.take(0)), _ => prelude.just(args.take(0)) })
        }
        Native::Then => {
            match &args.0[1] {
                Value::Record(record) if record.constructor == 0 => {
                    reserve(ctx, 0, 1, 1)?;
                    let payload = record.fields[0].clone();
                    Ok(Step::Start(Pending::Then(Some((args.take(0), payload)))))
                }
                _ => done(args.take(1)),
            }
        }
        Native::Empty => {
            reserve(ctx, 1, 0, 0)?;
            done(prelude.nothing())
        }
        Native::Or => {
            let take = usize::from(matches!(&args.0[1], Value::Record(record) if record.constructor == 0));
            done(args.take(take))
        }
        Native::Fold => {
            reserve(ctx, 1, 1, 1)?;
            let (init, function) = (args.take(0), args.take(1));
            Ok(Pending::fold(init, function, &args.0[2]))
        }
        Native::Filter => {
            reserve(ctx, 2, seq(&args.0[1]).len(), 1)?;
            let function = args.take(0);
            Ok(Pending::filter(function, &args.0[1]))
        }
        Native::Sum => {
            reserve(ctx, 1, 1, 1)?;
            Ok(Pending::sum(&args.0[0]))
        }
        Native::First => {
            reserve(ctx, 1, 1, 1)?;
            done(seq(&args.0[0]).first().map_or_else(|| prelude.nothing(), |first| prelude.just(first.clone())))
        }
        Native::Head => {
            if seq(&args.0[0]).is_empty() { reserve(ctx, 1, 25, 25)?; }
            seq(&args.0[0]).first().cloned().map_or_else(
                || {
                    Err(Reason::Message(String::from(
                        "head of an empty sequence",
                    )))
                },
                done,
            )
        }
        Native::Take | Native::Drop => {
            let over = &args.0[1];
            let count = match &args.0[0] {
                Value::Int(count) => usize::try_from(*count).unwrap_or(0),
                _ => usize::MAX,
            };
            let parts = seq(over);
            let count = count.min(parts.len());
            let parts = if native == Native::Take { &parts[..count] } else { &parts[count..] };
            reserve(ctx, 1, parts.len(), parts.len())?;
            done(Value::seq(parts.to_vec()))
        }
        Native::Fault => {
            let message = string(&args.0[0]);
            reserve(ctx, 1, message.len(), message.len())?;
            Err(Reason::Message(String::from(message)))
        }
        Native::Log | Native::Sequence | Native::To => done(args.take(0)),
        Native::Try => {
            reserve(ctx, 1, 1, 1)?;
            done(prelude.ok(args.take(0)))
        }
        Native::Bytes => {
            let size = string(&args.0[0]).len();
            reserve(ctx, 1, size, size)?;
            done(text::bytes(&args.0[0]))
        }
        Native::Utf8 => {
            let size = seq(&args.0[0]).len();
            // from_utf8 reuses its byte buffer; either result owns at most two records.
            reserve(ctx, 3, sum(ctx, size, 2)?, size)?;
            done(text::utf8(&args.0[0], prelude))
        }
        Native::Lines | Native::Words | Native::Split => {
            if ctx.work.is_bounded() {
                let size = string(&args.0[usize::from(native == Native::Split)]).len();
                let search = if native == Native::Split {
                    product(ctx, sum(ctx, size, 1)?, sum(ctx, string(&args.0[0]).len(), 1)?)?
                } else { size };
                // Reserve before the discovery traversal as well as before allocation.
                ctx.work.proof(u64::try_from(search).map_err(|_| ctx.work.overflow())?)?;
                let count = match native {
                    Native::Lines => string(&args.0[0]).lines().count(),
                    Native::Words => string(&args.0[0]).split_whitespace().count(),
                    _ => string(&args.0[1]).split(string(&args.0[0])).count(),
                };
                reserve(ctx, sum(ctx, count, 1)?, sum(ctx, size, count)?, search)?;
            }
            done(match native {
                Native::Lines => text::lines(&args.0[0]),
                Native::Words => text::words(&args.0[0]),
                _ => text::split(&args.0[0], &args.0[1]),
            })
        }
        Native::Join => {
            if ctx.work.is_bounded() {
                let parts = seq(&args.0[1]);
                ctx.work.proof(u64::try_from(parts.len()).map_err(|_| ctx.work.overflow())?)?;
                let mut size = product(ctx, string(&args.0[0]).len(), parts.len().saturating_sub(1))?;
                for part in parts.iter() { size = sum(ctx, size, string(part).len())?; }
                // The kernel collects borrowed str references before allocating its String.
                reserve(ctx, 2, sum(ctx, parts.len(), size)?, sum(ctx, parts.len(), size)?)?;
            }
            done(text::join(&args.0[0], &args.0[1]))
        }
        Native::Lower | Native::Upper => {
            if ctx.work.is_bounded() {
                let size = string(&args.0[0]).len();
                // Rust's mapping emits at most three four-byte scalars per input scalar.
                // Lowercase sigma additionally scans both surrounding slices.
                let output = product(ctx, size, 12)?;
                let scans = if native == Native::Lower { product(ctx, size, sum(ctx, size, 1)?)? } else { size };
                reserve(ctx, 1, output, sum(ctx, scans, output)?)?;
            }
            done(if native == Native::Lower { text::lower(&args.0[0]) } else { text::upper(&args.0[0]) })
        }
        Native::Flatten => {
            let over = seq(&args.0[0]);
            if ctx.work.is_bounded() {
                ctx.work.proof(u64::try_from(over.len()).map_err(|_| ctx.work.overflow())?)?;
                let mut count = 0;
                for inner in over.iter() { count = sum(ctx, count, seq(inner).len())?; }
                reserve(ctx, 1, count, sum(ctx, count, over.len())?)?;
            }
            done(Value::seq(over.iter().flat_map(|inner| seq(inner).iter().cloned()).collect()))
        }
        Native::Collect => {
            let count = seq(&args.0[0]).len();
            reserve(ctx, 2, sum(ctx, count, 1)?, count)?;
            done(collect(&args.0[0], prelude))
        }
        Native::Last => {
            reserve(ctx, 1, 1, 1)?;
            done(seq(&args.0[0]).last().map_or_else(|| prelude.nothing(), |last| prelude.just(last.clone())))
        }
        Native::Nth => {
            reserve(ctx, 1, 1, 1)?;
            let at = match &args.0[0] { Value::Int(at) => usize::try_from(*at).ok(), _ => None };
            done(at.and_then(|at| seq(&args.0[1]).get(at).cloned()).map_or_else(|| prelude.nothing(), |item| prelude.just(item)))
        }
        Native::Reverse => {
            let parts = seq(&args.0[0]);
            reserve(ctx, 1, parts.len(), parts.len())?;
            done(Value::seq(parts.iter().rev().cloned().collect()))
        }
        Native::Enumerate | Native::Zip => {
            let left = seq(&args.0[0]);
            let count = if native == Native::Zip { left.len().min(seq(&args.0[1]).len()) } else { left.len() };
            if ctx.work.is_bounded() {
                reserve(ctx, sum(ctx, count, 1)?, product(ctx, count, 3)?, count)?;
            }
            let pairs = if native == Native::Enumerate {
                left.iter().enumerate().map(|(index, item)| {
                    Value::Tuple(Rc::new(alloc::vec![Value::Int(i64::try_from(index).expect("a position fits")), item.clone()]))
                }).collect()
            } else {
                left.iter().zip(seq(&args.0[1]).iter()).map(|(a,b)| Value::Tuple(Rc::new(alloc::vec![a.clone(),b.clone()]))).collect()
            };
            done(Value::seq(pairs))
        }
        Native::Contains | Native::StartsWith | Native::EndsWith => {
            if ctx.work.is_bounded() {
                let needle = string(&args.0[0]).len();
                let size = string(&args.0[1]).len();
                let scans = if native == Native::Contains { product(ctx, sum(ctx, size,1)?,sum(ctx, needle,1)?)? } else { needle.min(size) };
                reserve(ctx, 1, 0, scans)?;
            }
            done(prelude.bool(match native {
                Native::Contains => text::contains(&args.0[0], &args.0[1]),
                Native::StartsWith => text::starts_with(&args.0[0], &args.0[1]),
                _ => text::ends_with(&args.0[0], &args.0[1]),
            }))
        }
        Native::Replace => {
            if ctx.work.is_bounded() {
                let size = string(&args.0[2]).len();
                let output = sum(ctx, size, product(ctx, sum(ctx, size,1)?,string(&args.0[1]).len())?)?;
                let scans = product(ctx, sum(ctx, size,1)?,sum(ctx, string(&args.0[0]).len(),1)?)?;
                reserve(ctx, 1, output, sum(ctx, scans,output)?)?;
            }
            done(text::replace(&args.0[0], &args.0[1], &args.0[2]))
        }
        Native::Count => {
            reserve(ctx, 1, 1, 1)?;
            Ok(Count::start(&args.0[0]))
        }
        Native::Sort => {
            if ctx.work.is_bounded() {
                let count = seq(&args.0[2]).len();
                reserve(ctx, 4, product(ctx, count, 3)?, product(ctx, count, 2)?)?;
            }
            let desc = prelude.is_true(&args.0[1]);
            let by = args.take(0);
            Ok(Sort::start(by, desc, &args.0[2]))
        }
    }
}

fn numeric_parse(ctx: &Ctx<'_>, size: usize, float: bool) -> Result<(), Reason> {
    if !ctx.work.is_bounded() { return Ok(()); }
    // Debug escaping emits at most ten bytes per input scalar, plus quotes/prefix.
    // Both the temporary diagnostic and parse_error's owned Text copy are paid.
    let diagnostic = sum(ctx, product(ctx, size, 10)?, 18)?;
    let edges = sum(ctx, product(ctx, diagnostic, 2)?, sum(ctx, product(ctx, size, 2)?, 2)?)?;
    let work = if float {
        // Pinned core dec2flt: <=256 shifts over <=768 stored decimal digits,
        // with four bounded digit/lookup/trim passes per shift (rounded to800).
        sum(ctx, 256 * 4 * 800, product(ctx, size, 4)?)?
    } else {
        sum(ctx, product(ctx, product(ctx, size, size)?, 2)?, product(ctx, size, 4)?)?
    };
    reserve(ctx, if float { 5 } else { 4 }, sum(ctx, edges, if float {768} else {0})?, work)
}
fn literal(of: Of, form: &Value, ctx: &Ctx<'_>) -> Result<(), Reason> {
    if !ctx.work.is_bounded() || !matches!(of, Of::Integer | Of::F32 | Of::F64) { return Ok(()); }
    let Value::Record(record) = form else { unreachable!("number form") };
    if of == Of::Integer && record.constructor == 0 { return Ok(()); }
    let digits = &record.fields[0];
    let a = limbs(digits);
    let b = if record.constructor == 1 { limbs(&record.fields[1]) } else {0};
    let inputs = sum(ctx, a, b)?;
    // Decimal Display clones limbs and collects base-10^19 chunks, before
    // show's text and the enclosing fraction spelling copy those bytes.
    let bytes = sum(ctx, product(ctx, inputs, 20)?, 3)?;
    reserve(ctx, 10, sum(ctx, product(ctx, inputs, 3)?, product(ctx, bytes, 3)?)?, sum(ctx, product(ctx, product(ctx, inputs, inputs)?, 4)?, product(ctx, bytes, 3)?)?)?;
    numeric_parse(ctx, bytes, of != Of::Integer)?;
    if of == Of::Integer {
        let exponent = &record.fields[1];
        let shift = match exponent {
            Value::Int(value) => Some(value.unsigned_abs()),
            Value::Big(value) => value.magnitude.to_u64(),
            _ => unreachable!("integer exponent"),
        };
        // whole_of_fraction refuses larger shifts before constructing the scale.
        if let Some(shift) = shift.filter(|shift| *shift <=4096) {
            let shift = usize::try_from(shift).expect("bounded shift");
            let scale = sum(ctx, shift.div_ceil(16), 1)?;
            let steps = product(ctx, shift, sum(ctx, scale, 1)?)?;
            reserve(ctx, sum(ctx, product(ctx, shift, 2)?, 1)?, product(ctx, steps, 2)?, product(ctx, steps, 3)?)?;
            let negative = match exponent { Value::Int(value) => *value < 0, Value::Big(value) => value.negative, _ => unreachable!() };
            limb_arithmetic(if negative {Native::Div} else {Native::Mul}, a, scale, ctx)?;
        }
    }
    Ok(())
}
fn arithmetic(native: Native, left: &Value, right: &Value, ctx: &Ctx<'_>) -> Result<(), Reason> {
    if !ctx.work.is_bounded() { return Ok(()); }
    if is_float(left) { return reserve(ctx, 0, 0, 1); }
    limb_arithmetic(native, limbs(left), limbs(right), ctx)
}
fn limb_arithmetic(native: Native, a: usize, b: usize, ctx: &Ctx<'_>) -> Result<(), Reason> {
    let inputs = sum(ctx, a, b)?;
    let (nodes, edges, work) = match native {
        Native::Add | Native::Sub => {
            let output = sum(ctx, a.max(b), 1)?;
            (3, sum(ctx, inputs, output)?, sum(ctx, inputs, product(ctx, output, 5)?)?)
        }
        Native::Mul => (3, product(ctx, inputs, 2)?, sum(ctx, product(ctx, a, b)?, product(ctx, inputs, 3)?)?),
        _ => {
            // Binary division visits 64 bits per dividend limb. Each bit can clone,
            // subtract and trim a remainder of at most divisor limbs + one.
            // Both quotient and remainder are constructed for Div and Rem.
            let bits = product(ctx, a, 64)?;
            let extent = product(ctx, bits, sum(ctx, b, 1)?)?;
            (sum(ctx, bits, 8)?, sum(ctx, extent, product(ctx, inputs, 4)?)?, sum(ctx, product(ctx, extent, 6)?, product(ctx, inputs, 4)?)?)
        }
    };
    reserve(ctx, nodes, edges, work)
}
fn limbs(value: &Value) -> usize {
    match value {
        Value::Big(big) => big.magnitude.bit_length().div_ceil(64),
        Value::Int(_) => 1,
        _ => unreachable!("integer"),
    }
}
fn string(value: &Value) -> &str {
    let Value::Text(text) = value else { unreachable!("text") };
    text
}
fn sum(ctx: &Ctx<'_>, left: usize, right: usize) -> Result<usize, Reason> {
    left.checked_add(right).ok_or_else(|| ctx.work.overflow())
}
fn product(ctx: &Ctx<'_>, left: usize, right: usize) -> Result<usize, Reason> {
    left.checked_mul(right).ok_or_else(|| ctx.work.overflow())
}
/// Allocation slots and copies contribute work as in Work::nodes/edges.
fn reserve(ctx: &Ctx<'_>, nodes: usize, edges: usize, work: usize) -> Result<(), Reason> {
    if !ctx.work.is_bounded() { return Ok(()); }
    let work = u64::try_from(sum(ctx, sum(ctx, nodes, edges)?, work)?).map_err(|_| ctx.work.overflow())?;
    ctx.work.reserve(nodes, edges, work)
}

/// The first `Err` of a sequence of results, else `Ok` of the payloads.
fn collect(over: &Value, prelude: &crate::value::Prelude) -> Value {
    let mut payloads = Vec::with_capacity(seq(over).len());
    for item in seq(over).iter() {
        match item {
            Value::Record(record) if record.constructor == 0 => {
                payloads.push(record.fields[0].clone());
            }
            Value::Record(_) => return item.clone(),
            other => unreachable!("a result, not {other:?}"),
        }
    }
    prelude.ok(Value::seq(payloads))
}

/// The meaning `read` produces: `T` of its result `Result<T, ParseError>`.
fn read_target(result: &crate::ir::Type) -> Option<&crate::ir::Type> {
    match result {
        crate::ir::Type::Meaning { arguments, .. } => arguments.first(),
        _ => None,
    }
}

/// A program's `read` for a meaning that claims `Read` by one, called
/// with the text; `None` for a meaning the prelude reads.
fn written_read(
    ty: &crate::ir::Type,
    text: &Value,
    ctx: &Ctx<'_>,
) -> Result<Option<Step>, Reason> {
    if !matches!(ty, crate::ir::Type::Meaning { .. }) {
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
    )?
    .map(Step::Call))
}
