//! The full Carried resource price, copied from
//! `program/value/src/value/typework.rs` (type copies),
//! `backend/vm/src/vm/resource.rs` (selection and frozen expectations),
//! `program/value/src/value/current.rs` (packed metadata),
//! `backend/vm/src/vm/fits.rs` (receiver fitting) and
//! `backend/vm/src/vm/dispatch.rs` (charged selection and unpacking).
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
use fipe_base::token;
use fipe_hir::hir::{self, Type};
use fipe_value::value::{self, Packed, Prelude, Reason, Value};
use std::collections::{BTreeMap, BTreeSet};

mod capture;
mod fits;
mod matches;

use capture::Summary;
pub(super) use matches::select_for;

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
    reference: &value::resource::ResourceRef,
    tables: &hir::Tables,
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
    (row, bindings): (&hir::DispatchRow, &[(usize, Type)]),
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
    tables: &hir::Tables,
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
    tables: &hir::Tables,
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

fn limbs(a: &token::Magnitude, b: &token::Magnitude) -> u64 {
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
    tables: &hir::Tables,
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

/// Both metadata roots of each layer, before any priority return.
fn preflight(
    value: &Value,
    tables: &hir::Tables,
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
    tables: &hir::Tables,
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
    tables: &hir::Tables,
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
fn fit(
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

/// `fits::Fit::opaque` of a source or retained receiver: Host-built data, or
/// a checked pack whose target is the opaque type itself, validated.
fn opaque(
    value: &Value,
    ty: &Type,
    tables: &hir::Tables,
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
    (row, bindings): (&hir::DispatchRow, &[(usize, Type)]),
    (eq, cmp): (bool, bool),
    (tables, prelude): (&hir::Tables, &Prelude),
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
    let field = matches!(row.target, hir::Implementation::Field(_));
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
    tables: &hir::Tables,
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
    (tables, prelude): (&hir::Tables, &Prelude),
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
    tables: &hir::Tables,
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

#[cfg(test)]
#[path = "priced_tests.rs"]
mod tests;
