//! Comparing projections: one equivalent target member per required one; a
//! builtin type projecting as the canonical one.
use super::{
    cost::{atom_cost, identity_cost, obligation_cost, origin_cost, type_cost},
    invalid,
    probe::Probes,
    projection::{Atom, Projection},
    projector::Projector,
};
use crate::{
    decl::Declarations,
    infer::catalog::CheckedDeclarations,
    meter::declarations::{DeclarationMeter, Error, Limits},
    resolve::{sources::SourceContext, Origin},
    token::Span,
    types::Type,
};
use alloc::{collections::BTreeSet, rc::Rc, vec, vec::Vec};

pub fn compatible(
    target: &CheckedDeclarations,
    required: &CheckedDeclarations,
    selected: &[usize],
    limits: Limits,
) -> Result<(), Error> {
    let mut meter = DeclarationMeter::new(limits);
    let mut modules = BTreeSet::new();
    for &index in selected {
        meter.work(1)?;
        let required = required
            .projections
            .get(index)
            .ok_or(Error::InvalidMember { required: index })?;
        meter.members(required.members)?;
        for origin in &required.modules {
            meter.work(origin_cost(origin))?;
            if modules.insert(origin) {
                meter.modules(1)?;
            }
        }
        matching_projection(target, required, index, &mut meter)?;
    }
    Ok(())
}
fn matching_projection(
    target: &CheckedDeclarations,
    required: &Projection,
    index: usize,
    meter: &mut DeclarationMeter,
) -> Result<usize, Error> {
    let mut matched = None;
    let mut ambiguous = false;
    let mut has_identity = false;
    for (candidate_index, candidate) in target.projections.iter().enumerate() {
        meter.work(
            identity_cost(&candidate.identity)
                + identity_cost(&required.identity),
        )?;
        if candidate.identity.origin != required.identity.origin
            || candidate.identity.owner != required.identity.owner
            || candidate.identity.name != required.identity.name
            || candidate.identity.claim != required.identity.claim
        {
            continue;
        }
        has_identity = true;
        if required.available && !candidate.available {
            continue;
        }
        if equivalent(candidate.atoms.get(), required.atoms.get(), meter)? {
            ambiguous |= matched.replace(candidate_index).is_some();
        }
    }
    if matched.is_none() || ambiguous {
        return Err(if has_identity {
            Error::IncompatibleDeclaration { required: index }
        } else {
            Error::MissingMember { required: index }
        });
    }
    Ok(matched.expect("exactly one source correspondence"))
}

/// Resolve the actual target selector with the same complete source comparison.
pub fn corresponding(
    target: &CheckedDeclarations,
    required: &CheckedDeclarations,
    index: usize,
    limits: Limits,
    run: Rc<crate::meter::RunMeter>,
) -> Result<usize, Error> {
    let mut meter = DeclarationMeter::with_run(limits, run);
    meter.work(1)?;
    let required = required
        .projections
        .get(index)
        .ok_or(Error::InvalidMember { required: index })?;
    meter.members(required.members)?;
    for origin in &required.modules {
        meter.work(origin_cost(origin))?;
        meter.modules(1)?;
    }
    matching_projection(target, required, index, &mut meter)
}

fn project_builtin_type(
    declarations: &Declarations,
    context: SourceContext<'_>,
    checked_declarations: &CheckedDeclarations,
    label: &str,
    meter: &mut DeclarationMeter,
) -> Result<Vec<Atom>, Error> {
    meter.work(checked_declarations.checked.len() as u64)?;
    let mut probes = Probes::default();
    let mut projector = Projector::new(
        declarations,
        context,
        &checked_declarations.members,
        &checked_declarations.checked,
        meter,
        &mut probes,
    );
    projector.code_types(
        &Type::named(Origin::Prelude, label, Vec::new()),
        &Origin::Prelude,
    )?;
    projector.drain()?;
    Ok(projector.atoms)
}

pub fn compatible_builtin_type(
    declarations: &Declarations,
    context: SourceContext<'_>,
    required: &CheckedDeclarations,
    canonical_declarations: &Declarations,
    canonical: &CheckedDeclarations,
    label: &str,
    meter: &mut DeclarationMeter,
) -> Result<(), Error> {
    meter.members(1)?;
    let original =
        project_builtin_type(declarations, context, required, label, meter)?;
    let builtin = project_builtin_type(
        canonical_declarations,
        SourceContext::raw(&[]),
        canonical,
        label,
        meter,
    )?;
    if equivalent(&builtin, &original, meter)? {
        Ok(())
    } else {
        Err(invalid(0, Span::default()))
    }
}

fn equivalent(
    a: &[Atom],
    b: &[Atom],
    meter: &mut DeclarationMeter,
) -> Result<bool, Error> {
    meter.nodes(a.len().max(b.len()))?;
    if a.len() != b.len() {
        return Ok(false);
    }
    for (a, b) in a.iter().zip(b) {
        meter.work(atom_cost(a) + atom_cost(b))?;
        match (a, b) {
            (Atom::Bounds(a), Atom::Bounds(b)) => {
                if !same_elements(a, b, type_cost, meter)? {
                    return Ok(false);
                }
            }
            (Atom::Obligations(a), Atom::Obligations(b)) => {
                if !same_elements(a, b, obligation_cost, meter)? {
                    return Ok(false);
                }
            }
            _ if a != b => return Ok(false),
            _ => {}
        }
    }
    Ok(true)
}

/// Whether `b` holds the elements of `a` in any order, each matched once.
/// Each comparison is charged `cost(x) + cost(y)` before it is made.
fn same_elements<T: PartialEq>(
    a: &[T],
    b: &[T],
    cost: fn(&T) -> u64,
    meter: &mut DeclarationMeter,
) -> Result<bool, Error> {
    if a.len() != b.len() {
        return Ok(false);
    }
    let mut used = vec![false; b.len()];
    for x in a {
        let mut found = None;
        for (i, y) in b.iter().enumerate() {
            meter.work(cost(x) + cost(y))?;
            if !used[i] && x == y {
                found = Some(i);
                break;
            }
        }
        let Some(i) = found else { return Ok(false) };
        used[i] = true;
    }
    Ok(true)
}
