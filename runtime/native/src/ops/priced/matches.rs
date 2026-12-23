//! Selection copied from `backend/vm/src/vm/resource/matches.rs` and `backend/vm/src/vm/dispatch.rs`.
use super::{
    children, copy, current, defect, equal_current, limbs, packed_link,
    packed_type,
    receiver::{fit, retained_receiver},
    substitute, units,
    unpacking::preflight,
};
use crate::ops::{
    dispatch::{self, Selected, Types},
    pay, Faulted,
};
use fipe_hir::hir::{self, Type};
use fipe_value::value::{Prelude, Value};

/// `concrete`: no parameter and no session meaning.
fn concrete(ty: &Type, node: usize) -> Result<bool, Faulted> {
    let mut nodes = vec![ty];
    while let Some(next) = nodes.pop() {
        pay(1, node)?;
        if matches!(next, Type::Parameter(_) | Type::Session(_)) {
            return Ok(false);
        }
        children(next, &mut nodes, node)?;
    }
    Ok(true)
}

fn matches<'a>(
    pattern: &Type,
    actual: &'a Type,
    bindings: &mut Vec<(usize, &'a Type)>,
    node: usize,
) -> Result<bool, Faulted> {
    compare(pattern, actual, bindings, None, node)
}

/// `matches::compare`.
fn compare<'a>(
    pattern: &Type,
    actual: &'a Type,
    bindings: &mut Vec<(usize, &'a Type)>,
    mut again: Option<&mut Vec<(&'a Type, &'a Type)>>,
    node: usize,
) -> Result<bool, Faulted> {
    let mut nodes = vec![(pattern, actual)];
    while let Some((pattern, actual)) = nodes.pop() {
        pay(1, node)?;
        match (pattern, actual) {
            (Type::Sum(_), _) | (_, Type::Sum(_)) if again.is_some() => {}
            (Type::Parameter(parameter), actual) => {
                let mut bound = None;
                for (known, value) in bindings.iter() {
                    pay(1, node)?;
                    if known == parameter {
                        bound = Some(*value);
                        break;
                    }
                }
                if let Some(bound) = bound {
                    if let Some(again) = &mut again {
                        again.push((bound, actual));
                    } else if !equal_current(bound, actual, node)? {
                        return Ok(false);
                    }
                } else {
                    pay(1, node)?;
                    bindings.push((*parameter, actual));
                }
            }
            (
                Type::Meaning {
                    index: a,
                    arguments: x,
                },
                Type::Meaning {
                    index: b,
                    arguments: y,
                },
            ) => {
                if a != b || x.len() != y.len() {
                    return Ok(false);
                }
                pay(units(x.len()), node)?;
                nodes.extend(x.iter().zip(y));
            }
            (Type::Tuple(x), Type::Tuple(y))
            | (Type::Packed(x), Type::Packed(y))
            | (Type::All(x), Type::All(y))
            | (Type::Sum(x), Type::Sum(y)) => {
                if x.len() != y.len() {
                    return Ok(false);
                }
                pay(units(x.len()), node)?;
                nodes.extend(x.iter().zip(y));
            }
            (
                Type::Array {
                    element: a,
                    length: n,
                },
                Type::Array {
                    element: b,
                    length: m,
                },
            )
            | (
                Type::Function {
                    parameter: a,
                    result: n,
                },
                Type::Function {
                    parameter: b,
                    result: m,
                },
            ) => {
                nodes.push((a, b));
                nodes.push((n, m));
            }
            (Type::Not(a), Type::Not(b)) => nodes.push((a, b)),
            (Type::Unit, Type::Unit) => {}
            (Type::Number(a), Type::Number(b)) => {
                pay(limbs(a, b), node)?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Session(a), Type::Session(b)) if a == b => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// `resource::instance`.
pub(super) fn instance(
    pattern: &Type,
    actual: &Type,
    node: usize,
) -> Result<bool, Faulted> {
    let mut pairs = Vec::new();
    let mut next = Some((pattern, actual));
    while let Some((pattern, actual)) = next {
        let bindings = &mut Vec::new();
        if !compare(pattern, actual, bindings, Some(&mut pairs), node)? {
            return Ok(false);
        }
        next = pairs.pop();
    }
    Ok(true)
}

/// `resource::select`: each row matched, each binding copied.
fn select(
    tables: &hir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
    node: usize,
) -> Result<Option<Selected>, Faulted> {
    let rows = tables
        .dispatch
        .get(member)
        .ok_or_else(|| defect(node, "invalid dispatch reference"))?;
    let mut found: Option<Selected> = None;
    for (index, row) in rows.rows.iter().enumerate() {
        pay(1, node)?;
        let mut bindings = Vec::new();
        if !matches(&row.receiver, receiver, &mut bindings, node)? {
            continue;
        }
        if let (Some(pattern), Some(actual)) = (&row.argument, argument) {
            if !matches(pattern, actual, &mut bindings, node)? {
                continue;
            }
        }
        let mut selected = Selected {
            row: index,
            bindings: Vec::new(),
        };
        for (parameter, ty) in bindings {
            let copied = copy(tables, ty, &[], &[], node)?;
            selected.bindings.push((parameter, copied));
        }
        if matches!(row.target, hir::Implementation::Field(_)) {
            return Ok(Some(selected));
        }
        if found.as_ref().is_none_or(|earlier| {
            row.target
                .replaces_derived(&rows.rows[earlier.row].target, tables)
        }) {
            found = Some(selected);
        }
    }
    Ok(found)
}

/// `dispatch::select_for` at the full price: a pack by its layers, a
/// concrete type by its rows, else the head meaning.
pub(in crate::ops) fn select_for(
    tables: &hir::Tables,
    prelude: &Prelude,
    member: usize,
    ty: Option<&Type>,
    value: Option<&Value>,
    node: usize,
) -> Result<Option<Selected>, Faulted> {
    if let Some(value @ Value::Packed(_)) = value {
        return packed_select(tables, prelude, member, ty, value, node);
    }
    if let Some(Value::Resource(reference)) = value {
        let current = Types(vec![current(reference, tables, node)?]);
        return select(tables, member, &current.0[0], None, node);
    }
    if let Some(ty) = ty {
        if concrete(ty, node)? {
            if let Some(selected) = select(tables, member, ty, None, node)? {
                return Ok(Some(selected));
            }
        } else if matches!(ty, Type::Meaning { index, .. }
            if tables.meanings.get(*index).is_some_and(|m| m.resource))
        {
            return Err(defect(node, "nonconcrete resource receiver"));
        }
    }
    let head = value.and_then(|v| dispatch::tag(v, prelude)).or(match ty {
        Some(Type::Meaning { index, .. }) => Some(*index),
        _ => None,
    });
    Ok(head.and_then(|head| dispatch::select_by_head(tables, member, head)))
}

fn packed_select(
    tables: &hir::Tables,
    prelude: &Prelude,
    member: usize,
    explicit: Option<&Type>,
    value: &Value,
    node: usize,
) -> Result<Option<Selected>, Faulted> {
    preflight(value, tables, node)?;
    let mut value = value;
    let mut explicit = explicit;
    while let Value::Packed(packed) = value {
        let target = packed_type(packed, true, tables, node)?;
        let source = packed_type(packed, false, tables, node)?;
        for ty in explicit.into_iter().chain(std::iter::once(&target.0[0])) {
            if let Some(selected) = select(tables, member, ty, None, node)? {
                let row = &tables.dispatch[member].rows[selected.row];
                let receiver = Types(vec![substitute(
                    tables,
                    &row.receiver,
                    &selected.bindings,
                    node,
                )?]);
                if retained_receiver(
                    value,
                    &receiver.0[0],
                    matches!(row.target, hir::Implementation::Field(_)),
                    tables,
                    prelude,
                    node,
                )? {
                    return Ok(Some(selected));
                }
            }
        }
        if fit(packed.value(), &source.0[0], tables, prelude, node)? {
            if let Some(selected) =
                select(tables, member, &source.0[0], None, node)?
            {
                return Ok(Some(selected));
            }
        }
        let Value::Packed(inner) = packed.value() else {
            return Ok(None);
        };
        if !packed_link(packed, inner, node)? {
            return Err(defect(node, "packed layers do not agree"));
        }
        if !fit(packed.value(), &source.0[0], tables, prelude, node)? {
            return Err(defect(node, "packed source has no valid receiver"));
        }
        value = packed.value();
        explicit = None;
    }
    Ok(None)
}
