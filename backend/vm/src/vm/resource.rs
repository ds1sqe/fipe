//! Frozen Host admission and charged resource type work.
use crate::value::typework::{
    materialize, materialize_bound, predicate::copy_predicate, Work,
};
use crate::{
    hir::{self, owned::Forest, Predicate, Type},
    value::{current, resource::ResourceType, Reason},
};
use alloc::{rc::Rc, vec, vec::Vec};

#[cfg(test)]
use crate::value::resource::Descriptor;

mod capture;
mod fits;
mod matches;

use capture::Summary;
pub(super) use matches::select;
pub use matches::{concrete, matches};

/// The creator's exact parameter associations, retained without owning predicate trees.
pub type Witnesses = Rc<[(usize, Rc<crate::hir::owned::Meaning>)]>;

pub fn capture_predicate(
    predicate: &hir::Predicate,
    entry: bool,
    hidden: &[usize],
    meanings: &[Type],
    tables: &hir::Tables,
    work: &Work,
) -> Result<Witnesses, Reason> {
    enum Job<'a> {
        Predicate(&'a hir::Predicate, bool),
        Type(&'a Type),
    }
    work.pay(1)?;
    let mut jobs = vec![Job::Predicate(predicate, entry)];
    let mut captured: Vec<(usize, Rc<crate::hir::owned::Meaning>)> = Vec::new();
    while let Some(job) = jobs.pop() {
        work.pay(1)?;
        match job {
            Job::Predicate(predicate, true) => {
                if let Predicate::Function { parameter, result } = predicate {
                    work.pay(2)?;
                    jobs.push(Job::Predicate(result, true));
                    jobs.push(Job::Predicate(
                        parameter,
                        matches!(
                            parameter.as_ref(),
                            hir::Predicate::Function { .. }
                        ),
                    ));
                }
            }
            Job::Predicate(predicate, false) => match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    work.pay(u64::try_from(parts.len()).unwrap_or(u64::MAX))?;
                    jobs.extend(
                        parts
                            .iter()
                            .rev()
                            .map(|part| Job::Predicate(part, false)),
                    );
                }
                hir::Predicate::Not(inner) => {
                    work.pay(1)?;
                    jobs.push(Job::Predicate(inner, false));
                }
                hir::Predicate::Test { meanings, .. } => {
                    work.pay(
                        u64::try_from(meanings.len()).unwrap_or(u64::MAX),
                    )?;
                    jobs.extend(meanings.iter().rev().map(Job::Type));
                }
                hir::Predicate::Function { .. }
                | hir::Predicate::Nonzero { .. } => {}
            },
            Job::Type(ty) => match ty {
                Type::Parameter(parameter) => {
                    capture_parameter(
                        *parameter,
                        hidden,
                        meanings,
                        tables,
                        work,
                        &mut captured,
                    )?;
                }
                Type::Meaning { arguments, .. }
                | Type::Tuple(arguments)
                | Type::Packed(arguments)
                | Type::All(arguments)
                | Type::Sum(arguments) => {
                    work.pay(
                        u64::try_from(arguments.len()).unwrap_or(u64::MAX),
                    )?;
                    jobs.extend(arguments.iter().rev().map(Job::Type));
                }
                Type::Array { element, length } => {
                    work.pay(2)?;
                    jobs.push(Job::Type(length));
                    jobs.push(Job::Type(element));
                }
                Type::Function { parameter, result } => {
                    work.pay(2)?;
                    jobs.push(Job::Type(result));
                    jobs.push(Job::Type(parameter));
                }
                Type::Not(inner) => {
                    work.pay(1)?;
                    jobs.push(Job::Type(inner));
                }
                Type::Unit | Type::Session(_) | Type::Number(_) => {}
            },
        }
    }
    work.pay(
        u64::try_from(captured.len())
            .unwrap_or(u64::MAX)
            .saturating_add(1),
    )?;
    Ok(Rc::from(captured))
}

fn capture_parameter(
    parameter: usize,
    hidden: &[usize],
    meanings: &[Type],
    tables: &hir::Tables,
    work: &Work,
    captured: &mut Vec<(usize, Rc<crate::hir::owned::Meaning>)>,
) -> Result<(), Reason> {
    work.pay(u64::try_from(captured.len()).unwrap_or(u64::MAX))?;
    if captured.iter().any(|(id, _)| *id == parameter) {
        return Ok(());
    }
    work.pay(u64::try_from(hidden.len()).unwrap_or(u64::MAX))?;
    let actual = hidden
        .iter()
        .position(|id| *id == parameter)
        .and_then(|index| meanings.get(index))
        .ok_or_else(|| Reason::Host("missing predicate witness".into()))?;
    work.pay(1)?;
    let mut copied = materialize(actual, &[], &[], tables, work, &mut Ok)?;
    work.pay(1)?;
    let actual = copied.0.pop().expect("one captured witness");
    captured.push((parameter, Rc::new(hir::owned::Meaning::new(actual))));
    Ok(())
}

pub fn predicate_meanings(
    arguments: &[Type],
    witnesses: &Witnesses,
    tables: &hir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    work.pay(u64::try_from(arguments.len()).unwrap_or(u64::MAX))?;
    let mut result = Forest::default();
    let mut bindings = Vec::new();
    for argument in arguments {
        work.pay(u64::try_from(witnesses.len()).unwrap_or(u64::MAX))?;
        if bindings.is_empty() {
            work.edges(witnesses.len())?;
            bindings.extend(
                witnesses
                    .iter()
                    .map(|(id, meaning)| (*id, meaning.as_type())),
            );
        }
        let mut copied = materialize_bound(
            argument, &bindings, tables, work, true, &mut Ok,
        )?;
        result.0.append(&mut copied.0);
    }
    Ok(result)
}

use crate::value::{Prelude, Value};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    string::String,
};

struct Template {
    parameters: Vec<usize>,
    resource: bool,
    constructors: Vec<Vec<Forest>>,
    stamp: Option<Rc<()>>,
    summary: Summary,
}
pub struct Frozen {
    root: Forest,
    templates: BTreeMap<usize, Template>,
    prelude: Rc<Prelude>,
    label: String,
    direct: Option<ResourceType>,
    ordinary: bool,
    exposes_resources: bool,
    association: Vec<(usize, Rc<()>)>,
    issued: crate::hir::resource_cache::Issued,
}
impl core::fmt::Debug for Frozen {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("FrozenExpectation")
    }
}

pub(super) fn materialize_borrowed(
    ty: &Type,
    bindings: &[(usize, &Type)],
    tables: &hir::Tables,
    work: &Work,
) -> Result<Forest, Reason> {
    materialize_bound(ty, bindings, tables, work, true, &mut Ok)
}

pub(super) fn copy_guarded_closure(
    closure: &crate::value::Closure,
    program: &crate::mir::Program,
    tables: &hir::Tables,
    work: &Work,
) -> Result<crate::value::Closure, Reason> {
    copy_closure_mode(closure, program, tables, work, true)
}
fn copy_closure_mode(
    closure: &crate::value::Closure,
    program: &crate::mir::Program,
    tables: &hir::Tables,
    work: &Work,
    guarded: bool,
) -> Result<crate::value::Closure, Reason> {
    let ordinary = work.independent();
    if guarded {
        work.pay(1)?;
        work.pay(u64::try_from(closure.captures.len()).unwrap_or(u64::MAX))?;
        work.pay(u64::try_from(closure.filled.len()).unwrap_or(u64::MAX))?;
    }
    let callable = program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref)
        .and_then(|context| context.protocol_result.as_ref())
        .map(|result| result.meaning);
    let mut meanings = Forest::default();
    for (position, ty) in closure.meanings.iter().enumerate() {
        let charged = position < program.bodies[closure.body].hidden.len()
            && (guarded
                || work.charges_resources(tables)
                || callable == Some(position));
        let mut copied = materialize(
            ty,
            &[],
            &[],
            tables,
            if charged { work } else { &ordinary },
            &mut Ok,
        )?;
        meanings.0.push(copied.0.pop().expect("closure witness"));
    }
    // Keep all type roots guarded until the last fallible guard copy succeeds.
    let guards = copy_guards(&closure.guards, tables, work)?;
    Ok(crate::value::Closure {
        body: closure.body,
        captures: closure.captures.clone(),
        meanings: core::mem::take(&mut meanings.0),
        filled: closure.filled.clone(),
        guards,
    })
}

/// The same type for a second owner. Every type that a copy of a machine
/// does not share is copied here: without recursion, and outside the charge
/// and the limits of a run.
#[must_use]
pub fn copy_type(ty: &Type) -> Type {
    let tables = hir::Tables::default();
    materialize(ty, &[], &[], &tables, &Work::new(None), &mut Ok)
        .ok()
        .and_then(|mut copied| copied.0.pop())
        .expect("a copy without a limit")
}
/// The same predicates for a second owner, copied without recursion.
pub(super) fn copy_predicates(predicates: &[Predicate]) -> Vec<Predicate> {
    let tables = hir::Tables::default();
    let work = Work::new(None);
    let mut copied = hir::owned::Predicates::default();
    for predicate in predicates {
        copied.0.append(
            &mut copy_predicate(predicate, &tables, &work)
                .expect("a copy without a limit")
                .0,
        );
    }
    core::mem::take(&mut copied.0)
}
/// A second closure with the parts of `closure`, copied without recursion.
pub(super) fn copy_closure(
    closure: &crate::value::Closure,
) -> crate::value::Closure {
    crate::value::Closure {
        body: closure.body,
        captures: closure.captures.clone(),
        meanings: closure.meanings.iter().map(copy_type).collect(),
        filled: closure.filled.clone(),
        guards: copy_guards(
            &closure.guards,
            &hir::Tables::default(),
            &Work::new(None),
        )
        .expect("a copy without a limit"),
    }
}

impl Frozen {
    fn issued_stamp(
        &self,
        stamp: &Rc<()>,
        work: &Work,
    ) -> Result<bool, Reason> {
        work.pay(1)?;
        Ok(self.issued.contains(stamp))
    }
    fn associated(
        &self,
        expected: &Type,
        packed: &crate::value::Packed,
        work: &Work,
    ) -> Result<bool, Reason> {
        let Some(proof) = packed.association() else {
            return Ok(false);
        };
        if !current::equal_bindings(
            expected,
            &self.association,
            packed.target_type(),
            &proof.bindings,
            work,
        )? {
            return Ok(false);
        }
        if let Value::Packed(inner) = packed.value() {
            if !current::packed_link(packed, inner, work)? {
                return Ok(false);
            }
        }
        self.issued_value(packed.value(), work).and_then(|valid| {
            if !valid {
                return Ok(false);
            }
            for (_, stamp) in &proof.bindings {
                if !self.issued_stamp(stamp, work)? {
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }
    fn issued_value(&self, value: &Value, work: &Work) -> Result<bool, Reason> {
        let mut pending = vec![value];
        let mut seen = BTreeSet::new();
        while let Some(value) = pending.pop() {
            work.pay(1)?;
            if current::allocation(value).is_some_and(|key| !seen.insert(key)) {
                continue;
            }
            match value {
                Value::Resource(reference) => {
                    for stamp in &reference.resource_type().0.stamps {
                        if !self.issued_stamp(stamp, work)? {
                            return Ok(false);
                        }
                    }
                }
                Value::Packed(packed) => {
                    let Some(proof) = packed.association() else {
                        if !current::data_only(value, work)? {
                            return Ok(false);
                        }
                        continue;
                    };
                    for (_, stamp) in &proof.bindings {
                        if !self.issued_stamp(stamp, work)? {
                            return Ok(false);
                        }
                    }
                    if let Value::Packed(inner) = packed.value() {
                        if !current::packed_link(packed, inner, work)? {
                            return Ok(false);
                        }
                    }
                    pending.push(packed.value());
                }
                Value::Seq(x) | Value::Tuple(x) => {
                    work.pay(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                    pending.extend(x.iter());
                }
                Value::Record(x) => {
                    work.pay(
                        u64::try_from(x.fields.len()).unwrap_or(u64::MAX),
                    )?;
                    pending.extend(&x.fields);
                }
                Value::Function(x) => {
                    work.pay(
                        u64::try_from(x.captures.len() + x.filled.len())
                            .unwrap_or(u64::MAX),
                    )?;
                    pending.extend(&x.captures);
                    pending.extend(&x.filled);
                }
                _ => {}
            }
        }
        Ok(true)
    }
}

#[cfg(test)]
pub mod tests;

pub(super) fn copy_guard(
    guard: &crate::value::Guard,
    tables: &hir::Tables,
    work: &Work,
) -> Result<crate::value::Guard, Reason> {
    work.pay(2)?; // guard record and its shared witness association
    let mut predicate = copy_predicate(&guard.predicate, tables, work)?;
    Ok(crate::value::Guard {
        spot: guard.spot,
        entry: guard.entry,
        predicate: predicate.0.pop().expect("guard predicate"),
        witnesses: guard.witnesses.clone(),
    })
}

pub(super) fn copy_guards(
    guards: &[crate::value::Guard],
    tables: &hir::Tables,
    work: &Work,
) -> Result<Vec<crate::value::Guard>, Reason> {
    work.pay(u64::try_from(guards.len()).unwrap_or(u64::MAX))?;
    let mut copied = Vec::with_capacity(guards.len());
    for guard in guards {
        copied.push(copy_guard(guard, tables, work)?);
    }
    Ok(copied)
}
