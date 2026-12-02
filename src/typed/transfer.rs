//! Accounting before the existing bounded, iterative source-type copier.
use crate::{
    meter::{
        transfer::{
            bounded, invalid, TransferBound, TransferError, TransferMeter,
        },
        RunBound, RunMeter,
    },
    resolve::Origin,
    types::{SourceTypes, Type},
};
use alloc::{boxed::Box, string::String, vec::Vec};

/// Whether `ty` nests at most `limit` levels deep, found without recursion.
fn nests_within(ty: &Type, limit: usize) -> bool {
    let mut pending = alloc::vec![(ty, 1_usize)];
    while let Some((ty, depth)) = pending.pop() {
        if depth > limit {
            return false;
        }
        pending.extend(ty.children().map(|child| (child, depth + 1)));
    }
    true
}

pub fn source_type(
    meter: &mut TransferMeter,
    source: &Type,
) -> Result<SourceTypes, TransferError> {
    if meter.trusted {
        // A cache entry charges nothing, and its codec refuses a type
        // nested past its bound, so a deeper one is refused here and
        // a recursive clone of a shallower one cannot exhaust the stack.
        return nests_within(source, crate::codec::DEPTH)
            .then(|| SourceTypes(alloc::vec![source.clone()]))
            .ok_or_else(invalid);
    }
    reserve_source_type(meter, source)?;
    // The original copier independently reserves graph and work charges.
    copy_source_type(&meter.run, source).map_err(TransferError::from)
}

pub fn substitution(
    meter: &mut TransferMeter,
    source: &crate::types::Subst,
) -> Result<crate::types::Subst, TransferError> {
    meter.add(TransferBound::Bytes, 16)?;
    meter.add(TransferBound::Bytes, source.bindings().len())?;
    meter.payload::<Option<Type>>(source.bindings().len())?;
    // The existing copier uses push growth; reserve all requested capacities.
    meter.allocation::<Option<Type>>(
        source.bindings().len().checked_mul(4).ok_or_else(invalid)?,
    )?;
    meter.payload::<(Type, Type)>(source.saved_lengths().len())?;
    meter.allocation::<(Type, Type)>(
        source
            .saved_lengths()
            .len()
            .checked_mul(4)
            .ok_or_else(invalid)?,
    )?;
    for ty in source.bindings().iter().flatten() {
        reserve_source_type(meter, ty)?;
    }
    for (left, right) in source.saved_lengths() {
        reserve_source_type(meter, left)?;
        reserve_source_type(meter, right)?;
    }
    // Preserve the owner's exact saved equations, excluding trial state.
    let mut failure = None;
    let mut charge = |nodes: usize, edges: usize, work: u64| {
        meter
            .run
            .reserve(crate::meter::Charges {
                nodes,
                edges,
                members: 0,
                work,
            })
            .map_err(|error| {
                failure = Some(TransferError::from(error));
            })
    };
    source
        .copied_using(&mut crate::hir::sum::TypeWork::bounded(&mut charge))
        .map_err(|_| failure.unwrap_or_else(invalid))
}

pub fn literal(
    meter: &mut TransferMeter,
    source: &crate::ast::Literal,
) -> Result<crate::ast::Literal, TransferError> {
    use crate::{
        ast::Literal as L,
        token::{Affixed, Written as W},
    };
    meter.node()?;
    meter.add(TransferBound::Bytes, 1)?;
    Ok(match source {
        L::Unit => L::Unit,
        L::Int {
            negative,
            magnitude,
            radix,
            digits,
        } => {
            meter.add(TransferBound::Bytes, 13)?;
            L::Int {
                negative: *negative,
                magnitude: meter.magnitude(magnitude)?,
                radix: *radix,
                digits: *digits,
            }
        }
        L::Float(text) => L::Float(meter.text(text)?),
        L::Str { value, raw } => {
            meter.add(TransferBound::Bytes, 1)?;
            L::Str {
                value: meter.text(value)?,
                raw: *raw,
            }
        }
        L::Affixed(value) => {
            meter.payload::<Affixed>(1)?;
            meter.allocation::<Affixed>(1)?;
            let prefix = meter.text(&value.prefix)?;
            let suffix = meter.text(&value.suffix)?;
            meter.add(TransferBound::Bytes, 1)?;
            let form = match &value.form {
                W::Int {
                    negative,
                    magnitude,
                    radix,
                    digits,
                } => {
                    meter.add(TransferBound::Bytes, 13)?;
                    W::Int {
                        negative: *negative,
                        magnitude: meter.magnitude(magnitude)?,
                        radix: *radix,
                        digits: *digits,
                    }
                }
                W::Float(text) => W::Float(meter.text(text)?),
                W::Digits { negative, digits } => {
                    meter.add(TransferBound::Bytes, 1)?;
                    W::Digits {
                        negative: *negative,
                        digits: meter.text(digits)?,
                    }
                }
                W::Text { value, raw } => {
                    meter.add(
                        TransferBound::Bytes,
                        value.len().checked_add(9).ok_or_else(invalid)?,
                    )?;
                    meter.add(TransferBound::Payload, value.len())?;
                    meter.work(value.len())?;
                    meter.allocation::<u8>(value.len())?;
                    W::Text {
                        value: value.clone(),
                        raw: *raw,
                    }
                }
            };
            L::Affixed(alloc::boxed::Box::new(Affixed {
                prefix,
                form,
                suffix,
            }))
        }
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one exhaustive source-type reservation walk"
)]
fn reserve_source_type(
    meter: &mut TransferMeter,
    source: &Type,
) -> Result<(), TransferError> {
    let mut pending = Vec::new();
    meter.grow(&mut pending, 1)?;
    pending.push((source, 1_usize));
    while let Some((source, depth)) = pending.pop() {
        meter.work(1)?;
        meter.depth(depth)?;
        // Includes coexisting copier worklists, split buffers and growth.
        meter.allocation::<Type>(8)?;
        meter.add(TransferBound::Bytes, 1)?;
        let children = match source {
            Type::Unit => 0,
            Type::Var(_) => {
                meter.add(TransferBound::Bytes, 4)?;
                0
            }
            Type::Number(number) => {
                let bytes = number
                    .bit_length()
                    .div_ceil(64)
                    .checked_mul(8)
                    .ok_or_else(invalid)?;
                meter.add(
                    TransferBound::Bytes,
                    bytes.checked_add(8).ok_or_else(invalid)?,
                )?;
                meter.add(TransferBound::Payload, bytes)?;
                meter.allocation::<u8>(bytes)?;
                0
            }
            Type::Rigid(name) => {
                meter.reserve_text(name)?;
                0
            }
            Type::Named { name, arguments } => {
                meter.add(TransferBound::Bytes, 1)?;
                match &name.origin {
                    Origin::Host(name) | Origin::File(name) => {
                        meter.reserve_text(name)?;
                    }
                    Origin::Line(_) => meter.add(TransferBound::Bytes, 8)?,
                    Origin::This | Origin::Prelude | Origin::Commands => (),
                }
                meter.reserve_text(&name.name)?;
                arguments.len()
            }
            Type::Sum(parts)
            | Type::Tuple(parts)
            | Type::Either(parts)
            | Type::Both(parts) => parts.len(),
            Type::Not(_) => 1,
            Type::Array {
                element: _,
                length: _,
            }
            | Type::Function {
                parameter: _,
                result: _,
            }
            | Type::Limited {
                name: _,
                meaning: _,
            } => 2,
        };
        meter.payload::<Type>(children)?;
        meter.grow(&mut pending, children)?;
        meter.allocation::<Type>(children)?;
        meter.work(children)?;
        let depth = depth
            .checked_add(1)
            .ok_or_else(|| bounded(TransferBound::Depth))?;
        match source {
            Type::Named {
                name: _,
                arguments: parts,
            }
            | Type::Sum(parts)
            | Type::Tuple(parts)
            | Type::Either(parts)
            | Type::Both(parts) => {
                meter.add(TransferBound::Bytes, 8)?;
                pending.extend(parts.iter().map(|part| (part, depth)));
            }
            Type::Not(inner) => pending.push((inner, depth)),
            Type::Array {
                element: first,
                length: second,
            }
            | Type::Function {
                parameter: first,
                result: second,
            }
            | Type::Limited {
                name: first,
                meaning: second,
            } => {
                pending.push((first, depth));
                pending.push((second, depth));
            }
            Type::Unit | Type::Var(_) | Type::Number(_) | Type::Rigid(_) => (),
        }
    }
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "one worklist copy with an arm per source type variant"
)]
pub fn copy_source_type(
    meter: &RunMeter,
    root: &crate::types::Type,
) -> Result<SourceTypes, RunBound> {
    use crate::types::Type as T;
    enum Job<'a> {
        Read(&'a T),
        Finish(&'a T, usize),
    }
    meter.edges(1)?;
    let mut pending = alloc::vec![Job::Read(root)];
    let mut done = SourceTypes::default();
    while let Some(job) = pending.pop() {
        meter.work(1)?;
        match job {
            Job::Read(ty) => {
                meter.nodes(1)?;
                match ty {
                    T::Unit => done.0.push(T::Unit),
                    T::Number(n) => {
                        meter.work(
                            u64::try_from(n.bit_length().div_ceil(64))
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        done.0.push(T::Number(n.clone()));
                    }
                    T::Var(var) => done.0.push(T::Var(*var)),
                    T::Rigid(name) => {
                        done.0.push(T::Rigid(copy_text(meter, name)?));
                    }
                    T::Named { arguments, .. }
                    | T::Sum(arguments)
                    | T::Tuple(arguments)
                    | T::Either(arguments)
                    | T::Both(arguments) => {
                        meter.edges(
                            arguments
                                .len()
                                .checked_add(1)
                                .ok_or(RunBound::Edges)?,
                        )?;
                        pending.push(Job::Finish(ty, arguments.len()));
                        pending.extend(arguments.iter().rev().map(Job::Read));
                    }
                    T::Not(inner) => {
                        meter.edges(2)?;
                        pending.push(Job::Finish(ty, 1));
                        pending.push(Job::Read(inner));
                    }
                    T::Limited {
                        name: a,
                        meaning: b,
                    }
                    | T::Array {
                        element: a,
                        length: b,
                    }
                    | T::Function {
                        parameter: a,
                        result: b,
                    } => {
                        meter.edges(3)?;
                        pending.push(Job::Finish(ty, 2));
                        pending.push(Job::Read(b));
                        pending.push(Job::Read(a));
                    }
                }
            }
            Job::Finish(ty, count) => {
                let mut parts =
                    SourceTypes(done.0.split_off(done.0.len() - count));
                let copied = match ty {
                    T::Named { name, .. } => {
                        let name = crate::types::TypeName {
                            origin: copy_origin(meter, &name.origin)?,
                            name: copy_text(meter, &name.name)?,
                        };
                        T::Named {
                            name,
                            arguments: core::mem::take(&mut parts.0),
                        }
                    }
                    T::Sum(_) => T::Sum(core::mem::take(&mut parts.0)),
                    T::Tuple(_) => T::Tuple(core::mem::take(&mut parts.0)),
                    T::Either(_) => T::Either(core::mem::take(&mut parts.0)),
                    T::Both(_) => T::Both(core::mem::take(&mut parts.0)),
                    T::Not(_) => {
                        T::Not(Box::new(parts.0.pop().expect("negated type")))
                    }
                    T::Limited { .. }
                    | T::Array { .. }
                    | T::Function { .. } => {
                        let b = Box::new(parts.0.pop().expect("second type"));
                        let a = Box::new(parts.0.pop().expect("first type"));
                        match ty {
                            T::Limited { .. } => T::Limited {
                                name: a,
                                meaning: b,
                            },
                            T::Array { .. } => T::Array {
                                element: a,
                                length: b,
                            },
                            T::Function { .. } => T::Function {
                                parameter: a,
                                result: b,
                            },
                            _ => unreachable!("binary type job"),
                        }
                    }
                    T::Unit | T::Number(_) | T::Var(_) | T::Rigid(_) => {
                        unreachable!("leaf type has no finish job")
                    }
                };
                done.0.push(copied);
            }
        }
    }
    Ok(done)
}

pub fn copy_origin(
    meter: &RunMeter,
    origin: &crate::resolve::Origin,
) -> Result<crate::resolve::Origin, RunBound> {
    use crate::resolve::Origin as O;
    Ok(match origin {
        O::This => O::This,
        O::Prelude => O::Prelude,
        O::Commands => O::Commands,
        O::Host(name) => O::Host(copy_text(meter, name)?),
        O::File(name) => O::File(copy_text(meter, name)?),
        O::Line(line) => O::Line(*line),
    })
}

pub fn copy_text(meter: &RunMeter, text: &str) -> Result<String, RunBound> {
    meter.work(u64::try_from(text.len()).map_err(|_| RunBound::Work)?)?;
    Ok(String::from(text))
}
