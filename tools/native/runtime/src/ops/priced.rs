//! The full resource price of a Carried program, copied from
//! `src/vm/resource.rs` (type copies, selection, packed metadata and the
//! frozen expectation of a reply or an input), `src/vm/fits.rs` (receiver
//! fitting) and `src/vm/dispatch.rs` (charged selection and unpacking).
//! Each function pays what the VM's `Work` pays where
//! `charges_resources` holds; the admission meter and transfer layout do
//! not exist natively, so only `pay` and `layout_pay` are copied.
//!
//! A resource value is one the std host's machine issued, whose type
//! names the run's meanings through identities of the tables' resource
//! cache: `ResourceType::current_type` reads it back over the current
//! meanings at the VM's price, and a reply's resource fits when that type
//! equals the expected one, as the VM compares identities. A pack is the
//! VM's (`Packed::pack_current`), checked with its association, the
//! current identities of the distinct meanings of its two types; its
//! types and layers are read back through it by `Packed::current_type`
//! and `Packed::links`, at the VM's price. A reply or an input holding a
//! pack of a resource would be checked against the identities its
//! expectation issued, which no public API exposes; no Host the native
//! routes run returns a script's pack, so those two arms refuse.
use super::{
    calls,
    dispatch::{self, Selected, Types},
    fail, pay, Ctx, Faulted,
};
use crate::start;
use fipe::{
    ir::{self, Type},
    value::{resource::ResourceRef, Packed, Prelude, Reason, Value},
};
use std::collections::{BTreeMap, BTreeSet};

fn units(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

fn host(node: usize, message: &str) -> Faulted {
    fail(node, Reason::Host(message.into()))
}

fn resource_value(node: usize) -> Faulted {
    fail(
        node,
        Reason::Message(
            "native execution does not support resource values".into(),
        ),
    )
}

/// What the run may still spend, the bound of the VM's `resource_work`.
pub(super) fn left() -> Option<u64> {
    start::with(|state| state.budget.map(|_| state.left()))
}

/// `resource::current`: a resource value's type over the run's meanings,
/// paid as the VM pays it, within what the run may still spend.
fn current(
    reference: &ResourceRef,
    tables: &ir::Tables,
    node: usize,
) -> Result<Type, Faulted> {
    let (ty, spent) = reference.resource_type().current_type(tables, left());
    pay(spent, node)?;
    ty.map_err(|reason| fail(node, reason))
}

/// A row by `dispatch::select_for`, at the run's price.
pub(super) fn selected(
    ctx: &Ctx,
    member: usize,
    ty: Option<&Type>,
    value: Option<&Value>,
    node: usize,
) -> Result<Option<Selected>, Faulted> {
    let tables = ctx.tables();
    if ctx.charges {
        select_for(&tables, &ctx.prelude, member, ty, value, node)
    } else {
        Ok(dispatch::select_for(
            &tables,
            &ctx.prelude,
            member,
            ty,
            value,
        ))
    }
}

/// A selected row's operands unpacked, at the run's price.
pub(super) fn unpacked(
    ctx: &Ctx,
    args: &mut [Value],
    spot: usize,
    (row, bindings): (&ir::DispatchRow, &[(usize, Type)]),
    (eq, cmp): (bool, bool),
    node: usize,
) -> Result<bool, Faulted> {
    if ctx.charges {
        let tables = ctx.tables();
        unpack(
            args,
            spot,
            (row, bindings),
            (eq, cmp),
            (&tables, &ctx.prelude),
            node,
        )
    } else {
        dispatch::unpack(args, spot, row, bindings, eq, cmp, ctx)
            .map_err(|reason| fail(node, reason))
    }
}

/// A row's type with its bindings in place (`substitute_bindings`), at
/// the run's price.
pub(super) fn bound(
    ctx: &Ctx,
    ty: &Type,
    bindings: &[(usize, Type)],
    node: usize,
) -> Result<Type, Faulted> {
    if ctx.charges {
        substitute(&ctx.tables(), ty, bindings, node)
    } else {
        Ok(dispatch::substitute(ty, bindings))
    }
}

/// A plain copy of a type (`materialize` with no bindings), at the run's
/// price.
pub(super) fn copied(
    ctx: &Ctx,
    ty: &Type,
    node: usize,
) -> Result<Type, Faulted> {
    if ctx.charges {
        copy(&ctx.tables(), ty, &[], &[], node)
    } else {
        Ok(dispatch::copy(ty))
    }
}

/// `materialize` over `tables`: the parameters' count, then the copy.
pub(super) fn copy(
    tables: &ir::Tables,
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    node: usize,
) -> Result<Type, Faulted> {
    pay(units(parameters.len()), node)?;
    let bindings: Vec<_> =
        parameters.iter().copied().zip(arguments.iter()).collect();
    let mut done =
        calls::type_mode((tables, &mut Ok), ty, &bindings, (true, true), node)?;
    Ok(done.0.pop().expect("copied type"))
}

/// `substitute_bindings`: the bindings' count, then the copy.
pub(super) fn substitute(
    tables: &ir::Tables,
    ty: &Type,
    bindings: &[(usize, Type)],
    node: usize,
) -> Result<Type, Faulted> {
    pay(units(bindings.len()), node)?;
    let borrowed: Vec<_> = bindings
        .iter()
        .map(|(parameter, ty)| (*parameter, ty))
        .collect();
    let mut done =
        calls::type_mode((tables, &mut Ok), ty, &borrowed, (true, true), node)?;
    Ok(done.0.pop().expect("substituted type"))
}

fn children<'a>(
    ty: &'a Type,
    nodes: &mut Vec<&'a Type>,
    node: usize,
) -> Result<(), Faulted> {
    match ty {
        Type::Meaning { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Packed(arguments)
        | Type::All(arguments)
        | Type::Sum(arguments) => {
            pay(units(arguments.len()), node)?;
            nodes.extend(arguments);
        }
        Type::Array { element, length } => {
            pay(2, node)?;
            nodes.push(element);
            nodes.push(length);
        }
        Type::Function { parameter, result } => {
            pay(2, node)?;
            nodes.push(parameter);
            nodes.push(result);
        }
        Type::Not(inner) => {
            pay(1, node)?;
            nodes.push(inner);
        }
        Type::Unit
        | Type::Number(_)
        | Type::Parameter(_)
        | Type::Session(_) => {}
    }
    Ok(())
}

fn limbs(a: &fipe::token::Magnitude, b: &fipe::token::Magnitude) -> u64 {
    units(a.bit_length().max(b.bit_length()).div_ceil(64))
}

/// `equal`, `nominal` deciding (and paying for) two meaning indices.
fn equal(
    a: &Type,
    b: &Type,
    node: usize,
    nominal: &mut impl FnMut(usize, usize) -> Result<bool, Faulted>,
) -> Result<bool, Faulted> {
    let mut nodes = vec![(a, b)];
    while let Some((a, b)) = nodes.pop() {
        pay(1, node)?;
        match (a, b) {
            (
                Type::Meaning {
                    index: i,
                    arguments: a,
                },
                Type::Meaning {
                    index: j,
                    arguments: b,
                },
            ) => {
                if !nominal(*i, *j)? || a.len() != b.len() {
                    return Ok(false);
                }
                pay(units(a.len()), node)?;
                nodes.extend(a.iter().zip(b));
            }
            (Type::Tuple(a), Type::Tuple(b))
            | (Type::Packed(a), Type::Packed(b))
            | (Type::All(a), Type::All(b))
            | (Type::Sum(a), Type::Sum(b)) => {
                if a.len() != b.len() {
                    return Ok(false);
                }
                pay(units(a.len()), node)?;
                nodes.extend(a.iter().zip(b));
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
            (Type::Parameter(a), Type::Parameter(b))
            | (Type::Session(a), Type::Session(b))
                if a == b => {}
            (Type::Number(a), Type::Number(b)) => {
                pay(limbs(a, b), node)?;
                if a != b {
                    return Ok(false);
                }
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

fn equal_current(a: &Type, b: &Type, node: usize) -> Result<bool, Faulted> {
    equal(a, b, node, &mut |i, j| Ok(i == j))
}

/// The distinct meanings of `roots`, as `capture_bindings` stamps them.
fn meanings(roots: &[&Type]) -> Vec<usize> {
    let mut pending = roots.to_vec();
    let mut found = Vec::new();
    while let Some(ty) = pending.pop() {
        if let Type::Meaning { index, .. } = ty {
            if !found.contains(index) {
                found.push(*index);
            }
        }
        match ty {
            Type::Meaning { arguments, .. }
            | Type::Tuple(arguments)
            | Type::Packed(arguments)
            | Type::All(arguments)
            | Type::Sum(arguments) => pending.extend(arguments),
            Type::Array { element, length } => {
                pending.push(element);
                pending.push(length);
            }
            Type::Function { parameter, result } => {
                pending.push(parameter);
                pending.push(result);
            }
            Type::Not(inner) => pending.push(inner),
            Type::Unit
            | Type::Number(_)
            | Type::Parameter(_)
            | Type::Session(_) => {}
        }
    }
    found
}

/// `equal_bindings` of an expected type under `associated` against a
/// pack's source under its own association.
fn equal_bindings(
    a: &Type,
    associated: &[usize],
    packed: &Packed,
    node: usize,
) -> Result<bool, Faulted> {
    let own = meanings(&[packed.source_type(), packed.target_type()]);
    let count = units(associated.len().saturating_add(own.len()));
    equal(a, packed.source_type(), node, &mut |i, j| {
        pay(count, node)?;
        Ok(i == j && associated.contains(&i) && own.contains(&j))
    })
}

/// `capture_bindings`: the distinct meanings of `roots`.
pub(super) fn capture_bindings(
    roots: &[&Type],
    tables: &ir::Tables,
    node: usize,
) -> Result<Vec<usize>, Faulted> {
    pay(units(roots.len()), node)?;
    let mut pending = roots.to_vec();
    let mut bindings: Vec<usize> = Vec::new();
    while let Some(ty) = pending.pop() {
        pay(1, node)?;
        if let Type::Meaning { index, .. } = ty {
            if tables.meanings.get(*index).is_none() {
                return Err(host(node, "invalid packed type"));
            }
            pay(units(bindings.len()), node)?;
            if !bindings.contains(index) {
                pay(1, node)?;
                bindings.push(*index);
            }
        }
        children(ty, &mut pending, node)?;
    }
    Ok(bindings)
}

/// `concrete`: no parameter and no session meaning.
pub(super) fn concrete(ty: &Type, node: usize) -> Result<bool, Faulted> {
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
    let mut nodes = vec![(pattern, actual)];
    while let Some((pattern, actual)) = nodes.pop() {
        pay(1, node)?;
        match (pattern, actual) {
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
                    if !equal_current(bound, actual, node)? {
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

/// `resource::select`: each row matched, each binding copied.
fn select(
    tables: &ir::Tables,
    member: usize,
    receiver: &Type,
    argument: Option<&Type>,
    node: usize,
) -> Result<Option<Selected>, Faulted> {
    let rows = tables
        .dispatch
        .get(member)
        .ok_or_else(|| host(node, "invalid dispatch reference"))?;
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
        if matches!(row.target, ir::Implementation::Field(_)) {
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
pub(super) fn select_for(
    tables: &ir::Tables,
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
            return Err(host(node, "nonconcrete resource receiver"));
        }
    }
    let head = value.and_then(|v| dispatch::tag(v, prelude)).or(match ty {
        Some(Type::Meaning { index, .. }) => Some(*index),
        _ => None,
    });
    Ok(head.and_then(|head| dispatch::select_by_head(tables, member, head)))
}

fn packed_select(
    tables: &ir::Tables,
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
                    matches!(row.target, ir::Implementation::Field(_)),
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
            return Err(host(node, "packed layers do not agree"));
        }
        if !fit(packed.value(), &source.0[0], tables, prelude, node)? {
            return Err(host(node, "packed source has no valid receiver"));
        }
        value = packed.value();
        explicit = None;
    }
    Ok(None)
}

/// Both metadata roots of each layer, before any priority return.
fn preflight(
    value: &Value,
    tables: &ir::Tables,
    node: usize,
) -> Result<(), Faulted> {
    validate_current(value, tables, node)?;
    let mut value = value;
    while let Value::Packed(packed) = value {
        drop(packed_type(packed, false, tables, node)?);
        drop(packed_type(packed, true, tables, node)?);
        value = packed.value();
    }
    Ok(())
}

fn allocation(value: &Value) -> Option<(u8, usize)> {
    Some(match value {
        Value::Seq(x) => (0, std::rc::Rc::as_ptr(x).cast::<()>() as usize),
        Value::Tuple(x) => (1, std::rc::Rc::as_ptr(x).cast::<()>() as usize),
        Value::Record(x) => (2, std::rc::Rc::as_ptr(x).cast::<()>() as usize),
        Value::Packed(x) => (3, std::rc::Rc::as_ptr(x).cast::<()>() as usize),
        Value::Function(x) => (4, std::rc::Rc::as_ptr(x).cast::<()>() as usize),
        _ => return None,
    })
}

/// `data_only`: one unit per value visited and per edge, each shared
/// allocation once; false at a resource.
fn data_only(value: &Value, node: usize) -> Result<bool, Faulted> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        pay(1, node)?;
        if allocation(value).is_some_and(|key| !seen.insert(key)) {
            continue;
        }
        match value {
            Value::Resource(_) => return Ok(false),
            Value::Seq(x) | Value::Tuple(x) => {
                pay(units(x.len()), node)?;
                pending.extend(x.iter());
            }
            Value::Record(x) => {
                pay(units(x.fields.len()), node)?;
                pending.extend(&x.fields);
            }
            Value::Packed(x) => pending.push(x.value()),
            Value::Function(x) => {
                pay(units(x.captures.len() + x.filled.len()), node)?;
                pending.extend(&x.captures);
                pending.extend(&x.filled);
            }
            _ => {}
        }
    }
    Ok(true)
}

/// `validate_current`: a data-only value is valid; otherwise each
/// resource's type is read over the current meanings and each pack's
/// metadata and layers checked, each shared allocation once.
fn validate_current(
    value: &Value,
    tables: &ir::Tables,
    node: usize,
) -> Result<(), Faulted> {
    if data_only(value, node)? {
        return Ok(());
    }
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        pay(1, node)?;
        if allocation(value).is_some_and(|key| !seen.insert(key)) {
            continue;
        }
        match value {
            Value::Resource(reference) => {
                drop(current(reference, tables, node)?);
            }
            Value::Packed(packed) => {
                drop(packed_type(packed, false, tables, node)?);
                drop(packed_type(packed, true, tables, node)?);
                if let Value::Packed(inner) = packed.value() {
                    if !packed_link(packed, inner, node)? {
                        return Err(host(node, "packed layers do not agree"));
                    }
                }
                pending.push(packed.value());
            }
            Value::Seq(x) | Value::Tuple(x) => {
                pay(units(x.len()), node)?;
                pending.extend(x.iter());
            }
            Value::Record(x) => {
                pay(units(x.fields.len()), node)?;
                pending.extend(&x.fields);
            }
            Value::Function(x) => {
                pay(units(x.captures.len() + x.filled.len()), node)?;
                pending.extend(&x.captures);
                pending.extend(&x.filled);
            }
            _ => {}
        }
    }
    Ok(())
}

/// `packed_type`: a pack's source or target over the run's meanings,
/// through its association when it holds a resource, at the VM's price.
fn packed_type(
    packed: &Packed,
    target: bool,
    tables: &ir::Tables,
    node: usize,
) -> Result<Types, Faulted> {
    let (ty, spent) = packed.current_type(target, tables, left());
    let ty = ty.map(|ty| Types(vec![ty]));
    pay(spent, node)?;
    ty.map_err(|reason| fail(node, reason))
}

/// `packed_link`: an outer pack's source against its inner pack's
/// target, under both associations, at the VM's price.
fn packed_link(
    outer: &Packed,
    inner: &Packed,
    node: usize,
) -> Result<bool, Faulted> {
    let (linked, spent) = outer.links(inner, left());
    pay(spent, node)?;
    linked.map_err(|reason| fail(node, reason))
}

/// `fits::retained_receiver`.
fn retained_receiver(
    value: &Value,
    ty: &Type,
    field: bool,
    tables: &ir::Tables,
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
fn fit(
    value: &Value,
    ty: &Type,
    tables: &ir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<bool, Faulted> {
    let empty = ir::Tables::default();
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
            ) => data_only(value, node)?,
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
    (tables, prelude): (&ir::Tables, &Prelude),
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
            matches!(value, Value::F32(_))
        }
        Some(_) if Some(*index) == prelude.f64 => {
            matches!(value, Value::F64(_))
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

/// `fits::opaque` of a source or retained receiver: Host-built data, or
/// a checked pack whose target is the opaque type itself, validated.
fn opaque(
    value: &Value,
    ty: &Type,
    tables: &ir::Tables,
    node: usize,
) -> Result<bool, Faulted> {
    if data_only(value, node)? {
        return super::fits::host_built(value, ty, tables, &mut |units| {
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

/// `dispatch::unpack` at the full price: every operand preflighted, the
/// receiver opened to the selected row, a comparison's other operands
/// opened alike; the operands change only when admitted.
fn unpack(
    args: &mut [Value],
    spot: usize,
    (row, bindings): (&ir::DispatchRow, &[(usize, Type)]),
    (eq, cmp): (bool, bool),
    (tables, prelude): (&ir::Tables, &Prelude),
    node: usize,
) -> Result<bool, Faulted> {
    let receiver =
        Types(vec![substitute(tables, &row.receiver, bindings, node)?]);
    for value in args.iter() {
        preflight(value, tables, node)?;
    }
    if spot >= args.len() {
        return Ok(true);
    }
    let field = matches!(row.target, ir::Implementation::Field(_));
    let Some((opened, retained)) =
        open_for(&args[spot], &receiver.0[0], field, tables, prelude, node)?
    else {
        return Err(host(
            node,
            "packed receiver does not fit its selected row",
        ));
    };
    let mut replacements = vec![(spot, opened.clone())];
    if (eq || cmp)
        && !comparison_operands(
            args,
            spot,
            &receiver.0[0],
            (eq, retained),
            (tables, prelude),
            &mut replacements,
            node,
        )?
    {
        return Ok(false);
    }
    for (index, value) in replacements {
        args[index] = value;
    }
    Ok(true)
}

fn open_for<'a>(
    value: &'a Value,
    receiver: &Type,
    field: bool,
    tables: &ir::Tables,
    prelude: &Prelude,
    node: usize,
) -> Result<Option<(&'a Value, bool)>, Faulted> {
    let mut value = value;
    while let Value::Packed(packed) = value {
        let target = packed_type(packed, true, tables, node)?;
        let source = packed_type(packed, false, tables, node)?;
        if equal_current(receiver, &target.0[0], node)?
            && retained_receiver(value, receiver, field, tables, prelude, node)?
        {
            return Ok(Some((value, true)));
        }
        if !fit(packed.value(), &source.0[0], tables, prelude, node)? {
            return Ok(None);
        }
        if let Value::Packed(inner) = packed.value() {
            if !packed_link(packed, inner, node)? {
                return Ok(None);
            }
            value = packed.value();
        } else {
            return if equal_current(receiver, &source.0[0], node)? {
                Ok(Some((packed.value(), false)))
            } else {
                Ok(None)
            };
        }
    }
    Ok(Some((value, false)))
}

fn comparison_operands(
    args: &[Value],
    spot: usize,
    receiver: &Type,
    (eq, retained): (bool, bool),
    (tables, prelude): (&ir::Tables, &Prelude),
    replace: &mut Vec<(usize, Value)>,
    node: usize,
) -> Result<bool, Faulted> {
    let value = &args[spot];
    if retained {
        for (index, other) in args.iter().enumerate() {
            if index == spot {
                continue;
            }
            if matches!(other, Value::Packed(_)) {
                let Some((opened, true)) =
                    open_for(other, receiver, false, tables, prelude, node)?
                else {
                    return Err(host(
                        node,
                        "packed comparison operand does not fit its wrapper",
                    ));
                };
                replace.push((index, opened.clone()));
            } else if !retained_receiver(
                other, receiver, false, tables, prelude, node,
            )? {
                return Err(host(
                    node,
                    "comparison operand does not fit its wrapper",
                ));
            }
        }
        return Ok(true);
    }
    for (index, other) in args.iter().enumerate() {
        if index == spot {
            continue;
        }
        if let Value::Packed(other) = other {
            let source = packed_type(other, false, tables, node)?;
            if !fit(other.value(), &source.0[0], tables, prelude, node)? {
                return Err(host(
                    node,
                    "packed comparison source has no valid receiver",
                ));
            }
        }
    }
    for (index, other) in args.iter().enumerate() {
        if index == spot {
            continue;
        }
        if resource_pair(value, other, tables, node)? == Some(false) {
            return if eq {
                Ok(false)
            } else {
                Err(fail(
                    node,
                    Reason::Message(
                        "different resource types have no intrinsic ordering"
                            .into(),
                    ),
                ))
            };
        }
        if let (Value::Packed(this), Value::Packed(that)) = (value, other) {
            if eq
                && !equal_current(this.source_type(), that.source_type(), node)?
            {
                return Ok(false);
            }
        }
        let opened = if matches!(other, Value::Packed(_)) {
            open_for(other, receiver, false, tables, prelude, node)?
                .map(|(opened, _)| opened)
        } else {
            fit(other, receiver, tables, prelude, node)?.then_some(other)
        };
        let Some(opened) = opened else {
            let message = if matches!(other, Value::Packed(_)) {
                "different structural sources have no intrinsic ordering"
            } else {
                "different sources have no intrinsic ordering"
            };
            return if eq {
                Ok(false)
            } else {
                Err(fail(node, Reason::Message(message.into())))
            };
        };
        if matches!(other, Value::Packed(_)) {
            replace.push((index, opened.clone()));
        }
    }
    Ok(true)
}

/// `dispatch::resource_pair`: whether two values that are not both
/// data have the same current resource type, a resource's or a pack's
/// source; `None` when neither has one.
pub(super) fn resource_pair(
    a: &Value,
    b: &Value,
    tables: &ir::Tables,
    node: usize,
) -> Result<Option<bool>, Faulted> {
    if data_only(a, node)? && data_only(b, node)? {
        return Ok(None);
    }
    validate_current(a, tables, node)?;
    validate_current(b, tables, node)?;
    let current = |value: &Value| -> Result<Option<Types>, Faulted> {
        match value {
            Value::Resource(x) => {
                Ok(Some(Types(vec![current(x, tables, node)?])))
            }
            Value::Packed(x) => packed_type(x, false, tables, node).map(Some),
            _ => Ok(None),
        }
    };
    match (current(a)?, current(b)?) {
        (Some(a), Some(b)) => equal_current(&a.0[0], &b.0[0], node).map(Some),
        (None, None) => Ok(None),
        _ => Ok(Some(false)),
    }
}

/// `Machine::field_value` of a pack: the payload must fit its source.
pub(super) fn field(
    ctx: &Ctx,
    packed: &Packed,
    value: &Value,
    node: usize,
) -> Result<(), Faulted> {
    let tables = ctx.tables();
    validate_current(value, &tables, node)?;
    let source = packed_type(packed, false, &tables, node)?;
    if fit(packed.value(), &source.0[0], &tables, &ctx.prelude, node)? {
        Ok(())
    } else {
        Err(host(node, "packed source has no valid receiver"))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Free {
    Parameter(usize),
    Session(usize),
}

#[derive(Default, Clone, PartialEq, Eq)]
struct Summary {
    resource: bool,
    exposed: BTreeSet<usize>,
    demanded: BTreeSet<usize>,
    unresolved: BTreeSet<Free>,
}

impl Summary {
    fn merge(&mut self, other: &Self, node: usize) -> Result<(), Faulted> {
        pay(1, node)?;
        self.resource |= other.resource;
        for p in &other.exposed {
            pay(1, node)?;
            self.exposed.insert(*p);
        }
        for p in &other.demanded {
            pay(1, node)?;
            self.demanded.insert(*p);
        }
        for p in &other.unresolved {
            pay(1, node)?;
            self.unresolved.insert(*p);
        }
        Ok(())
    }

    fn demand(
        &mut self,
        ty: &Type,
        formals: &[usize],
        node: usize,
    ) -> Result<(), Faulted> {
        let mut nodes = vec![ty];
        while let Some(next) = nodes.pop() {
            pay(1, node)?;
            match next {
                Type::Parameter(p) => {
                    pay(units(formals.len()), node)?;
                    if formals.contains(p) {
                        self.demanded.insert(*p);
                    } else {
                        self.unresolved.insert(Free::Parameter(*p));
                    }
                }
                Type::Session(p) => {
                    self.unresolved.insert(Free::Session(*p));
                }
                _ => children(next, &mut nodes, node)?,
            }
        }
        Ok(())
    }

    fn len(&self) -> usize {
        self.exposed.len() + self.demanded.len() + self.unresolved.len()
    }
}

struct Template {
    parameters: Vec<usize>,
    resource: bool,
    constructors: Vec<Vec<Types>>,
    stamped: bool,
    summary: Summary,
}

/// `resource::Frozen` of a resource-priced run: the expected type, its
/// meanings' templates and the meanings of its association.
pub(super) struct Frozen {
    root: Types,
    templates: BTreeMap<usize, Template>,
    prelude: std::rc::Rc<Prelude>,
    label: String,
    /// The root is a resource type, whose witness capture paid.
    direct: bool,
    association: Vec<usize>,
}

fn nominals(
    ty: &Type,
    pending: &mut Vec<usize>,
    node: usize,
) -> Result<(), Faulted> {
    let mut nodes = vec![ty];
    while let Some(next) = nodes.pop() {
        pay(1, node)?;
        if let Type::Meaning { index, .. } = next {
            pending.push(*index);
        }
        children(next, &mut nodes, node)?;
    }
    Ok(())
}

fn capture_templates(
    root: &Type,
    tables: &ir::Tables,
    node: usize,
) -> Result<BTreeMap<usize, Template>, Faulted> {
    let mut pending = Vec::new();
    nominals(root, &mut pending, node)?;
    let mut templates = BTreeMap::new();
    while let Some(index) = pending.pop() {
        pay(1, node)?;
        if templates.contains_key(&index) {
            continue;
        }
        let Some(meaning) = tables.meanings.get(index) else {
            return Err(host(node, "invalid resource type"));
        };
        pay(units(meaning.parameters.len()), node)?;
        let mut template = Template {
            parameters: meaning.parameters.clone(),
            resource: meaning.resource,
            constructors: Vec::new(),
            stamped: false,
            summary: Summary::default(),
        };
        if !meaning.resource {
            for constructor in &meaning.constructors {
                pay(1, node)?;
                let mut fields = Vec::new();
                for field in &constructor.fields {
                    pay(1, node)?;
                    let copied = copy(tables, &field.ty, &[], &[], node)?;
                    nominals(&copied, &mut pending, node)?;
                    fields.push(Types(vec![copied]));
                }
                template.constructors.push(fields);
            }
        }
        templates.insert(index, template);
    }
    Ok(templates)
}

impl Frozen {
    /// `Frozen::capture` when the run charges resources.
    pub(super) fn capture(
        ctx: &Ctx,
        ty: &Type,
        node: usize,
    ) -> Result<Self, Faulted> {
        let tables = ctx.tables();
        let root = Types(vec![copy(&tables, ty, &[], &[], node)?]);
        let templates = capture_templates(&root.0[0], &tables, node)?;
        let label = match &root.0[0] {
            Type::Meaning { index, .. } => tables
                .meanings
                .get(*index)
                .map_or("checked value", |m| m.label.as_str()),
            _ => "checked value",
        };
        pay(units(label.len()), node)?;
        let mut frozen = Self {
            label: label.into(),
            root,
            templates,
            prelude: std::rc::Rc::clone(&ctx.prelude),
            direct: false,
            association: Vec::new(),
        };
        loop {
            let mut changed = false;
            pay(units(frozen.templates.len()), node)?;
            let keys: Vec<_> = frozen.templates.keys().copied().collect();
            for index in keys {
                pay(1, node)?;
                let template = &frozen.templates[&index];
                let mut summary = Summary::default();
                for constructor in &template.constructors {
                    for field in constructor {
                        let part = frozen.summary(
                            &field.0[0],
                            &template.parameters,
                            node,
                        )?;
                        summary.merge(&part, node)?;
                    }
                }
                pay(units(summary.len() + template.summary.len()), node)?;
                if summary != template.summary {
                    frozen
                        .templates
                        .get_mut(&index)
                        .expect("template")
                        .summary = summary;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        frozen.finish_capture(&tables, node)?;
        Ok(frozen)
    }

    fn finish_capture(
        &mut self,
        tables: &ir::Tables,
        node: usize,
    ) -> Result<(), Faulted> {
        let summary = self.summary(&self.root.0[0], &[], node)?;
        if !summary.unresolved.is_empty() {
            return Err(host(node, "nonconcrete resource identity"));
        }
        for index in self.required_stamps(node)? {
            pay(1, node)?;
            self.templates.get_mut(&index).expect("template").stamped = true;
        }
        if let Type::Meaning { index, .. } = &self.root.0[0] {
            if self.templates[index].resource {
                self.witness(&self.root.0[0], node)?;
                self.direct = true;
            }
        }
        pay(1, node)?;
        let mut roots = vec![&self.root.0[0]];
        for template in self.templates.values() {
            pay(1, node)?;
            for constructor in &template.constructors {
                pay(1, node)?;
                for field in constructor {
                    pay(1, node)?;
                    roots.push(&field.0[0]);
                }
            }
        }
        self.association = capture_bindings(&roots, tables, node)?;
        Ok(())
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn summary(
        &self,
        ty: &Type,
        formals: &[usize],
        node: usize,
    ) -> Result<Summary, Faulted> {
        enum Job<'a> {
            Read(&'a Type),
            Join(&'a Type, usize),
        }
        let mut jobs = vec![Job::Read(ty)];
        let mut done: Vec<Summary> = Vec::new();
        while let Some(job) = jobs.pop() {
            pay(1, node)?;
            match job {
                Job::Read(next) => {
                    let mut immediate = Summary::default();
                    let descend = match next {
                        Type::Parameter(p) => {
                            pay(units(formals.len()), node)?;
                            if formals.contains(p) {
                                immediate.exposed.insert(*p);
                            }
                            false
                        }
                        Type::Meaning { index, arguments } => {
                            let template = &self.templates[index];
                            if template.resource {
                                immediate.resource = true;
                                for argument in arguments {
                                    immediate
                                        .demand(argument, formals, node)?;
                                }
                                false
                            } else if Some(*index) == self.prelude.vec
                                || Some(*index) == self.prelude.deque
                            {
                                true
                            } else {
                                !template.constructors.is_empty()
                            }
                        }
                        Type::Tuple(_) | Type::Packed(_) => true,
                        Type::Array { length, .. } => !matches!(
                            length.as_ref(),
                            Type::Number(n) if n.to_u64() == Some(0)
                        ),
                        _ => false,
                    };
                    if !descend {
                        done.push(immediate);
                        continue;
                    }
                    let mut parts = Vec::new();
                    match next {
                        Type::Array { element, .. } => {
                            pay(1, node)?;
                            parts.push(element.as_ref());
                        }
                        _ => children(next, &mut parts, node)?,
                    }
                    jobs.push(Job::Join(next, parts.len()));
                    jobs.extend(parts.into_iter().rev().map(Job::Read));
                }
                Job::Join(next, count) => {
                    let values = done.split_off(done.len() - count);
                    let joined =
                        self.joined_summary(next, &values, formals, node)?;
                    done.push(joined);
                }
            }
        }
        Ok(done.pop().expect("summary"))
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn joined_summary(
        &self,
        next: &Type,
        values: &[Summary],
        formals: &[usize],
        node: usize,
    ) -> Result<Summary, Faulted> {
        let mut result = Summary::default();
        if let Type::Meaning { index, arguments } = next {
            if Some(*index) == self.prelude.vec
                || Some(*index) == self.prelude.deque
            {
                if let Some(element) = values.first() {
                    result.merge(element, node)?;
                }
            } else {
                let template = &self.templates[index];
                result.resource = template.summary.resource;
                for free in &template.summary.unresolved {
                    pay(1, node)?;
                    result.unresolved.insert(*free);
                }
                for (position, parameter) in
                    template.parameters.iter().enumerate()
                {
                    pay(1, node)?;
                    if template.summary.exposed.contains(parameter) {
                        if let Some(value) = values.get(position) {
                            result.merge(value, node)?;
                        }
                    }
                    if template.summary.demanded.contains(parameter) {
                        if let Some(argument) = arguments.get(position) {
                            result.demand(argument, formals, node)?;
                        }
                    }
                }
            }
        } else {
            for value in values {
                result.merge(value, node)?;
            }
        }
        Ok(result)
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn required_stamps(&self, node: usize) -> Result<BTreeSet<usize>, Faulted> {
        let mut required = BTreeSet::new();
        let mut expanded = BTreeSet::new();
        let mut nodes = vec![(&self.root.0[0], false)];
        while let Some((next, identity)) = nodes.pop() {
            pay(1, node)?;
            if let Type::Meaning { index, arguments } = next {
                let template = &self.templates[index];
                if identity || template.resource {
                    pay(units(required.len()).saturating_add(1), node)?;
                    required.insert(*index);
                    pay(units(arguments.len()), node)?;
                    nodes.extend(arguments.iter().map(|arg| (arg, true)));
                } else if Some(*index) == self.prelude.vec
                    || Some(*index) == self.prelude.deque
                {
                    if let Some(element) = arguments.first() {
                        nodes.push((element, false));
                    }
                } else if !template.constructors.is_empty() {
                    for (position, parameter) in
                        template.parameters.iter().enumerate()
                    {
                        pay(1, node)?;
                        if let Some(argument) = arguments.get(position) {
                            if template.summary.demanded.contains(parameter) {
                                nodes.push((argument, true));
                            }
                            if template.summary.exposed.contains(parameter) {
                                nodes.push((argument, false));
                            }
                        }
                    }
                    pay(units(expanded.len()).saturating_add(1), node)?;
                    if expanded.insert(*index) {
                        for constructor in &template.constructors {
                            for field in constructor {
                                pay(1, node)?;
                                nodes.push((&field.0[0], false));
                            }
                        }
                    }
                }
            } else if identity {
                let mut parts = Vec::new();
                children(next, &mut parts, node)?;
                nodes.extend(parts.into_iter().map(|part| (part, true)));
            } else {
                match next {
                    Type::Tuple(parts) | Type::Packed(parts) => {
                        pay(units(parts.len()), node)?;
                        nodes.extend(parts.iter().map(|part| (part, false)));
                    }
                    Type::Array { element, length }
                        if !matches!(length.as_ref(),
                            Type::Number(n) if n.to_u64() == Some(0)) =>
                    {
                        nodes.push((element, false));
                    }
                    _ => {}
                }
            }
        }
        Ok(required)
    }

    /// The price of `witness`: the type copied over empty tables, each
    /// stamped meaning found among those met so far.
    fn witness(&self, ty: &Type, node: usize) -> Result<(), Faulted> {
        let empty = ir::Tables::default();
        let mut stamps: Vec<usize> = Vec::new();
        calls::type_mode(
            (&empty, &mut |index| {
                if !self.templates.get(&index).is_some_and(|t| t.stamped) {
                    return Err(host(node, "nonconcrete resource identity"));
                }
                for (local, known) in stamps.iter().enumerate() {
                    pay(1, node)?;
                    if *known == index {
                        return Ok(local);
                    }
                }
                pay(1, node)?;
                stamps.push(index);
                Ok(stamps.len() - 1)
            }),
            ty,
            &[],
            (true, true),
            node,
        )
        .map(drop)
    }

    /// The type a mismatched value is not, with its article.
    pub(super) fn named(&self) -> String {
        let vowel = self
            .label
            .chars()
            .next()
            .is_some_and(|c| "AEIOUaeiou".contains(c));
        format!("{} {}", if vowel { "an" } else { "a" }, self.label)
    }

    /// `Frozen::fits` when the run charges resources; a resource value's
    /// identities are read over `tables`, the run's.
    pub(super) fn fits(
        &self,
        value: &Value,
        tables: &ir::Tables,
        node: usize,
    ) -> Result<bool, Faulted> {
        let empty = ir::Tables::default();
        let root = copy(&empty, &self.root.0[0], &[], &[], node)?;
        let mut pending = vec![(value, Types(vec![root]))];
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
            let mut queue = |value, part: &Type| {
                let copied = copy(&empty, part, &[], &[], node)?;
                pending.push((value, Types(vec![copied])));
                Ok::<_, Faulted>(())
            };
            match (ty, value) {
                (Type::Meaning { .. }, value) => {
                    if !self.fits_nominal(
                        ty,
                        (value, tables),
                        &mut pending,
                        node,
                    )? {
                        return Ok(false);
                    }
                }
                (Type::Unit, Value::Unit)
                | (Type::Function { .. }, Value::Function(_)) => {}
                (Type::Tuple(parts), Value::Tuple(values)) => {
                    if parts.len() != values.len() {
                        return Ok(false);
                    }
                    for (part, value) in parts.iter().zip(values.iter()) {
                        queue(value, part)?;
                    }
                }
                (Type::Array { element, length }, Value::Seq(values)) => {
                    if let Type::Number(length) = length.as_ref() {
                        if length.to_u64() != u64::try_from(values.len()).ok() {
                            return Ok(false);
                        }
                    }
                    for value in values.iter() {
                        queue(value, element)?;
                    }
                }
                (Type::Packed(parts), Value::Packed(packed)) => {
                    let Some(part) =
                        self.packed_part(parts, packed, value, node)?
                    else {
                        return Ok(false);
                    };
                    queue(packed.value(), part)?;
                }
                (
                    Type::Parameter(_)
                    | Type::Session(_)
                    | Type::Number(_)
                    | Type::All(_)
                    | Type::Not(_)
                    | Type::Sum(_),
                    _,
                ) => {
                    if !data_only(value, node)? {
                        return Ok(false);
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn fits_nominal<'v>(
        &self,
        ty: &Type,
        (value, tables): (&'v Value, &ir::Tables),
        pending: &mut Vec<(&'v Value, Types)>,
        node: usize,
    ) -> Result<bool, Faulted> {
        let Type::Meaning { index, arguments } = ty else {
            unreachable!("nominal admission")
        };
        let empty = ir::Tables::default();
        let template = &self.templates[index];
        let prelude = &self.prelude;
        if template.resource {
            let Value::Resource(reference) = value else {
                return Ok(false);
            };
            // The expected witness: the root's, paid at capture, or this
            // type's now.
            if !self.direct {
                self.witness(ty, node)?;
            }
            // The VM compares the two witnesses identity by identity; one
            // run has one context, where an identity is a current meaning.
            // ponytail: an identity of another or a retired context fails
            // the whole type at once, unpaid, where the VM pays the walk
            // to it; the std host issues none. A per-identity answer from
            // `current_type` would close it.
            let Ok(actual) =
                reference.resource_type().current_type(tables, None).0
            else {
                return Ok(false);
            };
            let actual = Types(vec![actual]);
            return equal_current(ty, &actual.0[0], node);
        } else if Some(*index) == prelude.integer {
            return Ok(matches!(value, Value::Int(_) | Value::Big(_)));
        } else if Some(*index) == prelude.f32 {
            return Ok(matches!(value, Value::F32(_)));
        } else if Some(*index) == prelude.f64 {
            return Ok(matches!(value, Value::F64(_)));
        } else if Some(*index) == prelude.string {
            return Ok(matches!(value, Value::Text(_)));
        } else if Some(*index) == prelude.vec || Some(*index) == prelude.deque {
            let Value::Seq(values) = value else {
                return Ok(false);
            };
            if let Some(element) = arguments.first() {
                for value in values.iter() {
                    let copied = copy(&empty, element, &[], &[], node)?;
                    pending.push((value, Types(vec![copied])));
                }
            } else if !data_only(value, node)? {
                return Ok(false);
            }
        } else if template.constructors.is_empty() {
            if !data_only(value, node)? {
                // A pack would be checked against the identities this
                // expectation issued (see the module doc).
                return match value {
                    Value::Packed(_) => Err(resource_value(node)),
                    _ => Ok(false),
                };
            }
            if !super::fits::host_built(value, ty, tables, &mut |units| {
                pay(units, node)
            })? {
                return Ok(false);
            }
        } else {
            let Value::Record(record) = value else {
                return Ok(false);
            };
            if record.meaning != *index {
                return Ok(false);
            }
            let Some(fields) = template.constructors.get(record.constructor)
            else {
                return Ok(false);
            };
            if fields.len() != record.fields.len() {
                return Ok(false);
            }
            for (field, value) in fields.iter().zip(&record.fields) {
                let copied = copy(
                    &empty,
                    &field.0[0],
                    &template.parameters,
                    arguments,
                    node,
                )?;
                pending.push((value, Types(vec![copied])));
            }
        }
        Ok(true)
    }

    fn packed_part<'a>(
        &self,
        parts: &'a [Type],
        packed: &Packed,
        value: &Value,
        node: usize,
    ) -> Result<Option<&'a Type>, Faulted> {
        let mut found = None;
        for part in parts {
            if equal_bindings(part, &self.association, packed, node)? {
                found = Some(part);
                break;
            }
        }
        let Some(part) = found else { return Ok(None) };
        if !data_only(value, node)? {
            return Err(resource_value(node));
        }
        Ok(Some(part))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fipe::value::resource::{ResourceDomain, ResourceType};
    use std::rc::Rc;

    /// An `Instant` of another check's tables: none of its identities is
    /// the run's.
    fn foreign() -> Value {
        let mut declarations = fipe::decl::Declarations::new();
        for (name, text) in fipe::library::time::DECLARATIONS {
            declarations.module(name, text).unwrap();
        }
        let module = fipe::parse::parse(fipe::lex::lex(
            "use time_types\nf: time_types.Instant -> Integer = _ => 1\n1",
        ))
        .unwrap();
        let unit = fipe::check::check(
            &module,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
        let ty =
            ResourceType::registered(&unit.tables(), "time_types", "Instant")
                .unwrap();
        ResourceDomain::new().issue(&ty, Rc::from(&b"foreign"[..]))
    }

    fn fault() -> Option<Reason> {
        start::with(|state| state.fault.take()).map(|fault| fault.reason)
    }

    fn message(text: &str) -> Reason {
        Reason::Message(text.into())
    }

    /// The resource arms of a carried run, on Instants the run's tables
    /// issue: fitting, the pair, selection, the walks and a reply.
    fn resource_arms(out: &mut Value) -> u32 {
        use super::super::walk;
        let ctx = Ctx::get();
        assert!(ctx.charges, "a carried run pays the full price");
        let node = ctx.program.bodies[ctx.program.main].node;
        let tables = ctx.tables();
        let issued =
            ResourceType::registered(&tables, "time_types", "Instant").unwrap();
        let instant = issued.current_type(&tables, None).0.unwrap();
        let domain = ResourceDomain::new();
        let a = domain.issue(&issued, Rc::from(&b"a"[..]));
        let b = domain.issue(&issued, Rc::from(&b"b"[..]));
        let other = foreign();
        let int = Value::Int(1);
        let prelude = &ctx.prelude;
        // A resource's type costs what the VM's `current` costs; it fits
        // that type, and a foreign one Faults there.
        let before = start::with(|state| state.charged);
        let price = issued.current_type(&tables, None).1;
        let read = Types(vec![current(
            match &a {
                Value::Resource(reference) => reference,
                _ => unreachable!(),
            },
            &tables,
            node,
        )
        .unwrap()]);
        assert!(dispatch::equal(&read.0[0], &instant));
        assert_eq!(start::with(|state| state.charged) - before, price);
        assert!(fit(&a, &instant, &tables, prelude, node).unwrap());
        assert!(!fit(&int, &instant, &tables, prelude, node).unwrap());
        assert!(fit(&other, &instant, &tables, prelude, node).is_err());
        assert!(matches!(fault(), Some(Reason::Host(_))));
        // The pair compares current types.
        assert_eq!(resource_pair(&a, &b, &tables, node), Ok(Some(true)));
        assert_eq!(resource_pair(&a, &int, &tables, node), Ok(Some(false)));
        assert_eq!(resource_pair(&int, &int, &tables, node), Ok(None));
        assert!(resource_pair(&a, &other, &tables, node).is_err());
        assert!(matches!(fault(), Some(Reason::Host(_))));
        // A resource receiver selects by its current type, among the
        // member's rows: one the tables lack is refused there.
        assert!(
            select_for(&tables, prelude, usize::MAX, None, Some(&a), node)
                .is_err()
        );
        assert_eq!(
            fault(),
            Some(Reason::Host("invalid dispatch reference".into()))
        );
        // The reply expectation: only a resource of its type fits.
        drop(tables);
        let expected = Frozen::capture(&ctx, &instant, node).unwrap();
        let tables = ctx.tables();
        assert!(expected.fits(&a, &tables, node).unwrap());
        assert!(!expected.fits(&int, &tables, node).unwrap());
        assert!(!expected.fits(&other, &tables, node).unwrap());
        drop(tables);
        // The walks: no intrinsic equality or order, `<resource>` shown.
        assert!(walk::eq(&ctx, a.clone(), b.clone(), node).is_err());
        assert_eq!(
            fault(),
            Some(message("resource has no intrinsic equality"))
        );
        assert_eq!(
            walk::eq(&ctx, a.clone(), int.clone(), node),
            Ok(prelude.bool(false))
        );
        assert!(walk::cmp(&ctx, a.clone(), b, node).is_err());
        assert_eq!(
            fault(),
            Some(message("resource has no intrinsic ordering"))
        );
        assert!(walk::cmp(&ctx, a.clone(), int, node).is_err());
        assert_eq!(
            fault(),
            Some(message(
                "different resource types have no intrinsic ordering"
            ))
        );
        let pair = Value::Tuple(Rc::new(vec![a, Value::Int(2)]));
        assert_eq!(
            walk::show(&ctx, pair, node),
            Ok(Value::text("(<resource>, 2)"))
        );
        *out = Value::Int(1);
        0
    }

    /// A script's record, bare or packed to a claim other than `Src`, or
    /// a pack to a script's type, does not fit the host's opaque `Src` on
    /// any of the three native fits (the reply's, the carried reply's and
    /// a receiver's); the host's own `Entry`, the Prelude's, text, a pack
    /// of such data and a script's record packed to `Src` itself do. A
    /// receiver's resource pack fits only at its own target.
    fn opaque_fits(out: &mut Value) -> u32 {
        let ctx = Ctx::get();
        assert!(ctx.charges, "a carried run pays the full price");
        let node = ctx.program.bodies[ctx.program.main].node;
        let tables = ctx.tables();
        let index = |label: &str| {
            tables
                .meanings
                .iter()
                .position(|m| m.label == label)
                .unwrap()
        };
        let record = |label: &str, fields: usize| {
            Value::Record(Rc::new(fipe::value::Record {
                meaning: index(label),
                constructor: 0,
                fields: vec![Value::Int(1); fields],
            }))
        };
        let src = Type::Meaning {
            index: index("Src"),
            arguments: vec![],
        };
        let prelude = &ctx.prelude;
        let k = Type::Meaning {
            index: index("K"),
            arguments: vec![],
        };
        let packed = |source, target, payload: Value| {
            Value::Packed(Rc::new(
                fipe::value::Packed::from_data(source, target, &payload)
                    .unwrap(),
            ))
        };
        let show = Type::Meaning {
            index: tables
                .meanings
                .iter()
                .position(|m| {
                    m.label == "Show"
                        && Some(m.namespace) == tables.prelude_namespace
                })
                .unwrap(),
            arguments: vec![],
        };
        let integer = Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: vec![],
        };
        let cases = [
            (packed(k.clone(), src.clone(), record("K", 1)), true),
            (packed(integer, show.clone(), Value::Int(1)), true),
            (packed(Type::Unit, k.clone(), Value::Unit), false),
            (packed(k.clone(), show.clone(), record("K", 1)), false),
            (prelude.just(packed(k, show.clone(), record("K", 1))), false),
            (Value::text("in.txt"), true),
            (record("Entry", 4), true),
            (prelude.just(Value::Int(1)), true),
            (record("K", 1), false),
            (prelude.just(record("K", 1)), false),
            (
                Value::Tuple(Rc::new(vec![Value::Unit, record("K", 1)])),
                false,
            ),
        ];
        for (value, fits) in &cases {
            let mut free = |_| Ok(());
            assert_eq!(
                super::super::fits::fits(
                    value, &src, &tables, prelude, &mut free
                ),
                Ok(*fits),
                "{value:?}"
            );
            assert_eq!(fit(value, &src, &tables, prelude, node), Ok(*fits));
        }
        let issued =
            ResourceType::registered(&tables, "time_types", "Instant").unwrap();
        let instant = issued.current_type(&tables, None).0.unwrap();
        let resource =
            ResourceDomain::new().issue(&issued, Rc::from(&b"i"[..]));
        for (target, fits) in [(src.clone(), true), (show, false)] {
            let (pack, _) = Packed::pack_current(
                instant.clone(),
                target,
                resource.clone(),
                &tables,
                None,
            );
            let pack = Value::Packed(Rc::new(pack.unwrap()));
            assert_eq!(fit(&pack, &src, &tables, prelude, node), Ok(fits));
        }
        drop(tables);
        let expected = Frozen::capture(&ctx, &src, node).unwrap();
        let tables = ctx.tables();
        for (value, fits) in &cases {
            assert_eq!(expected.fits(value, &tables, node), Ok(*fits));
        }
        *out = Value::Int(1);
        0
    }

    #[test]
    fn an_opaque_type_takes_only_what_its_host_can_build() {
        let host = fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect();
        let (unit, _) = fipe_native_core::codec::Unit::new_checked(
            "use time_effects\ntype K { n: Integer }\n\
             f: (Src * Entry * Maybe<K>) -> Integer = _ => 1\n\
             g: time_types.Instant -> Integer = _ => 1\n\
             s: Show = 1\n\
             1 == 1",
            host,
            vec![],
        )
        .unwrap();
        let bytes = unit.encode();
        assert_eq!(start::test_started(&bytes, opaque_fits), 0);
    }

    #[test]
    fn issued_resources_take_the_vm_resource_arms() {
        let host = fipe_host::sources()
            .iter()
            .map(|(name, text)| (String::from(*name), String::from(*text)))
            .collect();
        let (unit, _) = fipe_native_core::codec::Unit::new_checked(
            "use time_effects\nf: time_types.Instant -> Integer = _ => 1\n\
             1 == 1",
            host,
            vec![],
        )
        .unwrap();
        let bytes = unit.encode();
        assert_eq!(start::test_started(&bytes, resource_arms), 0);
    }
}
