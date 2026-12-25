//! Source and retained receiver fitting at the full price copied from `backend/vm/src/vm/fits.rs`.
use super::{
    allocation, copy, current, data_only, equal_current, matches::instance,
    packed_type, validate_current,
};
use crate::ops::{
    dispatch::Types,
    fits::{host_built, Hosted},
    immediate::finite,
    pay, Faulted,
};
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
    visit(value, ty, (tables, prelude), None, node)
}

/// `fits::parts_fit`: the parts of a data-only value from outside, below a
/// type `ty` that does not tell them and already accepted `value` with
/// `hosted`.
pub(super) fn parts_fit(
    value: &Value,
    ty: &Type,
    hosted: Hosted,
    tables: &hir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<bool, Faulted> {
    visit(value, ty, (tables, prelude), Some(hosted), node)
}

fn visit(
    value: &Value,
    ty: &Type,
    (tables, prelude): (&hir::Tables, &Prelude),
    mut hosted: Option<Hosted>,
    node: usize,
) -> Result<bool, Faulted> {
    let empty = hir::Tables::default();
    // As the VM: a type is filled in for a value from outside only.
    let syntax = if hosted.is_some() { tables } else { &empty };
    let mut pending = Vec::new();
    if hosted.is_some() {
        let mut queue =
            |value, part: &Type, parameters: &[usize], arguments: &[Type]| {
                let copied = copy(syntax, part, parameters, arguments, node)?;
                pending.push((value, Types(vec![copied])));
                Ok(())
            };
        if !stated(value, ty, tables, &mut queue)? {
            return Ok(false);
        }
    } else {
        pending.push((value, Types(vec![copy(syntax, ty, &[], &[], node)?])));
    }
    let mut seen = Seen::new();
    while let Some((value, owned)) = pending.pop() {
        pay(1, node)?;
        let ty = &owned.0[0];
        if met(&mut seen, value, ty, syntax, node)? {
            continue;
        }
        let mut queue =
            |value, part: &Type, parameters: &[usize], arguments: &[Type]| {
                let copied = copy(syntax, part, parameters, arguments, node)?;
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
            ) => {
                if hosted.is_some() {
                    stated(value, ty, tables, &mut queue)?
                } else {
                    data_only(value, node)?
                }
            }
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
                let raw = packed.source_type();
                let copied = || copy(syntax, raw, &[], &[], node);
                let below = hosted.is_some();
                // As the VM: inside a run no type is filled in, so none is
                // copied for a value that does not fit.
                let filled = if below { Some(copied()?) } else { None };
                let source = filled.as_ref().unwrap_or(raw);
                if packed_part((ty, parts), source, below, node)? {
                    let source = filled.map_or_else(copied, Ok)?;
                    pending.push((packed.value(), Types(vec![source])));
                    true
                } else {
                    false
                }
            }
            (Type::Meaning { index, arguments }, value) => fit_nominal(
                value,
                (ty, *index, arguments),
                (tables, prelude),
                (&mut queue, hosted.as_mut()),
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

/// The types each allocation was fitted to.
type Seen = BTreeMap<(u8, usize), Vec<Types>>;

/// Whether `value` was fitted to `ty` before; it counts as fitted from now on.
/// One unit per allocation looked up and one per type it already met.
fn met(
    seen: &mut Seen,
    value: &Value,
    ty: &Type,
    syntax: &hir::Tables,
    node: usize,
) -> Result<bool, Faulted> {
    let Some(identity) = allocation(value) else {
        return Ok(false);
    };
    pay(1, node)?;
    let met = seen.entry(identity).or_default();
    for expected in met.iter() {
        pay(1, node)?;
        if equal_current(ty, &expected.0[0], node)? {
            return Ok(true);
        }
    }
    met.push(Types(vec![copy(syntax, ty, &[], &[], node)?]));
    Ok(false)
}

/// Whether `source` is one of the `parts` of `union`; `below` a type that does
/// not tell them, by `fits::Fit::open_part`.
fn packed_part(
    (union, parts): (&Type, &[Type]),
    source: &Type,
    below: bool,
    node: usize,
) -> Result<bool, Faulted> {
    for part in parts.iter().chain(below.then_some(union)) {
        let same = if below {
            instance(part, source, node)?
        } else {
            equal_current(part, source, node)?
        };
        if same {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A nominal arm of `fit`: a resource by its current type, a scalar by
/// its kind, a sequence by its elements, an opaque type as Host-built
/// data, a record by its fields.
fn fit_nominal<'v>(
    value: &'v Value,
    (ty, index, arguments): (&Type, usize, &[Type]),
    (tables, prelude): (&hir::Tables, &Prelude),
    (queue, hosted): (
        &mut impl FnMut(&'v Value, &Type, &[usize], &[Type]) -> Result<(), Faulted>,
        Option<&mut Hosted>,
    ),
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
            if let Some(hosted) = hosted {
                host_built(value, ty, (tables, true), hosted, &mut |units| {
                    pay(units, node)
                })? && stated(value, ty, tables, queue)?
            } else {
                opaque(value, ty, tables, node)?
            }
        }
        Some(_) => match value {
            Value::Record(record) if record.meaning == *index => {
                fields(record, arguments, tables, queue)?
            }
            _ => false,
        },
    })
}

/// `fits::Fit::fields`.
fn fields<'v>(
    record: &'v fipe_value::value::Record,
    arguments: &[Type],
    tables: &hir::Tables,
    queue: &mut impl FnMut(
        &'v Value,
        &Type,
        &[usize],
        &[Type],
    ) -> Result<(), Faulted>,
) -> Result<bool, Faulted> {
    let Some(meaning) = tables.meanings.get(record.meaning) else {
        return Ok(false);
    };
    let Some(constructor) = meaning
        .constructors
        .get(record.constructor)
        .filter(|found| found.fields.len() == record.fields.len())
    else {
        return Ok(false);
    };
    for (field, value) in constructor.fields.iter().zip(&record.fields) {
        queue(value, &field.ty, &meaning.parameters, arguments)?;
    }
    Ok(true)
}

/// `fits::Fit::stated` of a data-only value.
fn stated<'v>(
    value: &'v Value,
    ty: &Type,
    tables: &hir::Tables,
    queue: &mut impl FnMut(
        &'v Value,
        &Type,
        &[usize],
        &[Type],
    ) -> Result<(), Faulted>,
) -> Result<bool, Faulted> {
    match value {
        Value::Packed(packed) => {
            queue(packed.value(), packed.source_type(), &[], &[])?;
        }
        Value::Seq(parts) | Value::Tuple(parts) => {
            for part in parts.iter() {
                if allocation(part).is_some() || !finite(part) {
                    queue(part, ty, &[], &[])?;
                }
            }
        }
        Value::Record(record) => {
            let known = tables.meanings.get(record.meaning);
            if known.is_some_and(|found| !found.constructors.is_empty()) {
                return fields(record, &[], tables, queue);
            }
        }
        _ => return Ok(finite(value)),
    }
    Ok(true)
}

/// `fits::Fit::opaque` of a source or retained receiver: Host-built data, or
/// a checked pack whose target is the opaque type itself, validated.
fn opaque(
    value: &Value,
    ty: &Type,
    tables: &hir::Tables,
    node: usize,
) -> Result<bool, Faulted> {
    if data_only(value, node)? {
        return host_built(
            value,
            ty,
            (tables, false),
            &mut Hosted::new(),
            &mut |units| pay(units, node),
        );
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
