//! Source and retained receiver fitting at the full price copied from `backend/vm/src/vm/fits.rs`.
use super::{
    allocation, copy, current, equal_current, finite_data_only, packed_type,
    validate_current,
};
use crate::ops::{dispatch::Types, pay, Faulted};
use fipe_hir::hir::{self, Type};
use fipe_value::value::{Prelude, Value};
use std::collections::BTreeMap;

/// `fits::retained_receiver`.
pub(super) fn retained_receiver(
    value: &Value,
    ty: &Type,
    field: bool,
    tables: &hir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<bool, Faulted> {
    if field && !matches!(value, Value::Record(_)) {
        return Ok(false);
    }
    fit(value, ty, tables, prelude, node)
}

/// `fits::visit` of a source or retained receiver at the full price:
/// the types are copied over empty tables, each shared allocation is
/// fitted once per type. The two modes differ only for resources.
pub(super) fn fit(
    value: &Value,
    ty: &Type,
    tables: &hir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<bool, Faulted> {
    let empty = hir::Tables::default();
    let mut pending =
        vec![(value, Types(vec![copy(&empty, ty, &[], &[], node)?]))];
    // One unit per allocation looked up and one per type it already met.
    let mut seen: BTreeMap<(u8, usize), Vec<Types>> = BTreeMap::new();
    while let Some((value, owned)) = pending.pop() {
        pay(1, node)?;
        let ty = &owned.0[0];
        if let Some(identity) = allocation(value) {
            pay(1, node)?;
            let met = seen.entry(identity).or_default();
            let mut known = false;
            for expected in met.iter() {
                pay(1, node)?;
                if equal_current(ty, &expected.0[0], node)? {
                    known = true;
                    break;
                }
            }
            if known {
                continue;
            }
            met.push(Types(vec![copy(&empty, ty, &[], &[], node)?]));
        }
        let mut queue =
            |value, part: &Type, parameters: &[usize], arguments: &[Type]| {
                let copied = copy(&empty, part, parameters, arguments, node)?;
                pending.push((value, Types(vec![copied])));
                Ok::<_, Faulted>(())
            };
        let valid = match (ty, value) {
            (Type::Unit, Value::Unit)
            | (Type::Function { .. }, Value::Function(_)) => true,
            (
                Type::Parameter(_)
                | Type::Session(_)
                | Type::Number(_)
                | Type::All(_)
                | Type::Not(_)
                | Type::Sum(_),
                _,
            ) => finite_data_only(value, node)?,
            (Type::Tuple(parts), Value::Tuple(values)) => {
                if parts.len() == values.len() {
                    for (part, value) in parts.iter().zip(values.iter()) {
                        queue(value, part, &[], &[])?;
                    }
                    true
                } else {
                    false
                }
            }
            (Type::Array { element, length }, Value::Seq(values)) => {
                if matches!(length.as_ref(), Type::Number(n)
                    if n.to_u64() != u64::try_from(values.len()).ok())
                {
                    false
                } else {
                    for value in values.iter() {
                        queue(value, element, &[], &[])?;
                    }
                    true
                }
            }
            (Type::Packed(parts), Value::Packed(packed)) => {
                let mut part = None;
                for candidate in parts {
                    if equal_current(candidate, packed.source_type(), node)? {
                        part = Some(candidate);
                        break;
                    }
                }
                if let Some(part) = part {
                    queue(packed.value(), part, &[], &[])?;
                    true
                } else {
                    false
                }
            }
            (Type::Meaning { index, arguments }, value) => fit_nominal(
                value,
                (ty, *index, arguments),
                (tables, prelude),
                &mut queue,
                node,
            )?,
            _ => false,
        };
        if !valid {
            return Ok(false);
        }
    }
    Ok(true)
}

/// A nominal arm of `fit`: a resource by its current type, a scalar by
/// its kind, a sequence by its elements, an opaque type as Host-built
/// data, a record by its fields.
fn fit_nominal<'v>(
    value: &'v Value,
    (ty, index, arguments): (&Type, usize, &[Type]),
    (tables, prelude): (&hir::Tables, &Prelude),
    queue: &mut impl FnMut(
        &'v Value,
        &Type,
        &[usize],
        &[Type],
    ) -> Result<(), Faulted>,
    node: usize,
) -> Result<bool, Faulted> {
    let index = &index;
    Ok(match tables.meanings.get(*index) {
        None => false,
        Some(meaning) if meaning.resource => match value {
            Value::Resource(reference) => {
                let current = Types(vec![current(reference, tables, node)?]);
                equal_current(ty, &current.0[0], node)?
            }
            _ => false,
        },
        Some(_) if Some(*index) == prelude.integer => {
            matches!(value, Value::Int(_) | Value::Big(_))
        }
        Some(_) if Some(*index) == prelude.f32 => {
            matches!(value, Value::F32(n) if n.is_finite())
        }
        Some(_) if Some(*index) == prelude.f64 => {
            matches!(value, Value::F64(n) if n.is_finite())
        }
        Some(_) if Some(*index) == prelude.string => {
            matches!(value, Value::Text(_))
        }
        Some(_)
            if Some(*index) == prelude.vec || Some(*index) == prelude.deque =>
        {
            if let Value::Seq(values) = value {
                if let Some(element) = arguments.first() {
                    for value in values.iter() {
                        queue(value, element, &[], &[])?;
                    }
                }
                true
            } else {
                false
            }
        }
        Some(meaning) if meaning.constructors.is_empty() => {
            opaque(value, ty, tables, node)?
        }
        Some(meaning) => match value {
            Value::Record(record) if record.meaning == *index => {
                match meaning.constructors.get(record.constructor) {
                    Some(constructor)
                        if constructor.fields.len() == record.fields.len() =>
                    {
                        for (field, value) in
                            constructor.fields.iter().zip(&record.fields)
                        {
                            queue(
                                value,
                                &field.ty,
                                &meaning.parameters,
                                arguments,
                            )?;
                        }
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        },
    })
}

/// `fits::Fit::opaque` of a source or retained receiver: Host-built data, or
/// a checked pack whose target is the opaque type itself, validated.
fn opaque(
    value: &Value,
    ty: &Type,
    tables: &hir::Tables,
    node: usize,
) -> Result<bool, Faulted> {
    if finite_data_only(value, node)? {
        return crate::ops::fits::host_built(value, ty, tables, &mut |units| {
            pay(units, node)
        });
    }
    // The VM also requires the pack's association here. A pack holding a
    // resource is made natively only by `Packed::pack_current`, which
    // always captures one, so the VM's test holds for every value that
    // reaches this arm.
    let Value::Packed(packed) = value else {
        return Ok(false);
    };
    let target = packed_type(packed, true, tables, node)?;
    if !equal_current(ty, &target.0[0], node)? {
        return Ok(false);
    }
    validate_current(value, tables, node)?;
    Ok(true)
}
