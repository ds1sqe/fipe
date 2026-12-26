//! The full Carried resource price: the price switches `selected` and
//! `unpacked`, and copies from `program/value/src/value/current.rs`
//! (packed metadata, current type, pack validation),
//! `program/value/src/value/resource.rs` (the data-only scan),
//! `backend/vm/src/vm.rs` (`left`), `backend/vm/src/vm/assign.rs`
//! (`field`) and `backend/vm/src/vm/resource.rs` (the frozen
//! expectation and its templates). The children hold the rest:
//! `typework` the type copies, `matches` charged selection, `capture`
//! and `fits` the frozen expectation's capture and fitting, `receiver`
//! receiver fitting and `unpacking` operand preflight, charged
//! unpacking and comparison operands.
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
    dispatch::{self, Selected, Types},
    fail, pay, Ctx, Faulted,
};
use crate::start;
use fipe_hir::hir::{self, Type};
use fipe_value::value::{
    self, resource::finite, Packed, Prelude, Reason, Value,
};
use std::collections::{BTreeMap, BTreeSet};

mod capture;
mod fits;
mod matches;
mod receiver;
mod typework;
mod unpacking;

use capture::Summary;
pub(super) use matches::select_for;
use receiver::fit;
pub(super) use typework::{bound, copied, copy, substitute};
use typework::{equal, equal_current, limbs};
pub(super) use unpacking::resource_pair;
use unpacking::unpack;

fn units(count: usize) -> u64 {
    u64::try_from(count).unwrap_or(u64::MAX)
}

fn defect(node: usize, message: &str) -> Faulted {
    fail(node, Reason::Defect(message.into()))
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
                return Err(defect(node, "invalid packed type"));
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
/// allocation once; false at a resource. A pack with no association was
/// made from data only and is not opened, as in the VM.
fn data_only(value: &Value, node: usize) -> Result<bool, Faulted> {
    scan_data(value, node, false)
}

/// `finite_data_only`: `data_only`, also false at a NaN or an infinity.
fn finite_data_only(value: &Value, node: usize) -> Result<bool, Faulted> {
    scan_data(value, node, true)
}

fn scan_data(
    value: &Value,
    node: usize,
    finite_only: bool,
) -> Result<bool, Faulted> {
    let mut pending = vec![value];
    let mut seen = BTreeSet::new();
    while let Some(value) = pending.pop() {
        pay(1, node)?;
        if allocation(value).is_some_and(|key| !seen.insert(key)) {
            continue;
        }
        match value {
            Value::Resource(_) => return Ok(false),
            _ if finite_only && !finite(value) => return Ok(false),
            Value::Seq(x) | Value::Tuple(x) => {
                pay(units(x.len()), node)?;
                pending.extend(x.iter());
            }
            Value::Record(x) => {
                pay(units(x.fields.len()), node)?;
                pending.extend(&x.fields);
            }
            Value::Packed(x) if x.association().is_some() => {
                pending.push(x.value());
            }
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
                        return Err(defect(node, "packed layers do not agree"));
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
        Err(defect(node, "packed source has no valid receiver"))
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
