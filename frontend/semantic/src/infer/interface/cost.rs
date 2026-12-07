//! The interface meter's prices: what a type, origin, identity, literal, atom
//! or obligation counts for, and the charges for arenas and metadata.
use super::{
    invalid,
    projection::{Atom, Identity},
};
use crate::{
    ast::{self, Entry, ExprKind, ItemKind, Name, PatternKind, TypeKind},
    decl::Kind,
    meter::interface::{Bound, Error, InterfaceMeter},
    resolve::Origin,
    types::{Obligation, Type},
};
use alloc::{string::String, vec::Vec};

pub(super) fn type_cost(ty: &Type) -> u64 {
    1 + match ty {
        Type::Named { name, arguments } => {
            name.name.len() as u64
                + arguments.iter().map(type_cost).sum::<u64>()
        }
        Type::Rigid(name) => name.len() as u64,
        Type::Number(number) => number.bit_length() as u64,
        Type::Sum(parts)
        | Type::Tuple(parts)
        | Type::Either(parts)
        | Type::Both(parts) => parts.iter().map(type_cost).sum(),
        Type::Not(inner) => type_cost(inner),
        Type::Limited { name, meaning } => type_cost(name) + type_cost(meaning),
        Type::Array { element, length }
        | Type::Function {
            parameter: element,
            result: length,
        } => type_cost(element) + type_cost(length),
        _ => 0,
    }
}
pub(super) const fn origin_cost(origin: &Origin) -> u64 {
    1 + match origin {
        Origin::Host(name) | Origin::File(name) => name.len() as u64,
        _ => 0,
    }
}
pub(super) fn identity_cost(identity: &Identity) -> u64 {
    origin_cost(&identity.origin)
        + identity.name.len() as u64
        + identity.owner.as_ref().map_or(0, |name| {
            origin_cost(&name.origin) + name.name.len() as u64
        })
        + identity.claim.as_ref().map_or(0, type_cost)
        + type_cost(&identity.shape)
        + identity.owner_shape.as_ref().map_or(0, type_cost)
}
fn literal_cost(literal: &ast::Literal) -> u64 {
    1 + match literal {
        ast::Literal::Int { magnitude, .. } => magnitude.bit_length() as u64,
        ast::Literal::Float(text) | ast::Literal::Str { value: text, .. } => {
            text.len() as u64
        }
        ast::Literal::Affixed(a) => {
            a.prefix.len() as u64
                + a.suffix.len() as u64
                + match &a.form {
                    crate::token::Written::Float(text)
                    | crate::token::Written::Digits { digits: text, .. } => {
                        text.len() as u64
                    }
                    crate::token::Written::Text { value, .. } => {
                        value.len() as u64
                    }
                    crate::token::Written::Int { .. } => 1,
                }
        }
        ast::Literal::Unit => 1,
    }
}
pub(super) fn atom_cost(atom: &Atom) -> u64 {
    1 + match atom {
        Atom::Text(text) => text.len() as u64,
        Atom::Literal(literal) => literal_cost(literal),
        Atom::Type(ty) => type_cost(ty),
        Atom::Global(identity) => identity_cost(identity),
        Atom::Origin(origin) => origin_cost(origin),
        Atom::Bounds(bounds) => bounds.iter().map(type_cost).sum(),
        Atom::Obligations(obligations) => {
            obligations.iter().map(obligation_cost).sum()
        }
        _ => 0,
    }
}

pub(super) fn obligation_cost(obligation: &Obligation) -> u64 {
    match obligation {
        Obligation::Claim { head, class, .. } => {
            1 + type_cost(head) + type_cost(class)
        }
        Obligation::Member { head, name, ty, .. } => {
            1 + type_cost(head) + name.len() as u64 + type_cost(ty)
        }
    }
}

pub(super) fn charge_metadata(
    namespace: &crate::decl::Namespace,
    meter: &mut InterfaceMeter,
) -> Result<(), Error> {
    meter.work(namespace.name.len() as u64)?;
    // Collection checks duplicate names quadratically; precharge before rebuilding.
    let entries = namespace.module.entries.len() as u64;
    let width = entries
        .checked_add(namespace.module.types.len() as u64)
        .and_then(|n| n.checked_add(namespace.module.patterns.len() as u64))
        .and_then(|n| n.checked_add(1));
    let cost = width
        .and_then(|n| entries.checked_mul(n))
        .ok_or(Error::LimitExceeded { bound: Bound::Work })?;
    meter.work(cost)?;
    for table in [&namespace.types, &namespace.values] {
        let count = table.len() as u64;
        meter.work(
            count
                .checked_mul(count)
                .ok_or(Error::LimitExceeded { bound: Bound::Work })?,
        )?;
        for declaration in table {
            meter.work(declaration.name.len() as u64)?;
            match &declaration.kind {
                Kind::Type { constructors, .. } => {
                    meter.work(constructors.len() as u64)?;
                    for name in constructors {
                        meter.work(name.len() as u64)?;
                    }
                }
                Kind::Function { spots, .. } => {
                    meter.work(spots.len() as u64)?;
                    for spot in spots {
                        meter
                            .work(spot.name.as_ref().map_or(0, String::len)
                                as u64)?;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn charge_name(name: &Name, meter: &mut InterfaceMeter) -> Result<(), Error> {
    meter.work(1)?;
    if name.segments.is_empty() {
        return Err(invalid(0, name.span));
    }
    meter.work(name.segments.len() as u64)?;
    for part in &name.segments {
        meter.work(part.len() as u64 + 1)?;
        if part.is_empty() {
            return Err(invalid(0, name.span));
        }
    }
    Ok(())
}
fn charge_doc(
    doc: Option<&crate::documentation::Text>,
    meter: &mut InterfaceMeter,
) -> Result<(), Error> {
    if let Some(doc) = doc {
        meter.nodes(doc.lines.len())?;
        meter.work(doc.text.len() as u64)?;
    }
    Ok(())
}
fn charge_field(
    field: &ast::Field,
    meter: &mut InterfaceMeter,
) -> Result<(), Error> {
    charge_name(&field.name, meter)?;
    charge_doc(field.doc.as_ref(), meter)
}
fn charge_arm(arm: &ast::Arm, meter: &mut InterfaceMeter) -> Result<(), Error> {
    meter.work(arm.patterns.len() as u64)?;
    meter.work(arm.documentation.len() as u64)?;
    for doc in &arm.documentation {
        charge_doc(Some(&doc.text), meter)?;
        if let crate::documentation::ParameterTarget::Named(name) = &doc.target
        {
            meter.work(name.len() as u64)?;
        }
    }
    Ok(())
}
// Charge each arena/list slot before visiting it, plus copied bytes; duplicates count.
#[expect(
    clippy::too_many_lines,
    reason = "one charge per arena slot, in a fixed order"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
pub(super) fn charge_module(
    module: &ast::Module,
    meter: &mut InterfaceMeter,
) -> Result<(), Error> {
    meter.nodes(module.comments.len())?;
    charge_doc(module.doc.as_ref(), meter)?;
    meter.work(module.expressions.len() as u64)?;
    for expr in &module.expressions {
        match &expr.kind {
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids) => {
                meter.work(ids.len() as u64)?;
            }
            ExprKind::Instance { name, arguments } => {
                meter.work(arguments.len() as u64)?;
                charge_name(name, meter)?;
            }
            ExprKind::Literal(literal) => meter.work(literal_cost(literal))?,
            ExprKind::Name(name)
            | ExprKind::Selector(name)
            | ExprKind::With { key: name, .. } => charge_name(name, meter)?,
            ExprKind::Record { name, fields } => {
                charge_name(name, meter)?;
                meter.work(fields.len() as u64)?;
                for field in fields {
                    charge_name(&field.name, meter)?;
                }
            }
            ExprKind::Field { field, .. } => charge_name(field, meter)?,
            ExprKind::Word(text) | ExprKind::Path(text) => {
                meter.work(text.len() as u64)?;
            }
            ExprKind::Call { arguments, .. } => {
                meter.work(arguments.len() as u64)?;
                for arg in arguments {
                    if let ast::ArgumentKind::Flag { name, .. } = &arg.kind {
                        meter.work(name.len() as u64)?;
                    }
                }
            }
            ExprKind::Bind { doc, .. } => charge_doc(doc.as_ref(), meter)?,
            ExprKind::Arms(arms) => {
                meter.work(arms.len() as u64)?;
                for arm in arms {
                    charge_arm(arm, meter)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.patterns.len() as u64)?;
    for pattern in &module.patterns {
        match &pattern.kind {
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                meter.work(ids.len() as u64)?;
            }
            PatternKind::Name(name)
            | PatternKind::Constructor { name, .. }
            | PatternKind::Default { name, .. } => charge_name(name, meter)?,
            PatternKind::Literal(literal) => {
                meter.work(literal_cost(literal))?;
            }
            PatternKind::Record { name, fields, .. } => {
                charge_name(name, meter)?;
                meter.work(fields.len() as u64)?;
                for field in fields {
                    charge_name(&field.name, meter)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.types.len() as u64)?;
    for ty in &module.types {
        match &ty.kind {
            TypeKind::Sum(ids)
            | TypeKind::Tuple(ids)
            | TypeKind::Both(ids)
            | TypeKind::Either(ids) => {
                meter.work(ids.len() as u64)?;
            }
            TypeKind::Named { name, arguments } => {
                meter.work(arguments.len() as u64)?;
                charge_name(name, meter)?;
            }
            TypeKind::Labeled { name, .. } => charge_name(name, meter)?,
            TypeKind::Number(number) => {
                meter.work(number.bit_length() as u64)?;
            }
            TypeKind::Qualified { constraints, .. } => {
                meter.work(constraints.len() as u64)?;
                for constraint in constraints {
                    match &constraint.kind {
                        ast::ConstraintKind::Named { variable, .. } => {
                            charge_name(variable, meter)?;
                        }
                        ast::ConstraintKind::Member { member, .. } => {
                            charge_name(member, meter)?;
                        }
                    }
                }
            }
            _ => {}
        }
    }
    meter.work(module.entries.len() as u64)?;
    for entry in &module.entries {
        if let Entry::Item(item) = entry {
            charge_doc(item.doc.as_ref(), meter)?;
            match &item.kind {
                ItemKind::Use { names } => {
                    meter.work(names.len() as u64)?;
                    for name in names {
                        meter.work(name.parts.len() as u64)?;
                        meter.work(name.segments.len() as u64)?;
                        for part in &name.segments {
                            meter.work(part.len() as u64)?;
                        }
                        if let Some(alias) = &name.alias {
                            charge_name(alias, meter)?;
                        }
                    }
                }
                ItemKind::Declare { name, .. } => charge_name(name, meter)?,
                ItemKind::Type {
                    name,
                    parameters,
                    members,
                    limits,
                    ..
                } => {
                    charge_name(name, meter)?;
                    meter.work(parameters.len() as u64)?;
                    for p in parameters {
                        charge_name(&p.name, meter)?;
                    }
                    meter.work(members.as_ref().map_or(0, Vec::len) as u64)?;
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                charge_field(field, meter)?;
                            }
                            ast::Member::Constructor {
                                name,
                                fields,
                                doc,
                                ..
                            } => {
                                charge_name(name, meter)?;
                                charge_doc(doc.as_ref(), meter)?;
                                meter.work(fields.len() as u64)?;
                                for field in fields {
                                    charge_field(field, meter)?;
                                }
                            }
                        }
                    }
                    meter.work(limits.len() as u64)?;
                    for limit in limits {
                        if let ast::Limit::Member { name, .. } = limit {
                            charge_name(name, meter)?;
                        }
                    }
                }
                ItemKind::Impl { members, .. } => {
                    meter.work(members.len() as u64)?;
                    for member in members {
                        match member {
                            ast::ImplMember::Named { name, doc, .. } => {
                                charge_name(name, meter)?;
                                charge_doc(doc.as_ref(), meter)?;
                            }
                            ast::ImplMember::Constructor { arm, doc } => {
                                charge_arm(arm, meter)?;
                                charge_doc(doc.as_ref(), meter)?;
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
