use crate::meter::transfer::{
    bounded, invalid, TransferBound, TransferError, TransferMeter,
};
use crate::value::typework;
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};

pub fn pattern(
    meter: &mut TransferMeter,
    root: &crate::hir::Pattern,
) -> Result<crate::value::copy::Patterns, TransferError> {
    use crate::hir::PatternKind as P;
    let mut pending = Vec::new();
    meter.grow(&mut pending, 1)?;
    pending.push((root, 1_usize));
    while let Some((pattern, depth)) = pending.pop() {
        meter.work(1)?;
        meter.depth(depth)?;
        meter.add(TransferBound::Bytes, 17)?;
        meter.allocation::<crate::hir::Pattern>(8)?;
        let depth = depth.checked_add(1).ok_or_else(invalid)?;
        match &pattern.kind {
            P::Any => (),
            P::Slot(_) => meter.add(TransferBound::Bytes, 8)?,
            P::Literal {
                value: _,
                equality: _,
                self_spot: _,
            } => meter.add(TransferBound::Bytes, 24)?,
            P::Constructor {
                meaning: _,
                constructor: _,
                parts,
            }
            | P::List(parts)
            | P::Tuple(parts) => {
                meter.payload::<crate::hir::Pattern>(parts.len())?;
                meter.add(
                    TransferBound::Bytes,
                    if matches!(
                        pattern.kind,
                        P::Constructor {
                            meaning: _,
                            constructor: _,
                            parts: _
                        }
                    ) {
                        24
                    } else {
                        8
                    },
                )?;
                meter.grow(&mut pending, parts.len())?;
                pending.extend(parts.iter().map(|part| (part, depth)));
            }
            P::Record {
                meaning: _,
                constructor: _,
                fields,
            } => {
                meter.payload::<(usize, crate::hir::Pattern)>(fields.len())?;
                meter.add(
                    TransferBound::Bytes,
                    fields
                        .len()
                        .checked_mul(8)
                        .and_then(|count| count.checked_add(24))
                        .ok_or_else(invalid)?,
                )?;
                meter.grow(&mut pending, fields.len())?;
                pending.extend(fields.iter().map(|(_, part)| (part, depth)));
            }
            P::Side { good: _, payload } => {
                meter.add(TransferBound::Bytes, 2)?;
                if let Some(payload) = payload {
                    meter.payload::<crate::hir::Pattern>(1)?;
                    meter.grow(&mut pending, 1)?;
                    pending.push((payload, depth));
                }
            }
            P::Gate { predicate, payload } => {
                meter.payload::<crate::hir::Pattern>(1)?;
                reserve_predicate(meter, predicate)?;
                meter.grow(&mut pending, 1)?;
                pending.push((payload, depth));
            }
            P::Tag {
                meaning: _,
                payload,
            } => {
                meter.payload::<crate::hir::Pattern>(1)?;
                meter.add(TransferBound::Bytes, 8)?;
                meter.grow(&mut pending, 1)?;
                pending.push((payload, depth));
            }
        }
    }
    let pattern = crate::value::copy::Copier {
        meter: Rc::clone(meter.run()),
    }
    .pattern(root)?;
    Ok(crate::value::copy::Patterns(alloc::vec![pattern]))
}

/// The identity of a shared value: its kind and its allocation. Scalars,
/// text, meanings and resources have none.
fn alias_key(value: &crate::value::Value) -> Option<(u8, usize)> {
    use crate::value::Value as V;
    match value {
        V::Seq(value) | V::Tuple(value) => {
            Some((0, Rc::as_ptr(value) as usize))
        }
        V::Record(value) => Some((1, Rc::as_ptr(value) as usize)),
        V::Function(value) => Some((2, Rc::as_ptr(value) as usize)),
        V::Packed(value) => Some((3, Rc::as_ptr(value) as usize)),
        V::Unit
        | V::Int(_)
        | V::Big(_)
        | V::F32(_)
        | V::F64(_)
        | V::Text(_)
        | V::Meaning(_)
        | V::Resource(_) => None,
    }
}

/// Visit each value `value` holds directly.
fn visit_children<'a>(
    value: &'a crate::value::Value,
    mut visit: impl FnMut(&'a crate::value::Value) -> Result<(), TransferError>,
) -> Result<(), TransferError> {
    use crate::value::Value as V;
    match value {
        V::Seq(values) | V::Tuple(values) => {
            for value in values.iter() {
                visit(value)?;
            }
        }
        V::Record(record) => {
            for value in &record.fields {
                visit(value)?;
            }
        }
        V::Function(function) => {
            for value in function.captures.iter().chain(&function.filled) {
                visit(value)?;
            }
        }
        V::Packed(packed) => visit(packed.value())?,
        V::Unit
        | V::Int(_)
        | V::Big(_)
        | V::F32(_)
        | V::F64(_)
        | V::Text(_)
        | V::Meaning(_)
        | V::Resource(_) => (),
    }
    Ok(())
}

type Height = ((u8, usize), Option<usize>);
type Heights = BTreeMap<(u8, usize), Option<usize>>;

/// A shared value's key and its height if the walk has seen it (`None`
/// while it is still open), charged as a lookup among the seen values.
fn seen_height(
    value: &crate::value::Value,
    seen: &Heights,
    meter: &TransferMeter,
) -> Result<Option<Height>, TransferError> {
    let Some(key) = alias_key(value) else {
        return Ok(None);
    };
    meter.identity_work(seen.len())?;
    Ok(seen.get(&key).map(|height| (key, *height)))
}

/// Iterative value-DAG heights include paths through already seen aliases.
pub fn value_depth(
    meter: &mut TransferMeter,
    root: &crate::value::Value,
) -> Result<(), TransferError> {
    let mut seen = Heights::new();
    let mut pending = Vec::new();
    meter.grow(&mut pending, 1)?;
    pending.push((root, 1_usize, false));
    while let Some((value, depth, leave)) = pending.pop() {
        meter.work(1)?;
        meter.depth(depth)?;
        let Some(key) = alias_key(value) else {
            continue;
        };
        let prior = seen_height(value, &seen, meter)?;
        if leave {
            let mut height = 1;
            visit_children(value, |child| {
                let child = match seen_height(child, &seen, meter)? {
                    Some((_, Some(height))) => height,
                    Some((_, None)) => return Err(invalid()),
                    None => 1,
                };
                height = height.max(child.checked_add(1).ok_or_else(invalid)?);
                Ok(())
            })?;
            let (index, _) = prior.ok_or_else(invalid)?;
            meter.identity_work(seen.len())?;
            *seen.get_mut(&index).ok_or_else(invalid)? = Some(height);
            meter.depth(depth.checked_add(height - 1).ok_or_else(invalid)?)?;
        } else if let Some((_, height)) = prior {
            let height = height.ok_or_else(invalid)?;
            meter.depth(depth.checked_add(height - 1).ok_or_else(invalid)?)?;
        } else {
            meter.identity_insert::<(u8, usize), Option<usize>>(seen.len())?;
            seen.insert(key, None);
            meter.grow(&mut pending, 1)?;
            pending.push((value, depth, true));
            let depth = depth.checked_add(1).ok_or_else(invalid)?;
            visit_children(value, |child| {
                meter.grow(&mut pending, 1)?;
                pending.push((child, depth, false));
                Ok(())
            })?;
        }
    }
    Ok(())
}

pub fn ir_type(
    meter: &mut TransferMeter,
    source: &crate::hir::Type,
) -> Result<crate::hir::owned::Forest, TransferError> {
    reserve_ir_type(meter, source)?;
    Ok(typework::copy_type(source, &Rc::clone(meter.run()))?)
}

fn reserve_ir_type(
    meter: &mut TransferMeter,
    source: &crate::hir::Type,
) -> Result<(), TransferError> {
    use crate::hir::Type as T;
    let mut pending = Vec::new();
    meter.grow(&mut pending, 1)?;
    pending.push((source, 1_usize));
    while let Some((ty, depth)) = pending.pop() {
        meter.work(1)?;
        meter.depth(depth)?;
        meter.allocation::<T>(8)?;
        meter.add(TransferBound::Bytes, 1)?;
        let count = match ty {
            T::Unit => 0,
            T::Parameter(_) | T::Session(_) => {
                meter.add(TransferBound::Bytes, 8)?;
                0
            }
            T::Number(number) => {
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
            T::Meaning {
                index: _,
                arguments,
            } => {
                meter.add(TransferBound::Bytes, 8)?;
                arguments.len()
            }
            T::Tuple(parts)
            | T::Packed(parts)
            | T::All(parts)
            | T::Sum(parts) => parts.len(),
            T::Not(_) => 1,
            T::Array {
                element: _,
                length: _,
            }
            | T::Function {
                parameter: _,
                result: _,
            } => 2,
        };
        meter.payload::<T>(count)?;
        meter.grow(&mut pending, count)?;
        let depth = depth
            .checked_add(1)
            .ok_or_else(|| bounded(TransferBound::Depth))?;
        match ty {
            T::Meaning {
                index: _,
                arguments: parts,
            }
            | T::Tuple(parts)
            | T::Packed(parts)
            | T::All(parts)
            | T::Sum(parts) => {
                meter.add(TransferBound::Bytes, 8)?;
                pending.extend(parts.iter().map(|part| (part, depth)));
            }
            T::Not(inner) => pending.push((inner, depth)),
            T::Array {
                element: first,
                length: second,
            }
            | T::Function {
                parameter: first,
                result: second,
            } => {
                pending.push((first, depth));
                pending.push((second, depth));
            }
            T::Unit | T::Parameter(_) | T::Session(_) | T::Number(_) => (),
        }
    }
    Ok(())
}

pub fn predicate(
    meter: &mut TransferMeter,
    source: &crate::hir::Predicate,
) -> Result<crate::hir::owned::Predicates, TransferError> {
    reserve_predicate(meter, source)?;
    Ok(typework::copy_predicate(source, &Rc::clone(meter.run()))?)
}

fn reserve_predicate(
    meter: &mut TransferMeter,
    source: &crate::hir::Predicate,
) -> Result<(), TransferError> {
    use crate::hir::Predicate as P;
    let mut pending = Vec::new();
    meter.grow(&mut pending, 1)?;
    pending.push((source, 1_usize));
    while let Some((predicate, depth)) = pending.pop() {
        meter.work(1)?;
        meter.depth(depth)?;
        meter.allocation::<P>(8)?;
        meter.add(TransferBound::Bytes, 1)?;
        let count = match predicate {
            P::All(parts) | P::Any(parts) => parts.len(),
            P::Function {
                parameter: _,
                result: _,
            } => 2,
            P::Not(_) => 1,
            P::Nonzero { when_integer: _ }
            | P::Test {
                index: _,
                meanings: _,
            } => 0,
        };
        meter.payload::<P>(count)?;
        meter.grow(&mut pending, count)?;
        let depth = depth
            .checked_add(1)
            .ok_or_else(|| bounded(TransferBound::Depth))?;
        match predicate {
            P::All(parts) | P::Any(parts) => {
                meter.add(TransferBound::Bytes, 8)?;
                pending.extend(parts.iter().map(|part| (part, depth)));
            }
            P::Function { parameter, result } => {
                pending.push((parameter, depth));
                pending.push((result, depth));
            }
            P::Not(inner) => pending.push((inner, depth)),
            P::Nonzero { when_integer: _ } => {
                meter.add(TransferBound::Bytes, 1)?;
            }
            P::Test { index: _, meanings } => {
                meter.add(TransferBound::Bytes, 16)?;
                meter.payload::<crate::hir::Type>(meanings.len())?;
                for meaning in meanings {
                    reserve_ir_type(meter, meaning)?;
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "copy_tests.rs"]
mod tests;
