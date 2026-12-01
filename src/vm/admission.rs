//! Pure bounded access to the existing VM type operations.
use crate::{
    admission::producer::Space,
    admission::{RunBound, RunMeter},
    ir::{self, Type},
    value::resource::Forest,
};
use alloc::rc::Rc;

/// The original domain matcher transfers owned, projected expectations. This
/// collects evidence only: the caller must discard it if any later part fails.
pub fn visit_typed<'a>(
    value: &'a crate::value::Value,
    ty: &Type,
    tables: &ir::Tables,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    visit: impl FnMut(&'a crate::value::Value, Forest) -> Result<(), RunBound>,
) -> Result<bool, crate::admission::RunError> {
    inspect_typed(value, ty, tables, prelude, meter, visit, |_, _, _| Ok(None))
        .map(|(valid, _)| valid)
}

pub fn inspect_typed<'a>(
    value: &'a crate::value::Value,
    ty: &Type,
    tables: &ir::Tables,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(&'a crate::value::Value, Forest) -> Result<(), RunBound>,
    mut packed: impl FnMut(
        &'a crate::value::Value,
        &[Type],
        &crate::value::Packed,
    ) -> Result<
        Option<(Forest, bool)>,
        crate::admission::RunError,
    >,
) -> Result<(bool, bool), crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut failure = None;
    let result = super::fits::inspect(
        value,
        ty,
        tables,
        prelude,
        &work,
        |value, ty| {
            visit(value, ty).map_err(|bound| {
                meter.refuse(bound);
                crate::value::Reason::Budget
            })
        },
        |value, parts, source| match packed(value, parts, source) {
            Ok(Some((source, defer))) => {
                Ok(Some(super::fits::PackedExpectation { source, defer }))
            }
            Ok(None) => Ok(None),
            Err(error) => {
                failure = Some(error);
                Err(crate::value::Reason::Budget)
            }
        },
    );
    if let Some(error) = failure {
        return Err(error);
    }
    result.map_err(|_| {
        meter.exhausted().map_or_else(
            || crate::admission::RunError::InvalidInputReference {
                at: crate::admission::Locator::default(),
            },
            crate::admission::RunError::from,
        )
    })
}

pub fn visit_values<'a>(
    value: &'a crate::value::Value,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        &'a crate::value::Value,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    if meter.is_transfer() {
        return visit_transfer_values(value, meter, visit);
    }
    let work = super::resource::Work::bounded(Rc::clone(meter));
    crate::value::resource::bounded_values(
        value,
        &mut |kind, amount| {
            super::resource::data_charge(kind, amount, &work).map_err(|_| {
                crate::admission::RunError::from(
                    meter
                        .exhausted()
                        .unwrap_or_else(|| meter.refuse(RunBound::Work)),
                )
            })
        },
        &mut visit,
    )
}

/// Transfer uses address indexes; ordinary visits keep their original charges.
fn visit_transfer_values<'a>(
    value: &'a crate::value::Value,
    meter: &RunMeter,
    mut visit: impl FnMut(
        &'a crate::value::Value,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    use crate::value::Value;
    let mut pending = alloc::vec::Vec::new();
    let mut seen = alloc::collections::BTreeSet::new();
    meter.transfer_grow(&mut pending, 1)?;
    pending.push(value);
    while let Some(value) = pending.pop() {
        meter.transfer_charge(crate::admission::Charges {
            nodes: 1,
            work: 1,
            ..crate::admission::Charges::default()
        })?;
        if let Some(identity) = super::resource::allocation(value) {
            meter.transfer_identity_work(seen.len())?;
            if seen.contains(&identity) {
                continue;
            }
            meter.transfer_identity_work(seen.len())?;
            meter.transfer_allocation::<((u8, usize), (), usize, usize)>(16)?;
            seen.insert(identity);
        }
        visit(value)?;
        let mut append =
            |values: &'a [Value]| -> Result<(), crate::admission::RunError> {
                meter.transfer_charge(crate::admission::Charges {
                    edges: values.len(),
                    work: u64::try_from(values.len()).unwrap_or(u64::MAX),
                    ..crate::admission::Charges::default()
                })?;
                meter.transfer_grow(&mut pending, values.len())?;
                pending.extend(values);
                Ok(())
            };
        match value {
            Value::Seq(values) | Value::Tuple(values) => append(values)?,
            Value::Record(record) => append(&record.fields)?,
            Value::Function(function) => {
                append(&function.captures)?;
                append(&function.filled)?;
            }
            Value::Packed(packed) => {
                meter.transfer_charge(crate::admission::Charges {
                    edges: 1,
                    work: 1,
                    ..crate::admission::Charges::default()
                })?;
                meter.transfer_grow(&mut pending, 1)?;
                pending.push(packed.value());
            }
            Value::Unit
            | Value::Int(_)
            | Value::Big(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Text(_)
            | Value::Meaning(_)
            | Value::Resource(_) => (),
        }
    }
    Ok(())
}

fn type_references(
    root: &Type,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    type_references_using(root, tables, tables, work, &mut |_, _, _| Ok(()))
}
fn type_references_using(
    root: &Type,
    tables: &ir::Tables,
    resolved: &ir::Tables,
    work: &super::resource::Work,
    check: &mut impl FnMut(
        crate::admission::producer::Space,
        usize,
        bool,
    ) -> Result<(), crate::value::Reason>,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    let invalid = || Reason::Host("invalid value type reference".into());
    work.edges(1)?;
    let mut pending = alloc::vec![(root, false)];
    let mut sessions = alloc::vec::Vec::new();
    while let Some((ty, current)) = pending.pop() {
        work.nodes(1)?;
        work.proof(1)?;
        let context = if current { resolved } else { tables };
        match ty {
            Type::Meaning { index, arguments } => {
                check(
                    crate::admission::producer::Space::Meaning,
                    *index,
                    current,
                )?;
                let meaning =
                    context.meanings.get(*index).ok_or_else(invalid)?;
                if arguments.len() != meaning.parameters.len()
                    || meaning.parameter_kinds.len() != meaning.parameters.len()
                {
                    return Err(invalid());
                }
            }
            Type::Session(index) => {
                check(
                    crate::admission::producer::Space::Session,
                    *index,
                    current,
                )?;
                let fixed = resolved
                    .session_meanings
                    .get(*index)
                    .ok_or_else(invalid)?;
                work.proof(
                    u64::try_from(sessions.len())
                        .map_err(|_| work.overflow())?,
                )?;
                if !sessions.contains(index) {
                    work.edges(1)?;
                    sessions.push(*index);
                    if let Some(fixed) = fixed {
                        work.edges(1)?;
                        pending.push((fixed, true));
                    }
                }
            }
            _ => (),
        }
        super::resource::children_with(ty, &mut pending, work, |ty| {
            (ty, current)
        })?;
    }
    Ok(())
}

/// Open retained prototypes do not supply an actual universal instantiation.
pub fn concrete_type(
    root: &Type,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        work.edges(1)?;
        let mut pending = alloc::vec![root];
        while let Some(ty) = pending.pop() {
            work.nodes(1)?;
            work.proof(1)?;
            if matches!(ty, Type::Parameter(_) | Type::Session(_)) {
                return Ok(false);
            }
            super::resource::children(ty, &mut pending, &work)?;
        }
        Ok::<_, crate::value::Reason>(true)
    })();
    result.map_err(|_| {
        meter
            .exhausted()
            .unwrap_or_else(|| meter.refuse(RunBound::Work))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TestReach {
    References,
    Value,
}

fn predicate_references(
    predicate: &ir::Predicate,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    visit_predicate_tests(predicate, tables, work, &mut |_, _, _| Ok(()))
}

fn visit_predicate_tests(
    predicate: &ir::Predicate,
    tables: &ir::Tables,
    work: &super::resource::Work,
    visit: &mut impl FnMut(usize, &[Type], bool) -> Result<(), crate::value::Reason>,
) -> Result<(), crate::value::Reason> {
    visit_predicate_tests_using(
        predicate,
        tables,
        tables,
        work,
        visit,
        &mut |_, _, _| Ok(()),
    )
}
fn visit_predicate_tests_using(
    predicate: &ir::Predicate,
    tables: &ir::Tables,
    resolved: &ir::Tables,
    work: &super::resource::Work,
    visit: &mut impl FnMut(usize, &[Type], bool) -> Result<(), crate::value::Reason>,
    check: &mut impl FnMut(
        crate::admission::producer::Space,
        usize,
        bool,
    ) -> Result<(), crate::value::Reason>,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    work.edges(1)?;
    let mut pending = alloc::vec![(predicate, true)];
    while let Some((predicate, direct)) = pending.pop() {
        work.nodes(1)?;
        work.proof(1)?;
        match predicate {
            ir::Predicate::All(parts) | ir::Predicate::Any(parts) => {
                work.edges(parts.len())?;
                work.proof(
                    u64::try_from(parts.len()).map_err(|_| work.overflow())?,
                )?;
                pending
                    .extend(parts.iter().map(|predicate| (predicate, direct)));
            }
            ir::Predicate::Function { parameter, result } => {
                work.edges(2)?;
                work.proof(2)?;
                pending.push((parameter, false));
                pending.push((result, false));
            }
            ir::Predicate::Not(inner) => {
                work.edges(1)?;
                pending.push((inner, direct));
            }
            ir::Predicate::Test { index, meanings } => {
                check(crate::admission::producer::Space::Test, *index, false)?;
                let test = tables
                    .tests
                    .get(*index)
                    .ok_or_else(|| Reason::Host("invalid guard test".into()))?;
                if test.parameters.len() != meanings.len() {
                    return Err(Reason::Host("invalid guard witnesses".into()));
                }
                for ty in meanings {
                    type_references_using(ty, tables, resolved, work, check)?;
                }
                visit(*index, meanings, direct)?;
            }
            ir::Predicate::Nonzero { .. } => (),
        }
    }
    Ok(())
}

/// Retain the original test-code contexts of a captured guard. This is source
/// reach, not certification of the guard's entry/spot/witness authority.
pub fn guard_test_contexts(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    guard: &crate::value::Guard,
    reach: TestReach,
    meter: &Rc<RunMeter>,
    visit: impl FnMut(usize, Forest, bool) -> Result<(), RunBound>,
) -> Result<(), crate::admission::RunError> {
    test_contexts(
        program,
        shapes,
        (guard.entry, &guard.predicate, &guard.witnesses),
        reach,
        meter,
        visit,
    )
}

pub fn test_contexts(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    test: (usize, &ir::Predicate, &super::resource::Witnesses),
    reach: TestReach,
    meter: &Rc<RunMeter>,
    visit: impl FnMut(usize, Forest, bool) -> Result<(), RunBound>,
) -> Result<(), crate::admission::RunError> {
    let (entry, predicate, witnesses) = test;
    predicate_test_contexts(
        program,
        shapes,
        (Some(entry), predicate, witnesses),
        reach,
        meter,
        visit,
    )
}

/// The test bodies a predicate runs, as `test_contexts`; `entry` is `None`
/// for a gate pattern or a checked conversion, which name no entry.
pub fn predicate_test_contexts(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    test: (Option<usize>, &ir::Predicate, &super::resource::Witnesses),
    reach: TestReach,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(usize, Forest, bool) -> Result<(), RunBound>,
) -> Result<(), crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let (entry, predicate, witnesses) = test;
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid = || Reason::Host("invalid guard test context".into());
        let tables = program.tables.borrow();
        if entry.is_some_and(|entry| tables.entries.get(entry).is_none()) {
            return Err(invalid());
        }
        visit_predicate_tests(
            predicate,
            &tables,
            &work,
            &mut |index, arguments, direct| {
                let test = tables.tests.get(index).ok_or_else(invalid)?;
                let body_index = program
                    .tests
                    .get(index)
                    .and_then(|body| *body)
                    .ok_or_else(invalid)?;
                let body =
                    program.bodies.get(body_index).ok_or_else(invalid)?;
                let shape = shapes
                    .get(body_index)
                    .and_then(Option::as_ref)
                    .ok_or_else(invalid)?;
                if body.node != test.body
                    || shape.source_node != body.node
                    || body.arity != 1
                    || body.captures != 0
                    || body.hidden.as_slice() != test.parameters.as_slice()
                {
                    return Err(invalid());
                }
                let mut meanings = super::resource::predicate_meanings(
                    arguments, witnesses, &tables, &work,
                )?;
                if meanings.0.len() != body.hidden.len() {
                    return Err(invalid());
                }
                work.edges(shape.parameters.len())?;
                for parameter in &shape.parameters {
                    // These are test-local binders, not the creator's witness keys.
                    work.nodes(1)?;
                    meanings.0.push(Type::Parameter(*parameter));
                }
                // Dormant Function syntax still validates its original body and
                // witnesses; it does not execute a Test on the enclosing value.
                if reach == TestReach::Value && !direct {
                    return Ok(());
                }
                visit(body_index, meanings, direct).map_err(|bound| {
                    meter.refuse(bound);
                    Reason::Budget
                })
            },
        )
    })();
    result.map_err(|_: Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            |bound| RunError::LimitExceeded {
                bound,
                at: Locator::default(),
            },
        )
    })
}

pub fn entry_witnesses(
    program: &crate::mir::Program,
    body_index: usize,
    meanings: &[Type],
    predicate: &ir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<super::resource::Witnesses, crate::admission::RunError> {
    captured_witnesses(program, body_index, meanings, predicate, true, meter)
}

/// The witnesses a running frame captures for a predicate it tests at
/// once: an entry, a gate or a checked conversion
/// (`Machine::predicate_witnesses` with `entry: false`).
pub fn site_witnesses(
    program: &crate::mir::Program,
    body_index: usize,
    meanings: &[Type],
    predicate: &ir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<super::resource::Witnesses, crate::admission::RunError> {
    captured_witnesses(program, body_index, meanings, predicate, false, meter)
}

fn captured_witnesses(
    program: &crate::mir::Program,
    body_index: usize,
    meanings: &[Type],
    predicate: &ir::Predicate,
    entry: bool,
    meter: &Rc<RunMeter>,
) -> Result<super::resource::Witnesses, crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let body = program.bodies.get(body_index).ok_or_else(|| {
        crate::admission::RunError::InvalidReference {
            at: crate::admission::Locator::default(),
        }
    })?;
    super::resource::capture_predicate(
        predicate,
        entry,
        &body.hidden,
        meanings,
        &program.tables.borrow(),
        &work,
    )
    .map_err(|_| {
        meter.exhausted().map_or_else(
            || crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            },
            Into::into,
        )
    })
}

/// Check transparent value references in the selected physical table context.
/// Body references and closure-owned place types are checked by the callable queue.
pub fn value_references(
    value: &crate::value::Value,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = value_reference(value, tables, &work);
    result.map_err(|_: Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            RunError::from,
        )
    })
}

fn value_reference(
    value: &crate::value::Value,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    use crate::value::{Reason, Value};
    let invalid = || Reason::Host("invalid value reference".into());
    match value {
        Value::Record(record) => {
            let meaning =
                tables.meanings.get(record.meaning).ok_or_else(invalid)?;
            let constructor = meaning
                .constructors
                .get(record.constructor)
                .ok_or_else(invalid)?;
            if constructor.fields.len() != record.fields.len() {
                return Err(invalid());
            }
        }
        Value::Meaning(meaning) => {
            type_references(meaning.as_type(), tables, work)?;
        }
        Value::Resource(reference) => {
            drop(super::resource::current(
                reference.resource_type(),
                tables,
                work,
            )?);
        }
        Value::Packed(packed) => {
            if packed.association().is_some() {
                drop(super::resource::packed_type(
                    packed, false, tables, work,
                )?);
                drop(super::resource::packed_type(packed, true, tables, work)?);
            } else {
                type_references(packed.source_type(), tables, work)?;
                type_references(packed.target_type(), tables, work)?;
            }
            if let Value::Packed(inner) = packed.value() {
                if !super::resource::packed_link(packed, inner, work)? {
                    return Err(invalid());
                }
            }
        }
        _ => (),
    }
    Ok(())
}

/// Stream the original With value's type, instantiated in its still-live owner.
/// This is provenance projection, not graph, membership or transport admission.
#[cfg(test)]
pub fn visit_environment<'a>(
    machine: &'a super::Machine,
    program: &crate::mir::Program,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        usize,
        &'a crate::value::Value,
        Forest,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    for entry in &machine.environment {
        meter.nodes(1)?;
        let (frame_index, body_index, node_index) =
            entry.origin.ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?;
        let at = Locator {
            body: Some(body_index),
            node: Some(node_index),
            ..Locator::default()
        };
        let invalid = || RunError::InvalidReference { at };
        let Some(super::Frame::Body(frame)) = machine.frames.get(frame_index)
        else {
            return Err(invalid());
        };
        if frame.body != body_index {
            return Err(invalid());
        }
        let body = program.bodies.get(body_index).ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        let node = tables.nodes.get(node_index).ok_or_else(invalid)?;
        let crate::ir::Kind::With { key, value, .. } = &node.kind else {
            return Err(invalid());
        };
        if *key != entry.key || tables.keys.get(*key).is_none() {
            return Err(invalid());
        }
        let original = &tables.nodes.get(*value).ok_or_else(invalid)?.ty;
        let projected = if machine.admission_shapes.is_empty() {
            super::resource::materialize(
                original,
                &body.hidden,
                &frame.meanings,
                &tables,
                &work,
                &mut Ok,
            )
        } else {
            project_frame(machine, frame, program, original, &work)
        }
        .map_err(|_| {
            meter.exhausted().map_or_else(invalid, |bound| {
                RunError::LimitExceeded { bound, at }
            })
        })?;
        drop(tables);
        meter.edges(1)?;
        visit(entry.key, &entry.value, projected)?;
    }
    Ok(())
}

pub fn types_equal(
    a: &Type,
    b: &Type,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    super::resource::equal_current(
        a,
        b,
        &super::resource::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

/// Preserve raw session slots while copying syntax; semantic substitution belongs
/// to the event's immutable catalog, not to a producer snapshot copy.
pub fn copy_type(ty: &Type, meter: &Rc<RunMeter>) -> Result<Forest, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::resource::materialize(
        ty,
        &[],
        &[],
        &ir::Tables::default(),
        &work,
        &mut Ok,
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn project_type(
    ty: &Type,
    parameters: &[usize],
    arguments: &[Type],
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<Forest, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::resource::materialize(
        ty, parameters, arguments, tables, &work, &mut Ok,
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn bound_type(
    ty: &Type,
    bindings: &[(usize, Type)],
    meter: &Rc<RunMeter>,
) -> Result<Type, RunBound> {
    super::resource::substitute_bindings(
        ty,
        bindings,
        &ir::Tables::default(),
        &super::resource::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn predicates_equal(
    a: &ir::Predicate,
    b: &ir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunBound> {
    use ir::Predicate as P;
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        work.edges(1)?;
        let mut pending = alloc::vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            work.nodes(1)?;
            work.proof(1)?;
            match (a, b) {
                (
                    P::Nonzero { when_integer: a },
                    P::Nonzero { when_integer: b },
                ) if a == b => {}
                (P::All(a), P::All(b)) | (P::Any(a), P::Any(b)) => {
                    if a.len() != b.len() {
                        return Ok(false);
                    }
                    work.edges(a.len())?;
                    work.proof(u64::try_from(a.len()).unwrap_or(u64::MAX))?;
                    pending.extend(a.iter().zip(b).rev());
                }
                (
                    P::Function {
                        parameter: a,
                        result: x,
                    },
                    P::Function {
                        parameter: b,
                        result: y,
                    },
                ) => {
                    work.edges(2)?;
                    pending.push((x, y));
                    pending.push((a, b));
                }
                (P::Not(a), P::Not(b)) => {
                    work.edges(1)?;
                    pending.push((a, b));
                }
                (
                    P::Test {
                        index: a,
                        meanings: x,
                    },
                    P::Test {
                        index: b,
                        meanings: y,
                    },
                ) => {
                    if a != b || x.len() != y.len() {
                        return Ok(false);
                    }
                    work.proof(u64::try_from(x.len()).unwrap_or(u64::MAX))?;
                    for (a, b) in x.iter().zip(y) {
                        if !super::resource::equal_current(a, b, &work)? {
                            return Ok(false);
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok::<_, crate::value::Reason>(true)
    })();
    result.map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub fn copy_predicate(
    predicate: &ir::Predicate,
    meter: &Rc<RunMeter>,
) -> Result<crate::value::resource::Predicates, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::resource::copy_predicate(predicate, &ir::Tables::default(), &work)
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use super::natives::CheckedNativeError;
pub fn checked_natives(
    tables: &ir::Tables,
    selected: &[usize],
    meter: Rc<RunMeter>,
) -> Result<Rc<super::Natives>, CheckedNativeError> {
    super::Natives::checked(
        tables,
        selected,
        &super::resource::Work::bounded(meter),
    )
    .map(Rc::new)
}
/// The checked natives for `selected`, with admission refusals.
pub fn checked_native_table(
    tables: &ir::Tables,
    selected: &[usize],
    meter: &Rc<RunMeter>,
) -> Result<Rc<super::Natives>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    checked_natives(tables, selected, Rc::clone(meter)).map_err(|error| {
        match error {
            CheckedNativeError::InvalidReference(declaration) => {
                RunError::InvalidReference {
                    at: Locator {
                        member: Some(declaration),
                        ..Locator::default()
                    },
                }
            }
            CheckedNativeError::Unknown(declaration) => {
                RunError::IncompatibleIntrinsic {
                    declaration,
                    at: Locator::default(),
                }
            }
            CheckedNativeError::Work(()) => meter.exhausted().map_or_else(
                || RunError::InvalidContract {
                    at: Locator::default(),
                },
                core::convert::Into::into,
            ),
        }
    })
}
/// Whether a Prelude declaration names a checked native. An unknown label
/// or an invalid result meaning is `false`: such a declaration stays
/// uninstalled rather than refusing a run that never selects it.
pub fn has_checked_native(
    tables: &ir::Tables,
    declaration: usize,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    match super::Natives::checked_one(
        tables,
        declaration,
        &super::resource::Work::bounded(Rc::clone(meter)),
    ) {
        Ok(_) => Ok(true),
        Err(
            CheckedNativeError::InvalidReference(_)
            | CheckedNativeError::Unknown(_),
        ) => Ok(false),
        Err(CheckedNativeError::Work(())) => {
            Err(meter.exhausted().map_or_else(
                || crate::admission::RunError::InvalidContract {
                    at: crate::admission::Locator::default(),
                },
                Into::into,
            ))
        }
    }
}
/// The dispatch members whose rows the VM's walks and `supplied` lookups
/// select by a value's tag (`natives::Members`). Such a walk routes an
/// uninstalled Prelude row of one of them to a run-time fault. The whole
/// struct is destructured, so a new walk member must be named here.
pub fn routed_members(
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<[Option<usize>; 9], crate::admission::RunError> {
    let super::natives::Members {
        eq,
        cmp,
        show,
        default,
        add,
        zero,
        len,
        read,
        concat,
    } = checked_native_table(tables, &[], meter)?.members;
    Ok([eq, cmp, show, default, add, zero, len, read, concat])
}

/// The labels of the [`routed_members`] a call to `callee` can walk by
/// tag: a derived walk's own member, a native's [`native_members`], and
/// `sort`'s `cmp`. A dispatch call routes its own member, by index.
pub fn walked_labels(
    program: &crate::mir::Program,
    callee: &crate::mir::Callee,
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
) -> Result<&'static [&'static str], crate::admission::RunError> {
    use crate::mir::Callee;
    Ok(match callee {
        Callee::Derived { kind, .. } => match kind {
            ir::Derived::Eq => &["eq"],
            ir::Derived::Cmp => &["cmp"],
            ir::Derived::Show => &["show"],
            ir::Derived::Default => &["default"],
        },
        Callee::Native(declaration) => {
            match native_members(program, *declaration, shape, meter)? {
                NativeMembers::Walk(labels) => labels,
                NativeMembers::Member(member) => member.labels(),
                NativeMembers::Sort => &["cmp"],
                NativeMembers::Read(_) => &["read"],
                // An unmodeled native leaves the graph incomplete.
                NativeMembers::None | NativeMembers::Unmodeled => &[],
            }
        }
        Callee::Body(_)
        | Callee::Host(_)
        | Callee::Dispatch { .. }
        | Callee::Value(_) => &[],
    })
}
/// Replace the installed program's natives with a checked superset table.
pub fn install_native_table(
    machine: &mut super::Machine,
    natives: Rc<super::Natives>,
) {
    if let Some((_, installed)) = &mut machine.natives {
        *installed = natives;
    }
}
/// Rebind the installed program to a checked withdrawal's post-journal
/// tables, then forget the withdrawn line as `Machine::withdraw` does after
/// the ordinary Session rolled its shared tables back.
pub fn withdraw_installed(
    machine: &mut super::Machine,
    tables: Rc<core::cell::RefCell<ir::Tables>>,
    withdrawn: &crate::session::Withdrawn,
) {
    if let Some(program) = machine.program.as_mut() {
        Rc::make_mut(program).tables = tables;
    }
    machine.withdraw(withdrawn);
}
pub fn install_natives(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    natives: Rc<super::Natives>,
) {
    machine.natives =
        Some((program.tables.borrow().declarations.len(), natives));
}

pub fn checked_prelude(
    tables: &ir::Tables,
    meter: &RunMeter,
) -> Result<Rc<crate::value::Prelude>, RunBound> {
    let work = u64::try_from(tables.meanings.len())
        .ok()
        .and_then(|n| n.checked_mul(16))
        .ok_or(RunBound::Work)?;
    meter.work(work)?;
    meter.nodes(1)?;
    Ok(Rc::new(crate::value::Prelude::new(tables)))
}
pub const fn prelude_indices(
    prelude: &crate::value::Prelude,
) -> [Option<usize>; 16] {
    let crate::value::Prelude {
        bool,
        ordering,
        maybe,
        result,
        either,
        parse_error,
        utf8_error,
        count,
        form,
        integer,
        f32,
        f64,
        string,
        vec,
        deque,
        limit_error,
    } = prelude;
    [
        *bool,
        *ordering,
        *maybe,
        *result,
        *either,
        *parse_error,
        *utf8_error,
        *count,
        *form,
        *integer,
        *f32,
        *f64,
        *string,
        *vec,
        *deque,
        *limit_error,
    ]
}
pub fn install_prelude(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    prelude: Rc<crate::value::Prelude>,
) {
    machine.prelude = Some((program.tables.borrow().meanings.len(), prelude));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::RunLimits;
    use alloc::boxed::Box;

    #[test]
    fn resource_free_deep_copy_charges_before_growth_and_drops_iteratively() {
        let mut syntax = Forest(alloc::vec![Type::Unit]);
        for _ in 0..4096 {
            let inner = syntax.0.pop().unwrap();
            syntax.0.push(Type::Not(Box::new(inner)));
        }
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let copied = copy_type(&syntax.0[0], &meter).unwrap();
        let exact = meter.charges();
        assert_eq!(exact.nodes, 4097);
        assert!(exact.edges >= 4097);
        for limits in [
            RunLimits {
                nodes: exact.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: exact.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: exact.work - 1,
                ..RunLimits::default()
            },
        ] {
            assert!(copy_type(&syntax.0[0], &Rc::new(RunMeter::new(limits)))
                .is_err());
        }
        let exact_limits = RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: 0,
            work: exact.work,
        };
        assert!(
            copy_type(&syntax.0[0], &Rc::new(RunMeter::new(exact_limits)))
                .is_ok()
        );
        drop(copied);
        drop(syntax);
    }
}

#[cfg(test)]
mod environment_tests {
    use super::*;
    use crate::{
        admission::{
            producer::{CheckedSession, Executable},
            Limits, ProducerLimits, RunError, RunLimits,
        },
        embed::Outcome,
        value::{Reason, Value},
        vm::{Frame, Machine},
    };

    fn executable() -> Executable {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub inspect: () -> Integer").unwrap();
        let mut session = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(Ok(report)) =
            session.line("with marker 7 { inspect () }")
        else {
            panic!("source")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        report.executable().unwrap().clone()
    }

    #[test]
    fn accepted_execution_retains_actual_environment_origin_without_a_proof_meter(
    ) {
        let code = executable();
        let mut ordinary = Machine::new(None);
        let expected = ordinary.run(&code.0.program);
        assert!(matches!(expected, Outcome::Request(_)));
        assert!(ordinary
            .environment
            .iter()
            .all(|entry| entry.origin.is_none()));
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let ready = prepare_program(&machine, &code, &[], None, true, &setup)
            .unwrap()
            .finish(&[], &setup)
            .unwrap();
        let prepared_charges = setup.charges();
        let (program, _owners, _lease) = ready.install(&mut machine);
        assert!(machine.admission_meter.is_none());
        assert!(!machine.admission_shapes.is_empty());
        assert_eq!(run_installed(&mut machine), expected);
        assert!(machine
            .environment
            .iter()
            .all(|entry| entry.origin.is_some()));
        let before = machine.charged();
        assert_eq!(before, ordinary.charged());
        let mut count = 0;
        visit_environment(&machine, &program,
            &Rc::new(RunMeter::new(RunLimits::default())), |_, value, expected| {
                assert_eq!(value, &Value::Int(7));
                assert!(matches!(&expected.0[0], Type::Meaning {index, arguments}
                    if arguments.is_empty() && program.tables.borrow().meanings[*index].label == "Integer"));
                count += 1;
                Ok(())
            }).unwrap();
        assert_eq!(count, 1);
        assert_eq!(machine.charged(), before);
        assert_eq!(setup.charges(), prepared_charges);
        let expected = ordinary.reply(
            &code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(9))),
        );
        assert_eq!(
            machine
                .reply(&program, crate::embed::Reply::Value(Ok(Value::Int(9)))),
            expected
        );
        assert!(matches!(expected, Outcome::Done(Ok(Value::Int(9)))));
        assert_eq!(machine.charged(), ordinary.charged());
        assert!(machine.environment.is_empty());
    }

    #[test]
    fn actual_push_reserves_entry_before_growth_with_independent_quota() {
        let code = executable();
        let trial = |limits| {
            let mut machine = Machine::new(None);
            machine.begin(&code.0.program);
            let program = machine.joined();
            machine.enter_next(&program).unwrap();
            loop {
                let Frame::Body(frame) = machine.frames.last().unwrap() else {
                    panic!("original main")
                };
                let block = &program.bodies[frame.body].blocks[frame.block];
                if matches!(
                    block.statements.get(frame.statement),
                    Some(crate::mir::Statement::Push { .. })
                ) {
                    break;
                }
                assert!(matches!(
                    machine.step(&program),
                    Ok(super::super::Flow::Continue)
                ));
            }
            let meter = Rc::new(RunMeter::new(limits));
            install_meter(&mut machine, Rc::clone(&meter));
            let capacity = machine.environment.capacity();
            let fuel = machine.charged();
            let result = machine.step(&program);
            if let Err(fault) = &result {
                assert!(matches!(fault.reason, Reason::Budget));
                assert!(machine.environment.is_empty());
                assert_eq!(machine.environment.capacity(), capacity);
            } else {
                assert_eq!(machine.environment.len(), 1);
                assert_eq!(machine.environment[0].value, Value::Int(7));
                assert!(machine.environment[0].origin.is_some());
            }
            assert_eq!(
                machine.charged(),
                fuel,
                "proof quota does not consume original fuel"
            );
            (result.is_ok(), meter.charges(), meter.exhausted())
        };
        let (ok, charges, _) = trial(RunLimits::default());
        assert!(ok);
        let exact = RunLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        assert!(trial(exact).0);
        for (limits, bound) in [
            (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..exact
                },
                RunBound::Nodes,
            ),
            (RunLimits { edges: 0, ..exact }, RunBound::Edges),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..exact
                },
                RunBound::Edges,
            ),
            (RunLimits { work: 0, ..exact }, RunBound::Work),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..exact
                },
                RunBound::Work,
            ),
        ] {
            let (ok, _, exhausted) = trial(limits);
            assert!(!ok);
            assert_eq!(exhausted, Some(bound));
        }
    }

    #[test]
    fn missing_or_mismatched_environment_origin_is_never_projected() {
        // Mechanical metadata validation, including the installed valid baseline.
        // Genuine production provenance is exercised in producer suspension tests.
        let code = executable();
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&code.0.program), Outcome::Request(_)));
        let program = machine.joined();
        let body = match &machine.frames[0] {
            Frame::Body(frame) => frame.body,
            Frame::Native(_) => panic!("original owner"),
        };
        let node = program.bodies[body]
            .blocks
            .iter()
            .find_map(|block| {
                block.statements.iter().zip(&block.nodes).find_map(
                    |(statement, node)| {
                        matches!(statement, crate::mir::Statement::Push { .. })
                            .then_some(*node)
                    },
                )
            })
            .unwrap();
        let valid = Some((0, body, node));
        let not_with = program
            .tables
            .borrow()
            .nodes
            .iter()
            .position(|node| !matches!(node.kind, crate::ir::Kind::With { .. }))
            .unwrap();
        machine.environment[0].origin = valid;
        visit_environment(&machine,&program,&Rc::new(RunMeter::new(RunLimits::default())),|_,value,ty| {
            assert_eq!(value,&Value::Int(7));
            assert!(matches!(&ty.0[0],Type::Meaning {index,arguments} if arguments.is_empty() && program.tables.borrow().meanings[*index].label=="Integer"));
            Ok(())
        }).unwrap();
        // Mechanical negative metadata controls; none is admitted or executed.
        for origin in [
            None,
            Some((usize::MAX, body, node)),
            Some((0, usize::MAX, node)),
            Some((0, body, usize::MAX)),
            Some((0, body, not_with)),
        ] {
            machine.environment[0].origin = origin;
            assert!(matches!(
                visit_environment(
                    &machine,
                    &program,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                    |_, _, _| panic!("invalid root must not escape")
                ),
                Err(RunError::InvalidReference { .. })
            ));
        }
        machine.environment[0].origin = valid;
        machine.environment[0].key = usize::MAX;
        assert!(matches!(
            visit_environment(
                &machine,
                &program,
                &Rc::new(RunMeter::new(RunLimits::default())),
                |_, _, _| panic!("wrong key must not escape")
            ),
            Err(RunError::InvalidReference { .. })
        ));
    }
}

#[cfg(test)]
mod dag_tests {
    use super::*;
    use crate::{admission::RunLimits, value::Value};

    #[test]
    fn resource_free_shared_dag_is_paid_by_nodes_edges_and_comparisons() {
        let mut value = Value::Int(1);
        for _ in 0..48 {
            value = Value::Tuple(Rc::new(alloc::vec![value.clone(), value]));
        }
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let work = super::super::resource::Work::bounded(Rc::clone(&meter));
        assert!(
            super::super::resource::logical_data_only(&value, &work).unwrap()
        );
        let exact = meter.charges();
        assert!(exact.nodes < 300);
        assert!(exact.edges < 200);
        assert!(exact.work > exact.nodes as u64);
        for limits in [
            RunLimits {
                nodes: exact.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: exact.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: exact.work - 1,
                ..RunLimits::default()
            },
        ] {
            let meter = Rc::new(RunMeter::new(limits));
            assert!(super::super::resource::logical_data_only(
                &value,
                &super::super::resource::Work::bounded(meter)
            )
            .is_err());
        }
    }
}

struct KeptProgram {
    program: Option<Rc<crate::mir::Program>>,
    catalog: Rc<crate::admission::producer::Catalog>,
}
impl Drop for KeptProgram {
    fn drop(&mut self) {
        super::release_program(&mut self.program);
    }
}

/// Scratch code and its authentic owners. This is private preparation, not an
/// execution permit: the runtime owner still proves lineage and graph/profile gates.
pub struct PreparedProgram {
    kept: Option<KeptProgram>,
    joined: PreparedJoin,
    shapes: alloc::vec::Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    owners: alloc::vec::Vec<Rc<crate::admission::producer::Catalog>>,
    code: crate::admission::producer::Executable,
    prelude: Rc<crate::value::Prelude>,
    retained_catalog: Option<Rc<crate::admission::producer::Catalog>>,
    retained_modules: Option<alloc::vec::Vec<bool>>,
}
#[expect(
    clippy::large_enum_variant,
    reason = "keep ordinary scratch preparation inline without adding allocations or admission charges"
)]
enum PreparedJoin {
    Compiled(super::merge::Prepared),
    Retained(Rc<crate::mir::Program>),
}
impl PreparedJoin {
    fn program(&self) -> &crate::mir::Program {
        match self {
            Self::Compiled(joined) => joined.program(),
            Self::Retained(program) => program,
        }
    }
    const fn fresh(&self) -> bool {
        match self {
            Self::Compiled(joined) => joined.fresh,
            Self::Retained(_) => false,
        }
    }
    fn install(self) -> (Rc<crate::mir::Program>, bool) {
        match self {
            Self::Compiled(joined) => {
                let (program, _, fresh) = joined.into_parts();
                (program, fresh)
            }
            Self::Retained(program) => (program, false),
        }
    }
}
pub struct ReadyProgram {
    prepared: PreparedProgram,
    natives: Rc<super::Natives>,
}
impl PreparedProgram {
    pub(crate) fn same_producer(
        &self,
        code: &crate::admission::Executable,
    ) -> bool {
        Rc::ptr_eq(&self.code.0.owner, &code.0.owner)
    }
    pub(crate) const fn retained(&self) -> bool {
        self.retained_catalog.is_some()
    }
    pub(crate) fn program(&self) -> &crate::mir::Program {
        self.joined.program()
    }
    pub(crate) fn shapes(
        &self,
    ) -> &[Option<Rc<crate::compile::admission::BodyShape>>] {
        &self.shapes
    }
    pub(crate) fn owners(&self) -> &[Rc<crate::admission::producer::Catalog>] {
        &self.owners
    }
    pub(crate) fn prelude(&self) -> &crate::value::Prelude {
        &self.prelude
    }
    pub(crate) fn target_catalog(
        &self,
    ) -> &crate::admission::producer::Catalog {
        self.retained_catalog
            .as_deref()
            .unwrap_or(&self.code.0.catalog)
    }
    pub(crate) fn intrinsics(&self) -> &crate::admission::Interface {
        &self.code.0.owner.intrinsics
    }
    pub(crate) fn retained_prelude(
        &self,
        meter: &RunMeter,
    ) -> Result<Rc<crate::value::Prelude>, crate::admission::RunError> {
        meter.edges(1)?;
        Ok(Rc::clone(&self.prelude))
    }
    fn validate_machine(
        &self,
        machine: &super::Machine,
        meter: &RunMeter,
    ) -> Result<(), crate::admission::RunError> {
        if let Some(kept) = &self.kept {
            meter.work(1)?;
            if !machine
                .program
                .as_ref()
                .zip(kept.program.as_ref())
                .is_some_and(|(current, original)| {
                    Rc::ptr_eq(current, original)
                })
            {
                return Err(crate::admission::RunError::StaleContext {
                    at: crate::admission::Locator::default(),
                });
            }
        }
        Ok(())
    }
    pub(crate) fn visit_entries(
        &self,
        machine: &super::Machine,
        meter: &Rc<RunMeter>,
        mut visit: impl FnMut(
            usize,
            Forest,
        ) -> Result<(), crate::admission::RunError>,
    ) -> Result<(), crate::admission::RunError> {
        self.validate_machine(machine, meter)?;
        let program = self.program();
        for (module, body) in &program.inits {
            meter.work(1)?;
            if self
                .retained_modules
                .as_ref()
                .is_some_and(|modules| modules.get(*module) != Some(&true))
            {
                continue;
            }
            if self.joined.fresh()
                || !machine.initialized.get(*module).copied().unwrap_or(false)
            {
                visit(
                    *body,
                    initial_body_context(program, &self.shapes, *body, meter)?,
                )?;
            }
        }
        if self.retained_catalog.is_some() {
            return Ok(());
        }
        meter.work(1)?;
        visit(
            program.main,
            initial_body_context(program, &self.shapes, program.main, meter)?,
        )
    }
    /// Whether module initialization may still write slots before main.
    pub(crate) fn has_initializers(
        &self,
        machine: &super::Machine,
        meter: &RunMeter,
    ) -> Result<bool, crate::admission::RunError> {
        for (module, _) in &self.program().inits {
            meter.work(1)?;
            if self
                .retained_modules
                .as_ref()
                .is_some_and(|modules| modules.get(*module) != Some(&true))
            {
                continue;
            }
            if self.joined.fresh()
                || !machine.initialized.get(*module).copied().unwrap_or(false)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn global_context(
        &self,
        machine: &super::Machine,
        definition: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<(usize, Forest)>, crate::admission::RunError> {
        if self
            .known_global(machine, self.program(), definition, meter)?
            .is_some()
        {
            return Ok(None);
        }
        let Some(body) =
            self.program().globals.get(definition).copied().flatten()
        else {
            return Ok(None);
        };
        Ok(Some((
            body,
            initial_body_context(self.program(), &self.shapes, body, meter)?,
        )))
    }
    pub(crate) fn visit_global_entries(
        &self,
        machine: &super::Machine,
        site: (usize, usize),
        meter: &Rc<RunMeter>,
        mut visit: impl FnMut(
            usize,
            Forest,
        ) -> Result<(), crate::admission::RunError>,
    ) -> Result<(), crate::admission::RunError> {
        use crate::admission::{Locator, RunError};
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(site.0),
                block: Some(site.1),
                ..Locator::default()
            },
        };
        let block = self
            .program()
            .bodies
            .get(site.0)
            .and_then(|body| body.blocks.get(site.1))
            .ok_or_else(invalid)?;
        meter.work(
            u64::try_from(block.statements.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        meter.work(1)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                if let crate::mir::Operand::Global(definition) = operand {
                    if let Some((body, meanings)) =
                        self.global_context(machine, *definition, meter)?
                    {
                        visit(body, meanings)?;
                    }
                }
                Ok::<_, RunError>(())
            })();
            match result {
                Ok(()) => Ok(None),
                Err(error) => {
                    failure = Some(error);
                    Err(crate::value::Reason::Budget)
                }
            }
        };
        let result = (|| {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| failure.unwrap_or_else(invalid))
    }
    pub(crate) fn known_global<'a>(
        &self,
        machine: &'a super::Machine,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<&'a crate::value::Value>, crate::admission::RunError>
    {
        use crate::admission::{Locator, RunError};
        meter.work(1)?;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        if !core::ptr::eq(program, self.program()) {
            return Err(invalid());
        }
        if self
            .target_catalog()
            .generations
            .get(Space::Definition, definition)
            .is_none()
        {
            return Err(invalid());
        }
        let Some(kept) = &self.kept else {
            return Ok(None);
        };
        self.validate_machine(machine, meter)?;
        meter.work(1)?;
        let original =
            kept.catalog.generations.get(Space::Definition, definition);
        if original.is_none() {
            return Ok(None);
        }
        if original
            != self
                .target_catalog()
                .generations
                .get(Space::Definition, definition)
        {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        Ok(machine.globals.get(definition).and_then(Option::as_ref))
    }
    pub(crate) fn finish(
        self,
        selected: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<ReadyProgram, crate::admission::RunError> {
        let natives = checked_native_table(
            &self.program().tables.borrow(),
            selected,
            meter,
        )?;
        Ok(ReadyProgram {
            prepared: self,
            natives,
        })
    }
}
impl ReadyProgram {
    /// Commit the exact scratch join after every caller gate accepted. No join,
    /// selection, quota check or unchecked cache construction occurs here.
    pub(crate) fn install(
        self,
        machine: &mut super::Machine,
    ) -> (
        Rc<crate::mir::Program>,
        alloc::vec::Vec<Rc<crate::admission::producer::Catalog>>,
        crate::admission::producer::Executable,
    ) {
        let PreparedProgram {
            kept: _kept,
            joined,
            shapes,
            owners,
            code,
            prelude,
            retained_catalog: _,
            retained_modules: _,
        } = self.prepared;
        let (program, fresh) = joined.install();
        if fresh {
            machine.truncate_globals(0);
            machine.initialized.clear();
        }
        super::release_program(&mut machine.program);
        machine.program = Some(Rc::clone(&program));
        machine.natives =
            Some((program.tables.borrow().declarations.len(), self.natives));
        machine.prelude =
            Some((program.tables.borrow().meanings.len(), prelude));
        machine.ordinary_resources = false;
        machine.admission_shapes = shapes;
        machine.admission_meter = None;
        machine.prepare(&program);
        machine.reset_run();
        (program, owners, code)
    }
}
#[expect(
    clippy::too_many_lines,
    reason = "one ordered admission pass: each check guards the state the next step installs"
)]
pub fn prepare_program(
    machine: &super::Machine,
    code: &crate::admission::producer::Executable,
    kept_owners: &[Rc<crate::admission::producer::Catalog>],
    kept_catalog: Option<&Rc<crate::admission::producer::Catalog>>,
    fresh: bool,
    meter: &Rc<RunMeter>,
) -> Result<PreparedProgram, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidReference {
        at: Locator::default(),
    };
    let kept = if fresh {
        0
    } else {
        machine.program.as_ref().ok_or_else(invalid)?.bodies.len()
    };
    if !fresh
        && (machine.admission_shapes.len() != kept || kept_owners.len() != kept)
    {
        return Err(RunError::StaleContext {
            at: Locator::default(),
        });
    }
    let kept_program = if fresh {
        None
    } else {
        meter.work(1)?;
        meter.edges(2)?;
        let program = machine.program.as_ref().ok_or_else(invalid)?;
        let catalog = kept_catalog.ok_or_else(invalid)?;
        if !Rc::ptr_eq(&program.tables, &catalog.tables)
            || machine.globals.len() > catalog.tables.borrow().definitions.len()
        {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        Some(KeptProgram {
            program: Some(Rc::clone(program)),
            catalog: Rc::clone(catalog),
        })
    };
    let joined = super::merge::prepare(
        machine.program.as_deref(),
        &code.0.program,
        fresh,
        meter,
    )?;
    let program = joined.program();
    if joined.mapping.len() != code.0.shapes.len() {
        return Err(invalid());
    }
    meter.edges(program.bodies.len())?;
    meter.edges(program.bodies.len())?;
    meter.work(
        u64::try_from(program.bodies.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    let mut shapes = alloc::vec::Vec::new();
    let mut owners = alloc::vec::Vec::new();
    let reused = kept.min(program.bodies.len());
    for (shape, owner) in machine
        .admission_shapes
        .iter()
        .zip(kept_owners)
        .take(reused)
    {
        shapes.push(Some(Rc::clone(shape.as_ref().ok_or_else(invalid)?)));
        owners.push(Rc::clone(owner));
    }
    shapes.resize(program.bodies.len(), None);
    owners.resize(program.bodies.len(), Rc::clone(&code.0.catalog));
    meter.work(
        u64::try_from(joined.mapping.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    for (source, target) in joined.mapping.iter().enumerate() {
        if let Some(target) = target {
            let body = program.bodies.get(*target).ok_or_else(invalid)?;
            let shape = &code.0.shapes[source];
            if shape.source_node != body.node {
                return Err(invalid());
            }
            if let Some(existing) = &shapes[*target] {
                if existing.source_node != body.node {
                    return Err(invalid());
                }
            } else {
                meter.edges(1)?;
                shapes[*target] = Some(Rc::clone(shape));
            }
        }
    }
    meter.work(
        u64::try_from(shapes.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    if shapes.iter().any(Option::is_none) {
        return Err(invalid());
    }
    let tables = program.tables.borrow();
    let globals = tables.definitions.len().saturating_sub(if fresh {
        0
    } else {
        machine.globals.len()
    });
    let initialized = tables.modules.len().saturating_sub(if fresh {
        0
    } else {
        machine.initialized.len()
    });
    meter.edges(
        globals
            .checked_add(initialized)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?,
    )?;
    if fresh {
        meter.work(
            u64::try_from(machine.initialized.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
    }
    let prelude = checked_prelude(&tables, meter)?;
    drop(tables);
    meter.edges(1)?;
    Ok(PreparedProgram {
        kept: kept_program,
        joined: PreparedJoin::Compiled(joined),
        shapes,
        owners,
        code: code.clone(),
        prelude,
        retained_catalog: None,
        retained_modules: None,
    })
}

/// Prepare the installed physical body map without joining or replaying main.
/// This remains scratch evidence; the runtime must prove every root and call.
pub fn prepare_root(
    machine: &super::Machine,
    code: &crate::admission::Executable,
    owners: &[Rc<crate::admission::producer::Catalog>],
    catalog: &Rc<crate::admission::producer::Catalog>,
    modules: &[bool],
    meter: &Rc<RunMeter>,
) -> Result<PreparedProgram, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::StaleContext {
        at: Locator::default(),
    };
    let program = machine.program.as_ref().ok_or_else(invalid)?;
    if !Rc::ptr_eq(&program.tables, &catalog.tables)
        || owners.len() != program.bodies.len()
        || machine.admission_shapes.len() != program.bodies.len()
        || modules.len() != program.tables.borrow().modules.len()
    {
        return Err(invalid());
    }
    meter.edges(program.bodies.len().checked_mul(2).ok_or(RunBound::Edges)?)?;
    meter.edges(modules.len())?;
    meter.work(
        u64::try_from(program.bodies.len()).map_err(|_| RunBound::Work)?,
    )?;
    let mut shapes = alloc::vec::Vec::new();
    let mut retained_owners = alloc::vec::Vec::new();
    for (shape, owner) in machine.admission_shapes.iter().zip(owners) {
        shapes.push(Some(Rc::clone(shape.as_ref().ok_or_else(invalid)?)));
        retained_owners.push(Rc::clone(owner));
    }
    let prelude = checked_prelude(&program.tables.borrow(), meter)?;
    meter.edges(5)?;
    Ok(PreparedProgram {
        kept: Some(KeptProgram {
            program: Some(Rc::clone(program)),
            catalog: Rc::clone(catalog),
        }),
        joined: PreparedJoin::Retained(Rc::clone(program)),
        shapes,
        owners: retained_owners,
        code: code.clone(),
        prelude,
        retained_catalog: Some(Rc::clone(catalog)),
        retained_modules: Some(modules.to_vec()),
    })
}

/// A checked entry consumed after its selected initializers, in place of main.
#[derive(Debug)]
pub(super) struct RetainedCall {
    root: crate::value::Value,
    input: Option<crate::value::Value>,
    shape: InvocationShape,
    modules: alloc::vec::Vec<bool>,
}
impl RetainedCall {
    pub(super) fn allows_module(&self, module: usize) -> bool {
        self.modules.get(module) == Some(&true)
    }
}
impl Drop for RetainedCall {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.root,
            crate::value::Value::Unit,
        ));
        if let Some(value) = self.input.take() {
            crate::value::resource::Values::drain(value);
        }
    }
}

/// Only the checked root gate supplies this entry and its invocation shape.
pub fn begin_retained_call(
    machine: &mut super::Machine,
    root: crate::value::Value,
    input: Option<crate::value::Value>,
    shape: InvocationShape,
    modules: alloc::vec::Vec<bool>,
) {
    let call = RetainedCall {
        root,
        input,
        shape,
        modules,
    };
    if let Some(input) = &call.input {
        let program = machine.joined();
        let work = machine.resource_work();
        let result = super::resource::Frozen::capture(
            &call.shape.parameters()[0],
            &program.tables.borrow(),
            machine.prelude(),
            &work,
        )
        .and_then(|expected| {
            if expected.fits(input, &program.tables.borrow(), &work)? {
                Ok(())
            } else {
                Err(expected.input_mismatch())
            }
        });
        if let Err(reason) = machine.pay(work.spent()).and(result) {
            let crate::value::Value::Function(function) = &call.root else {
                unreachable!("checked root callable")
            };
            let node = program.bodies[function.body].node;
            machine.end();
            machine.queue(Some(crate::embed::Outcome::Done(Err(
                super::Machine::fault(&program, node, reason),
            ))));
            return;
        }
    }
    machine.retained_entry = Some(call);
    machine.stepping = true;
}

impl super::Machine {
    pub(super) fn enter_retained(&mut self, program: &crate::mir::Program) {
        let mut call =
            self.retained_entry.take().expect("checked retained entry");
        let crate::value::Value::Function(function) = &call.root else {
            unreachable!("checked root callable")
        };
        let node = program.bodies[function.body].node;
        let args = call.input.take().into_iter().collect();
        let flow = self.call_value_shaped(
            program,
            &call.root,
            args,
            Some(&call.shape),
            super::Return::Finish,
            node,
        );
        let settled = self.settle(program, flow);
        self.queue(settled);
    }
}

/// Use the ordinary stop queue even when a data-only import has no Program.
pub fn queue_retained_data(
    machine: &mut super::Machine,
    value: crate::value::Value,
) {
    machine.reset_run();
    machine.stage = None;
    machine.queue(Some(crate::embed::Outcome::Done(Ok(value))));
}

pub fn take_retained_data(machine: &mut super::Machine) -> Option<super::Stop> {
    machine.stops.pop_front()
}

#[cfg(test)]
/// Continue only the program already installed by the accepted scratch owner.
pub fn run_installed(
    machine: &mut super::Machine,
) -> crate::embed::Outcome<Result<crate::value::Value, super::Fault>> {
    let program = machine.joined();
    machine.advance(&program)
}

#[cfg(test)]
pub const fn begin_installed(machine: &mut super::Machine) {
    machine.stepping = true;
}

/// Begin the installed run as legacy `begin_with_input` would. Its input fuel
/// is charged only here, after every admission gate accepted.
pub fn begin_installed_with_input(
    machine: &mut super::Machine,
    input: Option<crate::value::Value>,
) {
    machine.stepping = true;
    let Some(input) = input else { return };
    let program = machine.joined();
    let line = program.bodies[program.main].node;
    if let Err(reason) = machine.admit_input(&program, &input) {
        machine.end();
        machine.stepping = false;
        machine
            .stops
            .push_back(super::Stop::Done(Err(super::Machine::fault(
                &program, line, reason,
            ))));
        return;
    }
    machine.input = Some(super::Input::Owed { value: input, line });
}

/// The scratch main's input spot, with the legacy `borrowed_input_spot` arity
/// rule, before any supplied value is inspected.
pub fn input_spot<T>(
    program: &crate::mir::Program,
    meter: &RunMeter,
    visit: impl FnOnce(&Type, &ir::Tables) -> Result<T, crate::admission::RunError>,
) -> Result<T, crate::admission::RunError> {
    meter.work(1)?;
    let tables = program.tables.borrow();
    let spot =
        super::borrowed_input_spot(program, &tables).map_err(|error| {
            crate::admission::RunError::InputArity { spots: error.spots }
        })?;
    visit(spot, &tables)
}

pub fn install_meter(machine: &mut super::Machine, meter: Rc<RunMeter>) {
    machine.admission_meter = Some(meter);
}

/// Compile evaluation owns a fresh machine; install policy after the original
/// join clears its caches and before original preparation can choose natives.
pub fn evaluate_prepared<E>(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    prepare: impl FnOnce(
        &mut super::Machine,
        &crate::mir::Program,
        &[Option<usize>],
    ) -> Result<(), E>,
) -> Result<crate::embed::Outcome<Result<crate::value::Value, super::Fault>>, E>
{
    let program = machine.open_prepared(program, prepare)?;
    Ok(machine.advance(&program))
}

/// One actual invocation owns its parameter, result and hidden witness syntax.
/// Parameters precede the result; remaining roots are the selected witnesses.
#[derive(Debug)]
pub struct InvocationShape {
    types: Forest,
    arity: usize,
    instantiation: Option<ir::Instantiation>,
}
impl InvocationShape {
    pub(super) fn result_only(result: Type) -> Self {
        Self {
            types: Forest(alloc::vec![result]),
            arity: 0,
            instantiation: None,
        }
    }
    pub(crate) fn parameters(&self) -> &[Type] {
        &self.types.0[..self.arity]
    }
    pub(crate) fn result(&self) -> &Type {
        &self.types.0[self.arity]
    }
    pub(crate) fn witnesses(&self) -> &[Type] {
        &self.types.0[self.arity + 1..]
    }
    pub(super) fn selected(
        row: &ir::DispatchRow,
        bindings: &[(usize, Type)],
        arity: usize,
        result: Type,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        use crate::value::Reason;
        work.nodes(1)?;
        let mut types = Forest::default();
        let mut callable = &row.ty;
        for _ in 0..arity {
            work.pay(1)?;
            let Type::Function { parameter, result } = callable else {
                return Err(Reason::Host(
                    "invalid supplied member arity".into(),
                ));
            };
            work.edges(1)?;
            types.0.push(super::resource::substitute_bindings(
                parameter, bindings, tables, work,
            )?);
            callable = result;
        }
        work.edges(1)?;
        types.0.push(result);
        work.edges(bindings.len())?;
        for (_, ty) in bindings {
            let mut copied = super::resource::materialize(
                ty,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut copied.0);
        }
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }
}

impl super::Machine {
    /// Read the compiler's actual formal places at the paused call terminator.
    pub(super) fn invocation_shape(
        &self,
        program: &crate::mir::Program,
    ) -> Result<Option<InvocationShape>, crate::value::Reason> {
        if self.admission_shapes.is_empty() {
            return Ok(None);
        }
        let work = self.resource_work().independent();
        let shape = (|| {
            let frame = self
                .frames
                .iter()
                .rev()
                .find_map(|frame| match frame {
                    super::Frame::Body(frame) => Some(frame),
                    super::Frame::Native(_) => None,
                })
                .expect("caller's body");
            let metadata = self
                .admission_shapes
                .get(frame.body)
                .and_then(Option::as_ref)
                .ok_or_else(|| {
                    crate::value::Reason::Host(
                        "missing invocation creation shape".into(),
                    )
                })?;
            invocation_context(
                program,
                (frame.body, frame.block),
                metadata,
                &work,
                &mut |ty| project_frame(self, frame, program, ty, &work),
            )
            .map(Some)
        })();
        shape
    }
}

/// The selected operation: its index, its witness types and its contract row.
type CallUse<'a> = (usize, &'a [(usize, Type)], Option<(usize, usize)>);

/// Preserve the original operation priority for both witness projection and
/// source-contract selection at the same physical invocation site.
fn selected_call_use<'a>(
    requirements: &'a crate::admission::Requirements,
    site: (usize, usize),
    work: &super::resource::Work,
) -> Result<Option<CallUse<'a>>, crate::value::Reason> {
    let operations = requirements.body_operations(site.0).unwrap_or(&[]);
    for priority in 0..3 {
        for operation in operations {
            work.pay(1)?;
            let bindings = match &operation.operation {
                crate::admission::Operation::Call { block }
                    if priority == 0 && *block == site.1 =>
                {
                    Some(&[][..])
                }
                crate::admission::Operation::SelectedRow {
                    block,
                    bindings,
                    ..
                } if priority == 1 && *block == site.1 => {
                    Some(bindings.as_slice())
                }
                crate::admission::Operation::ReceiverAdapter { .. }
                    if priority == 2 =>
                {
                    Some(&[][..])
                }
                _ => None,
            };
            if let Some(bindings) = bindings {
                let adapter = match operation.operation {
                    crate::admission::Operation::ReceiverAdapter {
                        dispatch,
                        row,
                    } => Some((dispatch, row)),
                    _ => None,
                };
                return Ok(Some((operation.usage, bindings, adapter)));
            }
        }
    }
    Ok(None)
}

pub fn call_contract<'a>(
    program: &'a crate::mir::Program,
    site: (usize, usize),
    meter: &Rc<RunMeter>,
) -> Result<
    Option<(
        &'a crate::admission::Use,
        &'a crate::admission::SourceContract,
    )>,
    crate::admission::RunError,
> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let invalid = || RunError::InvalidReference { at };
    meter.work(1)?;
    if !program
        .bodies
        .get(site.0)
        .and_then(|body| body.blocks.get(site.1))
        .is_some_and(|block| {
            matches!(block.terminator, crate::mir::Terminator::Call { .. })
        })
    {
        return Err(invalid());
    }
    let Some(requirements) = &program.host_contracts else {
        return Ok(None);
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let selected = selected_call_use(requirements, site, &work)
        .map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))?;
    let Some((index, _, _)) = selected else {
        return Ok(None);
    };
    let usage = requirements.uses().get(index).ok_or_else(invalid)?;
    let source = requirements
        .sources()
        .get(usage.source)
        .ok_or_else(invalid)?;
    Ok(Some((usage, source)))
}

fn invocation_context(
    program: &crate::mir::Program,
    site: (usize, usize),
    metadata: &crate::compile::admission::BodyShape,
    work: &super::resource::Work,
    project: &mut impl FnMut(&Type) -> Result<Forest, crate::value::Reason>,
) -> Result<InvocationShape, crate::value::Reason> {
    let invalid = || crate::value::Reason::Host("invalid call context".into());
    let body = program.bodies.get(site.0).ok_or_else(invalid)?;
    let crate::mir::Terminator::Call {
        args,
        meanings: witnesses,
        dest,
        ..
    } = &body.blocks.get(site.1).ok_or_else(invalid)?.terminator
    else {
        return Err(invalid());
    };
    let result = &body.locals.get(*dest).ok_or_else(invalid)?.ty;
    work.pay(u64::try_from(metadata.calls.len()).unwrap_or(u64::MAX))?;
    let parameters = metadata
        .calls
        .iter()
        .find(|call| call.block == site.1)
        .ok_or_else(|| {
            crate::value::Reason::Host(
                "missing invocation formal shapes".into(),
            )
        })?;
    let instantiation = parameters
        .instantiation
        .as_ref()
        .map(|record| {
            project_record(record, &program.tables.borrow(), work, project)
        })
        .transpose()?;
    let parameters = &parameters.parameters;
    let mut types = Forest::default();
    work.nodes(1)?;
    work.edges(work.sum(work.sum(parameters.0.len(), 1)?, witnesses.len())?)?;
    for ty in &parameters.0 {
        let mut copied = project(ty)?;
        types.0.append(&mut copied.0);
    }
    let arity = types.0.len();
    if arity != args.len() {
        return Err(invalid());
    }
    for ty in core::iter::once(result).chain(witnesses) {
        let mut copied = project(ty)?;
        types.0.append(&mut copied.0);
    }
    let mut shape = InvocationShape {
        types,
        arity,
        instantiation,
    };
    if witnesses.is_empty() {
        lowered_witnesses(program, site, &mut shape, work, project)?;
    }
    Ok(shape)
}

/// Append the selected source use's lowered witnesses to `shape`, when the
/// call site lowered none of its own.
fn lowered_witnesses(
    program: &crate::mir::Program,
    site: (usize, usize),
    shape: &mut InvocationShape,
    work: &super::resource::Work,
    project: &mut impl FnMut(&Type) -> Result<Forest, crate::value::Reason>,
) -> Result<(), crate::value::Reason> {
    let invalid = || crate::value::Reason::Host("invalid call context".into());
    let Some(requirements) = &program.host_contracts else {
        return Ok(());
    };
    let body = program.bodies.get(site.0).ok_or_else(invalid)?;
    let tables = program.tables.borrow();
    let selected = selected_call_use(requirements, site, work)?;
    if let Some((selected, bindings, adapter)) = selected {
        let usage = requirements.uses().get(selected).ok_or_else(|| {
            crate::value::Reason::Host("invalid invocation source use".into())
        })?;
        let pattern = if let Some((dispatch, row)) = adapter {
            let row = tables
                .dispatch
                .get(dispatch)
                .and_then(|member| member.rows.get(row))
                .ok_or_else(invalid)?;
            if let crate::ir::Implementation::Declared(declaration) = row.target
            {
                if !matches!(&body.blocks[site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(actual)|crate::mir::Callee::Native(actual),..} if *actual==declaration)
                {
                    return Err(invalid());
                }
                Some(project(&row.ty)?)
            } else {
                None
            }
        } else {
            None
        };
        let actual = pattern
            .as_ref()
            .map(|_| shape.callable(work, &tables))
            .transpose()?;
        let mut inferred = alloc::vec::Vec::new();
        if let (Some(pattern), Some(actual)) = (&pattern, &actual) {
            if !super::resource::matches(
                &pattern.0[0],
                &actual.0[0],
                &mut inferred,
                work,
            )? {
                return Err(invalid());
            }
        }
        work.edges(usage.lowered_meanings.len())?;
        for ty in &usage.lowered_meanings {
            let bound =
                Forest(alloc::vec![super::resource::substitute_bindings(
                    ty, bindings, &tables, work
                )?]);
            let mut copied = project(&bound.0[0])?;
            if !inferred.is_empty() {
                copied = super::resource::materialize_borrowed(
                    &copied.0[0],
                    &inferred,
                    &tables,
                    work,
                )?;
            }
            shape.types.0.append(&mut copied.0);
        }
    }
    Ok(())
}

/// Project the original call terminator with the same machinery as the VM's
/// pending request; the supplied witnesses describe an entered body context.
pub fn call_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<InvocationShape, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid = || Reason::Host("invalid call context".into());
        let body = program.bodies.get(site.0).ok_or_else(invalid)?;
        let metadata = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        invocation_context(program, site, metadata, &work, &mut |ty| {
            project_context(ty, body, metadata, meanings, &tables, &work)
        })
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use super::natives::Callback as NativeCallback;

fn checked_native(
    program: &crate::mir::Program,
    declaration: usize,
    meter: &Rc<RunMeter>,
) -> Result<super::natives::Native, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        member: Some(declaration),
        ..Locator::default()
    };
    let native = super::Natives::checked_one(
        &program.tables.borrow(),
        declaration,
        &super::resource::Work::bounded(Rc::clone(meter)),
    );
    native.map_err(|error| match error {
        super::natives::CheckedNativeError::InvalidReference(_) => {
            RunError::InvalidReference { at }
        }
        super::natives::CheckedNativeError::Unknown(_) => {
            RunError::IncompatibleIntrinsic { declaration, at }
        }
        super::natives::CheckedNativeError::Work(()) => meter
            .exhausted()
            .map_or(RunError::InvalidContract { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            }),
    })
}

pub fn native_callback(
    program: &crate::mir::Program,
    declaration: usize,
    meter: &Rc<RunMeter>,
) -> Result<Option<NativeCallback>, crate::admission::RunError> {
    checked_native(program, declaration, meter)
        .map(super::natives::Native::callback)
}

pub fn native_default(
    program: &crate::mir::Program,
    declaration: usize,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    checked_native(program, declaration, meter)
        .map(|native| matches!(native, super::natives::Native::Default(_)))
}

/// The dispatch members a prelude native can hand values to, as the VM's
/// natives call them (`natives::Members` and its readers). The match is
/// exhaustive, so a new native must be classified before it is admitted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NativeMembers {
    /// Consults no member.
    None,
    /// Walks its parameters' values, entering written rows of these members.
    Walk(&'static [&'static str]),
    /// `len`, or `concat` of a receiver that is no sequence or text: one
    /// call of this member's row, selected by the receiver (the last
    /// parameter). `len` of an extent reads it directly.
    Member(WalkedMember),
    /// `sort`: orders its keys through `cmp`; the sort callback models it.
    Sort,
    /// `read`: enters the written `read` row of this type, if it has one.
    Read(Type),
    /// A member use the graph does not model.
    Unmodeled,
}

/// Whether `concat`'s receiver (spot 1) is text or a sequence by its type,
/// which `Native::Concat` joins without a member.
fn concat_extent(
    program: &crate::mir::Program,
    shape: &InvocationShape,
) -> bool {
    let tables = program.tables.borrow();
    match shape.parameters().get(1) {
        Some(Type::Array { .. }) => true,
        Some(Type::Meaning { index, .. }) => {
            tables.meanings.get(*index).is_some_and(|meaning| {
                Some(meaning.namespace) == tables.prelude_namespace
                    && matches!(meaning.label.as_str(), "String" | "Vec")
            })
        }
        _ => false,
    }
}

/// Classify a prelude native's member use (see [`NativeMembers`]). `read`
/// reads `T` of the call's `Result<T, ParseError>` as `Native::Read` does:
/// by the prelude for a number, text or collection, else by `T`'s row.
pub fn native_members(
    program: &crate::mir::Program,
    declaration: usize,
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
) -> Result<NativeMembers, crate::admission::RunError> {
    use super::natives::{Native as N, Of};
    Ok(match checked_native(program, declaration, meter)? {
        // walk.rs eq_step; order.rs Count (eq per item).
        N::Eq | N::Count => NativeMembers::Walk(&["eq"]),
        // walk.rs cmp_step.
        N::Cmp => NativeMembers::Walk(&["cmp"]),
        // walk.rs show_step.
        N::Show => NativeMembers::Walk(&["show"]),
        // pending.rs Sum: `add` per pair, `zero` of the result when empty.
        N::Sum => NativeMembers::Walk(&["add", "zero"]),
        // immediate.rs Len: `member_call(len)` off a non-extent.
        N::Len => NativeMembers::Member(WalkedMember::Len),
        // immediate.rs Concat: text or sequence pairs join directly; any
        // other receiver (spot 1) enters `member_call(concat)`.
        N::Concat if concat_extent(program, shape) => NativeMembers::None,
        N::Concat => NativeMembers::Member(WalkedMember::Concat),
        // order.rs Sort: `Walk::cmp` over the keys.
        N::Sort => NativeMembers::Sort,
        // immediate.rs Read: `written_read` when `T` is a program meaning.
        N::Read(_) => {
            let Type::Meaning { arguments, .. } = shape.result() else {
                return Ok(NativeMembers::Unmodeled);
            };
            match arguments.first() {
                None => NativeMembers::None,
                Some(target @ Type::Meaning { .. }) => {
                    match super::natives::of_type(
                        target,
                        &program.tables.borrow(),
                    ) {
                        Of::Other => NativeMembers::Read(
                            copy_type(target, meter)?.0.pop().ok_or_else(
                                || crate::admission::RunError::InvalidReference {
                                    at: crate::admission::Locator::default(),
                                },
                            )?,
                        ),
                        _ => NativeMembers::None,
                    }
                }
                // A parameter or session slot is a meaning only at run time.
                Some(_) => NativeMembers::Unmodeled,
            }
        }
        // immediate.rs: these arms never reach `member_call`, a `Walk` or
        // `written_read`. `Default` is the empty sequence, not `Walk::default`.
        N::Add
        | N::Sub
        | N::Mul
        | N::Div
        | N::Rem
        | N::Not
        | N::Literal(_)
        | N::Zero(_)
        | N::Default(_)
        | N::Round
        | N::Trunc
        | N::Floor
        | N::Ceil
        | N::Sqrt
        | N::Sin
        | N::Cos
        | N::Atan2
        | N::Hypot
        | N::Map
        | N::Pure(_)
        | N::Then
        | N::Empty
        | N::Or
        | N::Fold
        | N::Filter
        | N::First
        | N::Head
        | N::Take
        | N::Fault
        | N::Log
        | N::Sequence
        | N::To
        | N::Try
        | N::Bytes
        | N::Utf8
        | N::Lines
        | N::Words
        | N::Split
        | N::Join
        | N::Lower
        | N::Upper
        | N::Flatten
        | N::Collect
        | N::Drop
        | N::Last
        | N::Nth
        | N::Reverse
        | N::Enumerate
        | N::Zip
        | N::Contains
        | N::StartsWith
        | N::EndsWith
        | N::Replace => NativeMembers::None,
    })
}

/// What a MIR form runs besides its own computation, as the VM executes
/// it (`Machine::statement`, `Machine::assign`, `Machine::terminator`).
/// [`statement_code`] and [`terminator_code`] match every variant with no
/// wildcard, so a new form does not compile until it is classified here.
///
/// Any operand may also read a global no line stored yet, which runs its
/// body (`Machine::step_body`); the graph enters those through
/// `visit_global_entries`, for every form alike.
#[derive(Clone, Copy, Debug)]
pub enum SiteCode<'m> {
    /// Runs no program code.
    Nothing,
    /// A call: the graph's call arm traces it.
    Call,
    /// An `Eval` entry: tests the entry's predicate on the components its
    /// path reaches from `value` (`Machine::enter`). A `Function` entry
    /// only attaches guards; their tests run at the guarded calls.
    Entry {
        entry: usize,
        value: crate::mir::Operand,
    },
    /// A gate pattern or a checked conversion: tests `predicate` on
    /// `value` itself (`Machine::predicate_branch`, `Machine::convert`).
    Test {
        predicate: &'m ir::Predicate,
        value: crate::mir::Operand,
    },
    /// `Admit`: runs the callee's input guards for one supplied spot
    /// (`Machine::admitted_binding`) into the tuple local `dest`.
    Admit { dest: usize },
    /// Code the graph does not model.
    Unmodeled,
}

/// Classify a statement (see [`SiteCode`]).
#[must_use]
pub const fn statement_code(statement: &crate::mir::Statement) -> SiteCode<'_> {
    use crate::mir::{Rvalue, Statement};
    match statement {
        Statement::Assign(dest, rvalue) => match rvalue {
            Rvalue::Admit { .. } => SiteCode::Admit { dest: *dest },
            Rvalue::Convert {
                mode: ir::ConversionMode::Check | ir::ConversionMode::TryCheck,
                predicate,
                value,
            } => SiteCode::Test {
                predicate,
                value: *value,
            },
            // assign.rs `convert`: these modes adapt the value only.
            Rvalue::Convert {
                mode:
                    ir::ConversionMode::Direct
                    | ir::ConversionMode::Wrap
                    | ir::ConversionMode::Unwrap,
                ..
            }
            // Structural: a value built, read or validated (`fits`,
            // `resource`), a closure created with its guards attached but
            // not run, or a cast's row (casts.rs `cast`); a selected reader
            // or shower is a separate call before the cast.
            | Rvalue::Use(_)
            | Rvalue::Construct { .. }
            | Rvalue::Tuple(_)
            | Rvalue::Array(_)
            | Rvalue::Repeat { .. }
            | Rvalue::Field(..)
            | Rvalue::Length(_)
            | Rvalue::Closure { .. }
            | Rvalue::Wrap { .. }
            | Rvalue::Cast { .. }
            | Rvalue::Pack { .. } => SiteCode::Nothing,
            // assign.rs `native_rvalue`: compile emits none, and the
            // checked intrinsic set is selected from traced native calls
            // only, so the graph does not model it.
            Rvalue::Native { .. } => SiteCode::Unmodeled,
        },
        Statement::Enter { entry, value } => SiteCode::Entry {
            entry: *entry,
            value: *value,
        },
        // Paid nodes, a global written, the environment pushed or popped,
        // a line kept for the host.
        Statement::Charge(_)
        | Statement::Store { .. }
        | Statement::Push { .. }
        | Statement::Pop
        | Statement::Line(_) => SiteCode::Nothing,
    }
}

/// Classify a terminator (see [`SiteCode`]).
#[must_use]
pub const fn terminator_code(
    terminator: &crate::mir::Terminator,
) -> SiteCode<'_> {
    use crate::mir::Terminator;
    match terminator {
        Terminator::Test {
            predicate, value, ..
        } => SiteCode::Test {
            predicate,
            value: *value,
        },
        Terminator::Call { .. } => SiteCode::Call,
        // A branch or a return to the frame's continuation.
        Terminator::Goto(_)
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable => SiteCode::Nothing,
    }
}

pub fn native_callback_shape(
    program: &crate::mir::Program,
    shape: &InvocationShape,
    callback: NativeCallback,
    meter: &Rc<RunMeter>,
) -> Result<InvocationShape, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator::default();
    let callable = shape
        .parameters()
        .get(callback.parameter())
        .ok_or(RunError::InvalidContract { at })?;
    InvocationShape::from_callable(
        callable,
        callback.arity(),
        &program.tables.borrow(),
        &super::resource::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| {
        meter
            .exhausted()
            .map_or(RunError::InvalidContract { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use crate::value::structural::DefaultLeaf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultLeafEvidence {
    pub(crate) leaf: DefaultLeaf,
    pub(crate) selected: Option<(usize, usize)>,
    pub(crate) intrinsic: Option<usize>,
}

fn selected_row_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    selected: (usize, usize),
    target: Option<&crate::admission::producer::Catalog>,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::value::Reason> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    work.nodes(3)?;
    let scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admission::Locator {
            body: Some(site.0),
            block: Some(site.1),
            member: Some(selected.0),
            ..crate::admission::Locator::default()
        },
        pending: alloc::vec::Vec::new(),
        seen: alloc::vec::Vec::new(),
        constants: alloc::vec::Vec::new(),
        generations: target.map(|target| GenerationReferences {
            origins: ReferenceOrigins::Uniform(target),
            target,
        }),
        stale: core::cell::Cell::new(false),
    };
    let tables = program.tables.borrow();
    scan.check(site.0, Space::Dispatch, selected.0)?;
    scan.row(site.0, selected.0, selected.1)?;
    let row = tables
        .dispatch
        .get(selected.0)
        .and_then(|member| member.rows.get(selected.1))
        .ok_or_else(References::invalid)?;
    scan.ty(site.0, &row.receiver, &tables)?;
    scan.ty(site.0, &row.ty, &tables)?;
    if let Some(argument) = &row.argument {
        scan.ty(site.0, argument, &tables)?;
    }
    if let Some(entry) = row.input_contract {
        scan.check(site.0, Space::Entry, entry)?;
        let entry =
            tables.entries.get(entry).ok_or_else(References::invalid)?;
        scan.predicate(site.0, &entry.predicate, &tables)?;
    }
    match &row.target {
        ir::Implementation::Definition { index, meanings } => {
            scan.check(site.0, Space::Definition, *index)?;
            if tables.definitions.get(*index).is_none() {
                return Err(References::invalid());
            }
            for ty in meanings {
                work.proof(1)?;
                scan.ty(site.0, ty, &tables)?;
            }
        }
        ir::Implementation::Declared(index) => {
            scan.check(site.0, Space::Declaration, *index)?;
            if tables.declarations.get(*index).is_none() {
                return Err(References::invalid());
            }
        }
        ir::Implementation::Derived { ty, .. } => {
            scan.ty(site.0, ty, &tables)?;
        }
        ir::Implementation::Field(_) => (),
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultPartKind {
    Leaf(DefaultLeaf),
    Tuple,
    Array(usize),
    Record { meaning: usize, constructor: usize },
    Written,
    Pending,
}

pub struct DefaultPartPlan {
    pub(crate) kind: DefaultPartKind,
    pub(crate) selected: Option<(usize, crate::compile::dispatch::Selected)>,
    pub(crate) intrinsic: Option<usize>,
    pub(crate) parts: Forest,
}

#[expect(
    clippy::too_many_lines,
    reason = "one selection: the written-row route and the structural fallback share the selected row and intrinsic, and each early return reports both"
)]
pub fn default_part_plan(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    ty: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultPartPlan>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    if let Some(prepared) = prepared {
        if !core::ptr::eq(program, prepared.program())
            || !Rc::ptr_eq(&program.tables, &prepared.code.0.catalog.tables)
        {
            return Err(RunError::InvalidReference { at });
        }
    }
    let target = prepared.map(|prepared| prepared.code.0.catalog.as_ref());
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut native_failure = None;
    let result = (|| {
        let invalid =
            || crate::value::Reason::Host("invalid default leaf source".into());
        let tables = program.tables.borrow();
        let mut selected = None;
        let mut intrinsic = None;
        if let Type::Meaning { index, .. } = ty {
            let meaning = tables.meanings.get(*index).ok_or_else(invalid)?;
            let member = super::natives::default_member(&tables, &work)?;
            if let Some((member, selection)) =
                super::defaults::selection(&tables, prelude, member, ty, &work)?
            {
                let row = tables
                    .dispatch
                    .get(member)
                    .and_then(|member| member.rows.get(selection.row))
                    .ok_or_else(invalid)?;
                selected_row_references(
                    program,
                    shapes,
                    site,
                    (member, selection.row),
                    target,
                    meter,
                )?;
                let projected = super::resource::materialize(
                    &row.ty,
                    &[],
                    &[],
                    &tables,
                    &work,
                    &mut Ok,
                )?;
                work.allocation(
                    1,
                    selection.bindings.len(),
                    selection.bindings.len(),
                )?;
                let mut bindings = selection
                    .bindings
                    .iter()
                    .map(|(parameter, ty)| (*parameter, ty))
                    .collect();
                if !super::resource::matches(
                    &projected.0[0],
                    ty,
                    &mut bindings,
                    &work,
                )? {
                    return Err(invalid());
                }
                let route =
                    super::pending::supplied_route(&row.target, |op| {
                        let declaration =
                            tables.declarations.get(op).ok_or_else(invalid)?;
                        if Some(declaration.namespace)
                            != tables.prelude_namespace
                        {
                            return Ok(false);
                        }
                        match checked_native(program, op, meter) {
                            Ok(_) => {
                                intrinsic = Some(op);
                                Ok(true)
                            }
                            Err(error) => {
                                native_failure = Some(error);
                                Err(invalid())
                            }
                        }
                    })?;
                selected = Some((member, selection));
                if route != super::pending::SuppliedRoute::Structural {
                    return Ok(Some(DefaultPartPlan {
                        kind: DefaultPartKind::Written,
                        selected,
                        intrinsic,
                        parts: Forest::default(),
                    }));
                }
            }
            // The VM rejects intrinsic single-constructor resource defaults;
            // structural::default alone is not that admission prerequisite.
            if meaning.resource {
                return Ok(Some(DefaultPartPlan {
                    kind: DefaultPartKind::Pending,
                    selected,
                    intrinsic,
                    parts: Forest::default(),
                }));
            }
        }
        let (kind, parts) = if let Some(leaf) =
            crate::value::structural::default_leaf(ty, &tables, prelude)
        {
            if let DefaultLeaf::Record {
                meaning,
                constructor,
            } = leaf
            {
                let Type::Meaning { index, arguments } = ty else {
                    return Err(invalid());
                };
                if *index != meaning {
                    return Err(invalid());
                }
                let _fields = record_field_types(
                    &tables,
                    meaning,
                    arguments,
                    constructor,
                    0,
                    &work,
                )?;
            }
            (DefaultPartKind::Leaf(leaf), Forest::default())
        } else {
            work.nodes(1)?;
            match ty {
                Type::Tuple(parts) => (
                    DefaultPartKind::Tuple,
                    super::defaults::parts(
                        parts.iter(),
                        &[],
                        &[],
                        &tables,
                        &work,
                    )?,
                ),
                Type::Array { element, length } => {
                    let Type::Number(number) = &**length else {
                        return Ok(Some(DefaultPartPlan {
                            kind: DefaultPartKind::Pending,
                            selected,
                            intrinsic,
                            parts: Forest::default(),
                        }));
                    };
                    work.proof(
                        u64::try_from(number.bit_length().div_ceil(64))
                            .map_err(|_| work.overflow())?,
                    )?;
                    let length = super::defaults::array_length(length)
                        .ok_or_else(invalid)?;
                    (
                        DefaultPartKind::Array(length),
                        super::defaults::parts(
                            core::iter::once(element.as_ref()),
                            &[],
                            &[],
                            &tables,
                            &work,
                        )?,
                    )
                }
                Type::Meaning { index, arguments } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    let [constructor] = meaning.constructors.as_slice() else {
                        return Ok(Some(DefaultPartPlan {
                            kind: DefaultPartKind::Pending,
                            selected,
                            intrinsic,
                            parts: Forest::default(),
                        }));
                    };
                    (
                        DefaultPartKind::Record {
                            meaning: *index,
                            constructor: 0,
                        },
                        super::defaults::parts(
                            constructor.fields.iter().map(|field| &field.ty),
                            &meaning.parameters,
                            arguments,
                            &tables,
                            &work,
                        )?,
                    )
                }
                _ => return Ok(None),
            }
        };
        Ok(Some(DefaultPartPlan {
            kind,
            selected,
            intrinsic,
            parts,
        }))
    })();
    let plan = result.map_err(|_: crate::value::Reason| {
        native_failure.unwrap_or_else(|| {
            meter
                .exhausted()
                .map_or(RunError::InvalidInputReference { at }, |bound| {
                    RunError::LimitExceeded { bound, at }
                })
        })
    })?;
    if let (Some(plan), Some(prepared)) = (&plan, prepared) {
        if let Some(declaration) = plan.intrinsic {
            prepared.target_catalog().prove_intrinsic(
                declaration,
                prepared.intrinsics(),
                meter,
                at,
            )?;
        }
    }
    Ok(plan)
}

#[cfg(test)]
fn classify_default_leaf(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    ty: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultLeafEvidence>, crate::admission::RunError> {
    let Some(plan) =
        default_part_plan(program, shapes, site, ty, prelude, meter, prepared)?
    else {
        return Ok(None);
    };
    Ok(if let DefaultPartKind::Leaf(leaf) = plan.kind {
        Some(DefaultLeafEvidence {
            leaf,
            selected: plan
                .selected
                .as_ref()
                .map(|(member, row)| (*member, row.row)),
            intrinsic: plan.intrinsic,
        })
    } else {
        None
    })
}

pub fn default_output_type(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    meanings: &[Type],
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    if prepared
        .is_some_and(|prepared| !core::ptr::eq(program, prepared.program()))
    {
        return Err(RunError::InvalidReference { at });
    }
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let actual = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid derived default source".into())
        };
        let body = program.bodies.get(site.0).ok_or_else(invalid)?;
        let metadata = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let Some(crate::mir::Terminator::Call {
            callee:
                crate::mir::Callee::Derived {
                    kind: ir::Derived::Default,
                    ty,
                },
            args,
            ..
        }) = body.blocks.get(site.1).map(|block| &block.terminator)
        else {
            return Err(invalid());
        };
        if !args.is_empty() || !shape.parameters().is_empty() {
            return Err(invalid());
        }
        let tables = program.tables.borrow();
        let actual =
            project_context(ty, body, metadata, meanings, &tables, &work)?;
        if !super::resource::equal_current(&actual.0[0], shape.result(), &work)?
        {
            return Err(invalid());
        }
        Ok(actual)
    })()
    .map_err(|_: crate::value::Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })?;
    Ok(actual)
}

#[cfg(test)]
pub fn default_leaf_output(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    caller: ((usize, usize), &[Type]),
    shape: &InvocationShape,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultLeafEvidence>, crate::admission::RunError> {
    let (site, meanings) = caller;
    let actual = default_output_type(
        program, shapes, site, meanings, shape, meter, prepared,
    )?;
    classify_default_leaf(
        program,
        shapes,
        site,
        &actual.0[0],
        prelude,
        meter,
        prepared,
    )
}

pub enum DefaultTarget {
    Definition {
        body: usize,
        meanings: Forest,
        invocation: InvocationShape,
    },
    Declared {
        declaration: usize,
        invocation: InvocationShape,
    },
    Global {
        definition: usize,
        context: Option<(usize, Forest)>,
        invocation: InvocationShape,
    },
    Function {
        body: usize,
        meanings: Forest,
        invocation: InvocationShape,
    },
}

pub fn default_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    selected: &(usize, crate::compile::dispatch::Selected),
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultTarget>, crate::admission::RunError> {
    row_target(program, shapes, selected, 0, result, meter)
}

/// The target a selected written row runs with `arity` supplied arguments,
/// as `supplied_target` invokes it.
#[expect(
    clippy::too_many_lines,
    reason = "one match over the selected row's implementation kinds"
)]
fn row_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    selected: &(usize, crate::compile::dispatch::Selected),
    arity: usize,
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultTarget>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let target = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid selected default target".into())
        };
        let tables = program.tables.borrow();
        let (member, selection) = selected;
        let row = tables
            .dispatch
            .get(*member)
            .and_then(|member| member.rows.get(selection.row))
            .ok_or_else(invalid)?;
        match &row.target {
            ir::Implementation::Definition { index, meanings } => {
                let definition_index = *index;
                let invocation = InvocationShape::row(
                    (*member, selection.row),
                    (row, &selection.bindings),
                    arity,
                    Some(result),
                    true,
                    &tables,
                    &work,
                )?
                .ok_or_else(invalid)?;
                let direct = program.definitions.get(*index).copied().flatten();
                let Some(body) = direct
                    .or_else(|| program.globals.get(*index).copied().flatten())
                else {
                    return Ok(Some(DefaultTarget::Global {
                        definition: definition_index,
                        context: None,
                        invocation,
                    }));
                };
                let definition =
                    program.bodies.get(body).ok_or_else(invalid)?;
                let metadata = shapes
                    .get(body)
                    .and_then(Option::as_ref)
                    .ok_or_else(invalid)?;
                if definition.captures != 0
                    || meanings.len() != definition.hidden.len()
                {
                    return Err(invalid());
                }
                work.allocation(
                    1,
                    work.sum(meanings.len(), metadata.parameters.len())?,
                    meanings.len(),
                )?;
                let mut projected = Forest::default();
                for ty in meanings {
                    projected.0.push(super::resource::substitute_bindings(
                        ty,
                        &selection.bindings,
                        &tables,
                        &work,
                    )?);
                }
                for parameter in &metadata.parameters {
                    work.nodes(1)?;
                    projected.0.push(Type::Parameter(*parameter));
                }
                drop(tables);
                let projected = supplied_context(
                    program,
                    shapes,
                    body,
                    &projected.0,
                    0,
                    &invocation,
                    meter,
                )
                .map_err(|_| invalid())?;
                Ok(Some(if direct.is_none() {
                    DefaultTarget::Global {
                        definition: definition_index,
                        context: Some((body, projected)),
                        invocation,
                    }
                } else if definition.arity == 0 {
                    DefaultTarget::Definition {
                        body,
                        meanings: projected,
                        invocation,
                    }
                } else if arity != 0 && definition.arity != arity {
                    return Ok(None);
                } else {
                    DefaultTarget::Function {
                        body,
                        meanings: projected,
                        invocation,
                    }
                }))
            }
            ir::Implementation::Declared(declaration) => {
                let mut actual = super::resource::materialize(
                    result,
                    &[],
                    &[],
                    &tables,
                    &work,
                    &mut Ok,
                )?;
                let invocation = InvocationShape::selected(
                    row,
                    &selection.bindings,
                    0,
                    actual.0.pop().ok_or_else(invalid)?,
                    &tables,
                    &work,
                )?;
                Ok(Some(DefaultTarget::Declared {
                    declaration: *declaration,
                    invocation,
                }))
            }
            _ => Ok(None),
        }
    })();
    target.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            Into::into,
        )
    })
}

pub fn native_default_output(
    program: &crate::mir::Program,
    site: (usize, usize),
    shape: &InvocationShape,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultLeafEvidence>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    meter.work(1)?;
    let Some(crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Native(declaration),
        args,
        ..
    }) = program
        .bodies
        .get(site.0)
        .and_then(|body| body.blocks.get(site.1))
        .map(|block| &block.terminator)
    else {
        return Err(RunError::InvalidReference { at });
    };
    if !native_default(program, *declaration, meter)? {
        return Ok(None);
    }
    if !args.is_empty()
        || !shape.parameters().is_empty()
        || !matches!(shape.result(), Type::Meaning {index, arguments}
            if [prelude.vec, prelude.deque].contains(&Some(*index)) && arguments.len() == 1)
    {
        return Err(RunError::IncompatibleIntrinsic {
            declaration: *declaration,
            at,
        });
    }
    // Literal Native calls retain their original catalog correspondence obligation.
    Ok(Some(DefaultLeafEvidence {
        leaf: DefaultLeaf::Sequence,
        selected: None,
        intrinsic: None,
    }))
}

pub fn pending_shape(
    machine: &super::Machine,
) -> Option<(&[Type], &Type, &[Type])> {
    let shape = machine.waiting.as_ref()?.shape.as_ref()?;
    Some((shape.parameters(), shape.result(), shape.witnesses()))
}

/// Isolate reply root collection from the frozen domain in refusal tests.
#[cfg(test)]
pub fn replace_pending_result(
    machine: &mut super::Machine,
    result: Type,
) -> Type {
    let shape = machine.waiting.as_mut().unwrap().shape.as_mut().unwrap();
    core::mem::replace(&mut shape.types.0[shape.arity], result)
}

/// Live slots describe a new body's entry only between runs.
pub const fn idle(machine: &super::Machine) -> bool {
    machine.stage.is_none()
}

/// A snapshot never captures a continuation or unconsumed stepping state.
pub fn transfer_idle(machine: &super::Machine) -> bool {
    machine.stage.is_none()
        && machine.frames.is_empty()
        && machine.waiting.is_none()
        && machine.environment.is_empty()
        && machine.input.is_none()
        && machine.stops.is_empty()
}

pub struct TransferState {
    pub(crate) program: Rc<crate::mir::Program>,
    pub(crate) shapes:
        alloc::vec::Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    pub(crate) globals:
        alloc::vec::Vec<crate::admission::transfer::source::Global>,
    pub(crate) initialized: alloc::vec::Vec<bool>,
}

/// Borrow only a quiescent checked owner. No active environment, input, frames,
/// owed request or stepping state is part of the returned private copy.
pub fn transfer_state(
    machine: &super::Machine,
    coverage: &crate::admission::transfer::source::Coverage,
    meter: &mut crate::admission::transfer::Meter,
) -> Result<TransferState, crate::admission::TransferError> {
    use crate::admission::{transfer::source::Global, RunError};
    if !transfer_idle(machine) {
        return Err(RunError::RunPaused.into());
    }
    let program = machine.program.as_ref().ok_or(RunError::InvalidCall)?;
    let tables = program.tables.borrow();
    let definitions = tables.definitions.len();
    if coverage.globals.len() != definitions
        || coverage.modules.len() != tables.modules.len()
        || coverage.bodies.len() != program.bodies.len()
        || coverage.constants.len() != program.constants.len()
    {
        return Err(crate::admission::TransferError::InvalidPacket {
            at: crate::admission::Locator::default(),
        });
    }
    meter.edges(1)?;
    let mut shapes = alloc::vec::Vec::new();
    meter.grow(&mut shapes, machine.admission_shapes.len())?;
    for shape in &machine.admission_shapes {
        meter.edges(1)?;
        shapes.push(shape.as_ref().map(Rc::clone));
    }
    let mut globals = alloc::vec::Vec::new();
    meter.grow(&mut globals, coverage.globals.len())?;
    for (index, covered) in coverage.globals.iter().enumerate() {
        meter.work(1)?;
        globals.push(if *covered {
            machine
                .globals
                .get(index)
                .and_then(Option::as_ref)
                .map_or(Global::Unset, |value| Global::Completed(value.clone()))
        } else {
            Global::Unavailable
        });
    }
    let mut initialized = alloc::vec::Vec::new();
    meter.grow(&mut initialized, tables.modules.len())?;
    for index in 0..tables.modules.len() {
        meter.work(1)?;
        initialized
            .push(machine.initialized.get(index).copied().unwrap_or(false));
    }
    Ok(TransferState {
        program: Rc::clone(program),
        shapes,
        globals,
        initialized,
    })
}

/// Stage a private decoded environment in a fresh, unpublished VM. This grants
/// no native table, host binding, continuation or permission to run main.
pub fn transfer_install(
    machine: &mut super::Machine,
    run: &crate::admission::transfer::source::Run,
    meter: &mut crate::admission::transfer::Meter,
) -> Result<(), crate::admission::TransferError> {
    use crate::admission::transfer::source::Global;
    let mut globals = alloc::vec::Vec::new();
    meter.grow(&mut globals, run.globals.len())?;
    for state in &run.globals {
        meter.edges(1)?;
        globals.push(match state {
            Global::Completed(value) => Some(value.clone()),
            Global::Unavailable | Global::Unset => None,
        });
    }
    let mut shapes = alloc::vec::Vec::new();
    meter.grow(&mut shapes, run.shapes.len())?;
    for shape in &run.shapes {
        meter.edges(1)?;
        shapes.push(shape.as_ref().map(Rc::clone));
    }
    let initialized = meter.scalars(&run.initialized)?;
    meter.edges(1)?;
    machine.program = Some(Rc::clone(&run.program));
    machine.globals = globals;
    machine.initialized = initialized;
    machine.admission_shapes = shapes;
    Ok(())
}

pub fn transfer_global(
    machine: &super::Machine,
    index: usize,
) -> Option<&crate::value::Value> {
    machine.globals.get(index).and_then(Option::as_ref)
}

/// An unset read needs its existing lazy initializer or the still-pending
/// module body that stores it. A write alone does not require initialization.
/// The compiler emits module bindings as Store statements in that init body.
pub fn transfer_pending_initializers(
    machine: &super::Machine,
    sites: &[(usize, usize)],
    meter: &mut crate::admission::transfer::Meter,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::TransferError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidReference {
        at: Locator::default(),
    };
    let program = machine.program.as_ref().ok_or_else(invalid)?;
    let mut reads = alloc::vec::Vec::new();
    let definitions = program.tables.borrow().definitions.len();
    meter.grow(&mut reads, definitions)?;
    meter.work(definitions)?;
    reads.resize(definitions, false);
    for (body, block) in sites {
        meter.work(1)?;
        let block = program
            .bodies
            .get(*body)
            .and_then(|body| body.blocks.get(*block))
            .ok_or_else(invalid)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                if let crate::mir::Operand::Global(index) = operand {
                    *reads.get_mut(*index).ok_or_else(invalid)? = machine
                        .globals
                        .get(*index)
                        .and_then(Option::as_ref)
                        .is_none();
                }
                Ok::<_, crate::admission::TransferError>(None)
            })();
            result.map_err(|error| {
                failure = Some(error);
                crate::value::Reason::Budget
            })
        };
        let result = (|| {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| failure.unwrap_or_else(|| invalid().into()))?;
    }
    // Lazy bodies are already followed by program_generation_references.
    for (definition, needed) in reads.iter_mut().enumerate() {
        meter.work(1)?;
        if program.globals.get(definition).is_some_and(Option::is_some) {
            *needed = false;
        }
    }
    let mut selected = alloc::vec::Vec::new();
    for (module, body) in &program.inits {
        meter.work(1)?;
        if machine.initialized.get(*module).copied().unwrap_or(false) {
            continue;
        }
        let mut needed = false;
        let init = program.bodies.get(*body).ok_or_else(invalid)?;
        for block in &init.blocks {
            meter.work(1)?;
            for statement in &block.statements {
                meter.work(1)?;
                if let crate::mir::Statement::Store { definition, .. } =
                    statement
                {
                    if *reads.get(*definition).ok_or_else(invalid)? {
                        needed = true;
                    }
                }
            }
        }
        if needed {
            meter.grow(&mut selected, 1)?;
            selected.push((*module, *body));
            for block in &init.blocks {
                meter.work(1)?;
                for statement in &block.statements {
                    meter.work(1)?;
                    if let crate::mir::Statement::Store { definition, .. } =
                        statement
                    {
                        reads[*definition] = false;
                    }
                }
            }
        }
    }
    for needed in reads {
        meter.work(1)?;
        if needed {
            return Err(invalid().into());
        }
    }
    Ok(selected)
}

#[cfg(test)]
mod transfer_initializer_tests {
    use super::*;
    use crate::admission::{
        transfer::Meter, Executable, Limits, ProducerLimits, RunError,
        TransferError, TransferLimits,
    };

    #[test]
    fn transfer_selects_only_pending_initializers_needed_by_unset_reads() {
        let code = Executable::check_source(
            "use state\nf: () -> Integer = _ => state.a\nf",
            crate::decl::Declarations::new(),
            alloc::vec![(
                "state".into(),
                "pub a = 7\npub unrelated = 9".into()
            )],
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let program = Rc::new(code.0.program.clone());
        let tables = program.tables.borrow();
        let a = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "a")
            .unwrap();
        let f = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "f")
            .unwrap();
        let body = program.definitions[f].unwrap();
        let sites = program.bodies[body]
            .blocks
            .iter()
            .enumerate()
            .map(|(block, _)| (body, block))
            .collect::<alloc::vec::Vec<_>>();
        let module = tables
            .modules
            .iter()
            .position(|module| module.label == "state")
            .unwrap();
        let init = program
            .inits
            .iter()
            .find(|(index, _)| *index == module)
            .unwrap()
            .1;
        assert!(
            program.globals[a].is_none(),
            "module store is the initializer"
        );
        let mut machine = super::super::Machine::new(None);
        machine.globals.resize(tables.definitions.len(), None);
        machine.initialized.resize(tables.modules.len(), false);
        drop(tables);
        machine.program = Some(Rc::clone(&program));
        let mut meter = Meter::new(TransferLimits::default()).unwrap();
        assert_eq!(
            transfer_pending_initializers(&machine, &sites, &mut meter)
                .unwrap(),
            [(module, init)]
        );
        machine.globals[a] = Some(crate::value::Value::Int(7));
        assert!(
            transfer_pending_initializers(&machine, &sites, &mut meter)
                .unwrap()
                .is_empty(),
            "completed value does not replay module effects"
        );
        machine.globals[a] = None;
        machine.initialized[module] = true;
        assert!(
            matches!(
                transfer_pending_initializers(&machine, &sites, &mut meter),
                Err(TransferError::Run(RunError::InvalidReference { .. }))
            ),
            "a completed module cannot invent an absent value"
        );
        machine.initialized[module] = false;
        let stores = program.bodies[init]
            .blocks
            .iter()
            .enumerate()
            .map(|(block, _)| (init, block))
            .collect::<alloc::vec::Vec<_>>();
        assert!(
            transfer_pending_initializers(&machine, &stores, &mut meter)
                .unwrap()
                .is_empty(),
            "a write alone never requests initialization"
        );
    }
}

pub fn transfer_shapes(
    machine: &super::Machine,
) -> &[Option<Rc<crate::compile::admission::BodyShape>>] {
    &machine.admission_shapes
}

pub fn transfer_check_coverage(
    program: &crate::mir::Program,
    sites: &[(usize, usize)],
    coverage: &crate::admission::transfer::source::Coverage,
    meter: &RunMeter,
) -> Result<(), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    for (body, block) in sites {
        let at = Locator {
            body: Some(*body),
            block: Some(*block),
            ..Locator::default()
        };
        let invalid = || RunError::InvalidReference { at };
        meter.work(1)?;
        if coverage.bodies.get(*body) != Some(&true) {
            return Err(invalid());
        }
        let block = program
            .bodies
            .get(*body)
            .and_then(|body| body.blocks.get(*block))
            .ok_or_else(invalid)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                let present = match operand {
                    crate::mir::Operand::Const(index) => {
                        coverage.constants.get(*index) == Some(&true)
                    }
                    crate::mir::Operand::Global(index) => {
                        coverage.globals.get(*index) == Some(&true)
                    }
                    _ => true,
                };
                if present {
                    Ok(())
                } else {
                    Err(invalid())
                }
            })();
            match result {
                Ok(()) => Ok(None),
                Err(error) => {
                    failure = Some(error);
                    Err(crate::value::Reason::Budget)
                }
            }
        };
        let result = (|| {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| failure.unwrap_or_else(invalid))?;
        for statement in &block.statements {
            meter.work(1)?;
            if let crate::mir::Statement::Store { definition, .. } = statement {
                if coverage.globals.get(*definition) != Some(&true) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

/// Project data requirements from the same validated body/block references
/// used by the checked graph. Store destinations count as requirements too.
pub fn transfer_dependencies(
    program: &crate::mir::Program,
    sites: &[(usize, usize)],
    meter: &mut crate::admission::transfer::Meter,
) -> Result<
    crate::admission::transfer::source::Coverage,
    crate::admission::TransferError,
> {
    use crate::admission::transfer::source::Coverage;
    let invalid = || crate::admission::TransferError::InvalidPacket {
        at: crate::admission::Locator::default(),
    };
    let tables = program.tables.borrow();
    let mut flags = |length| {
        let mut flags = alloc::vec::Vec::new();
        meter.grow(&mut flags, length)?;
        flags.resize(length, false);
        Ok::<_, crate::admission::TransferError>(flags)
    };
    let mut coverage = Coverage {
        bodies: flags(program.bodies.len())?,
        constants: flags(program.constants.len())?,
        globals: flags(tables.definitions.len())?,
        modules: flags(tables.modules.len())?,
    };
    drop(tables);
    for (body, block) in sites {
        meter.work(1)?;
        *coverage.bodies.get_mut(*body).ok_or_else(invalid)? = true;
        let block = program
            .bodies
            .get(*body)
            .and_then(|body| body.blocks.get(*block))
            .ok_or_else(invalid)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                match operand {
                    crate::mir::Operand::Const(index) => {
                        *coverage
                            .constants
                            .get_mut(*index)
                            .ok_or_else(invalid)? = true;
                    }
                    crate::mir::Operand::Global(index) => {
                        *coverage
                            .globals
                            .get_mut(*index)
                            .ok_or_else(invalid)? = true;
                    }
                    _ => (),
                }
                Ok::<_, crate::admission::TransferError>(())
            })();
            match result {
                Ok(()) => Ok(None),
                Err(error) => {
                    failure = Some(error);
                    Err(crate::value::Reason::Budget)
                }
            }
        };
        let result = (|| {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| failure.take().unwrap_or_else(invalid))?;
        for statement in &block.statements {
            meter.work(1)?;
            if let crate::mir::Statement::Store { definition, .. } = statement {
                *coverage.globals.get_mut(*definition).ok_or_else(invalid)? =
                    true;
            }
        }
    }
    for (module, body) in &program.inits {
        meter.work(1)?;
        if coverage.bodies.get(*body) == Some(&true) {
            *coverage.modules.get_mut(*module).ok_or_else(invalid)? = true;
        }
    }
    Ok(coverage)
}

pub fn transfer_value_generations(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    value: &crate::value::Value,
    origin: &crate::admission::producer::Catalog,
    target: &crate::admission::producer::Catalog,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admission::Locator::default(),
        pending: alloc::vec::Vec::new(),
        seen: alloc::vec::Vec::new(),
        constants: alloc::vec::Vec::new(),
        generations: Some(GenerationReferences {
            origins: ReferenceOrigins::Uniform(origin),
            target,
        }),
        stale: core::cell::Cell::new(false),
    };
    visit_values(value, meter, |value| {
        let result = (|| {
            let tables = program.tables.borrow();
            scan.constant(0, value, &tables)?;
            if let crate::value::Value::Function(function) = value {
                let shape = shapes
                    .get(function.body)
                    .and_then(Option::as_ref)
                    .ok_or_else(References::invalid)?;
                scan.check(0, Space::Node, shape.source_node)?;
                for ty in &function.meanings {
                    scan.ty(0, ty, &tables)?;
                }
                for guard in &function.guards {
                    scan.check(0, Space::Entry, guard.entry)?;
                    scan.predicate(0, &guard.predicate, &tables)?;
                    for (_, meaning) in guard.witnesses.iter() {
                        scan.ty(0, meaning.as_type(), &tables)?;
                    }
                }
            }
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| {
            meter.exhausted().map_or_else(
                || {
                    if scan.stale.get() {
                        crate::admission::RunError::StaleContext { at: scan.at }
                    } else {
                        crate::admission::RunError::InvalidReference {
                            at: scan.at,
                        }
                    }
                },
                Into::into,
            )
        })
    })
}

/// Whether a Host reply is owed.
pub const fn waiting(machine: &super::Machine) -> bool {
    machine.waiting.is_some()
}

/// Whether legacy `next_stop` can proceed: a queued stop, or a stepped run
/// with no owed reply.
pub fn stop_ready(machine: &super::Machine) -> bool {
    !machine.stops.is_empty() || (machine.stepping && machine.waiting.is_none())
}

/// The owed call's original source site.
pub fn pending_site(machine: &super::Machine) -> Option<crate::token::Span> {
    machine.waiting.as_ref().map(|owed| owed.site.span)
}

/// Whether a deferred generic scalar transport fits the actual owed call: the
/// argument at `parameter` (or the result, for `None`) has a scalar
/// instantiated type and, for an argument, a scalar actual value.
pub fn pending_scalar(
    machine: &super::Machine,
    arguments: &[crate::value::Value],
    parameter: Option<usize>,
) -> bool {
    machine
        .waiting
        .as_ref()
        .and_then(|owed| owed.shape.as_ref())
        .is_some_and(|shape| {
            scalar_transport(
                machine,
                arguments,
                shape.parameters(),
                shape.result(),
                parameter,
            )
        })
}

/// Whether a deferred generic scalar transport fits a call of the
/// installed program with these instantiated `parameters` and `result`,
/// as [`pending_scalar`] checks the owed call.
pub fn scalar_transport(
    machine: &super::Machine,
    arguments: &[crate::value::Value],
    parameters: &[Type],
    result: &Type,
    parameter: Option<usize>,
) -> bool {
    use crate::value::Value;
    let Some((_, prelude)) = &machine.prelude else {
        return false;
    };
    let scalar = [
        prelude.bool,
        prelude.integer,
        prelude.f32,
        prelude.f64,
        prelude.string,
    ];
    let scalar_type = |ty: &Type| match ty {
        Type::Unit => true,
        Type::Meaning { index, arguments } => {
            arguments.is_empty() && scalar.contains(&Some(*index))
        }
        _ => false,
    };
    let Some(position) = parameter else {
        return scalar_type(result);
    };
    let value = match arguments.get(position) {
        Some(
            Value::Unit
            | Value::Int(_)
            | Value::Big(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Text(_),
        ) => true,
        Some(Value::Record(record)) => Some(record.meaning) == prelude.bool,
        _ => false,
    };
    value && parameters.get(position).is_none_or(scalar_type)
}

/// The result type of an external call site in `body`: its `dest` local's
/// type with the calling frame's `meanings` in place of the body's hidden
/// parameters, as the VM's frame substitutes it, paid on `meter`; `None`
/// for an index the program does not have.
pub fn external_site_result(
    program: &crate::mir::Program,
    (body, dest): (usize, usize),
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Option<Type>, crate::value::Reason> {
    let Some(body) = program.bodies.get(body) else {
        return Ok(None);
    };
    let Some(local) = body.locals.get(dest) else {
        return Ok(None);
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut copied = super::resource::materialize(
        &local.ty,
        &body.hidden,
        meanings,
        &program.tables.borrow(),
        &work,
        &mut Ok,
    )?;
    Ok(copied.0.pop())
}

/// The resource type at `path` of an external call's `result`, frozen
/// afresh under the installed run's pricing and paid on `meter`; no owed
/// VM call is read or charged.
pub fn external_projection(
    machine: &super::Machine,
    result: &Type,
    path: &[crate::value::resource::ResourceStep],
    meter: &Rc<RunMeter>,
) -> Result<
    crate::value::resource::ResourceType,
    crate::value::resource::ResourceError,
> {
    use crate::value::resource::ResourceError;
    let (Some(program), Some((_, prelude))) =
        (&machine.program, &machine.prelude)
    else {
        return Err(ResourceError::NoPendingCall);
    };
    meter.work(1).map_err(|_| ResourceError::Budget)?;
    let work = super::resource::Work::bounded(Rc::clone(meter))
        .with_pricing(machine.ordinary_resources);
    let expected = super::resource::Frozen::capture(
        result,
        &program.tables.borrow(),
        Rc::clone(prelude),
        &work,
    )
    .map_err(|_| {
        meter
            .exhausted()
            .map_or(ResourceError::NotResourceResult, |_| ResourceError::Budget)
    })?;
    if path.is_empty() {
        expected.direct()
    } else {
        expected.project(path, &work)
    }
}

/// Proof-only projection from the original owed expectation. Unlike the public
/// execution projection, refusal neither charges fuel nor marks waiting refused.
pub fn pending_projection(
    machine: &super::Machine,
    path: &[crate::value::resource::ResourceStep],
    meter: Rc<RunMeter>,
) -> Result<
    crate::value::resource::ResourceType,
    crate::value::resource::ResourceError,
> {
    use crate::value::resource::ResourceError;
    let owed = machine
        .waiting
        .as_ref()
        .ok_or(ResourceError::NoPendingCall)?;
    meter.work(1).map_err(|_| ResourceError::Budget)?;
    owed.expected
        .project(path, &super::resource::Work::bounded(meter))
}

/// Borrow the sole frozen result domain before any reply consumes waiting.
/// A false domain match remains distinct from invalid physical references.
pub fn pending_result_fits(
    machine: &super::Machine,
    value: &crate::value::Value,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let owed = machine.waiting.as_ref().ok_or(RunError::InvalidReply)?;
    let program = machine.program.as_ref().ok_or(RunError::InvalidReply)?;
    let at = Locator {
        span: owed.site.span,
        ..Locator::default()
    };
    meter.work(1)?;
    let result = owed.expected.fits(
        value,
        &program.tables.borrow(),
        &super::resource::Work::bounded(Rc::clone(meter)),
    );
    result.map_err(|_| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}

pub fn install_shapes(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    mapping: &[Option<usize>],
    shapes: &[Rc<crate::compile::admission::BodyShape>],
    meter: &RunMeter,
) -> Result<(), crate::admission::PrepareError> {
    if mapping.len() != shapes.len() {
        return Err(crate::admission::PrepareError::InvalidState);
    }
    meter.edges(program.bodies.len()).map_err(|bound| {
        crate::admission::PrepareError::LimitExceeded { bound }
    })?;
    meter
        .work(u64::try_from(mapping.len()).unwrap_or(u64::MAX))
        .map_err(|bound| crate::admission::PrepareError::LimitExceeded {
            bound,
        })?;
    machine
        .admission_shapes
        .resize_with(program.bodies.len(), || None);
    for (original, destination) in mapping.iter().enumerate() {
        if let Some(destination) = destination {
            machine.admission_shapes[*destination] =
                Some(Rc::clone(&shapes[original]));
        }
    }
    Ok(())
}

/// Project the checked suffix separately, leaving ordinary witness fuel unchanged.
pub(super) fn project_frame(
    machine: &super::Machine,
    frame: &super::BodyFrame,
    program: &crate::mir::Program,
    ty: &Type,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    use crate::value::Reason;
    let independent = work.independent();
    let work = &independent;
    let body = program
        .bodies
        .get(frame.body)
        .ok_or_else(|| Reason::Host("invalid checked body".into()))?;
    let shape = machine
        .admission_shapes
        .get(frame.body)
        .and_then(Option::as_ref)
        .ok_or_else(|| Reason::Host("missing checked body shape".into()))?;
    project_context(
        ty,
        body,
        shape,
        &frame.meanings,
        &program.tables.borrow(),
        work,
    )
}

/// Canonicalize only positions whose original type establishes number kind.
/// Standalone witnesses and contextual alternatives keep their original role.
fn normalize_projected(
    types: &mut Forest,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    let work = work.independent();
    work.allocation(1, types.0.len(), types.0.len())?;
    let mut pending = types
        .0
        .iter_mut()
        .map(|ty| (ty, false))
        .collect::<alloc::vec::Vec<_>>();
    while let Some((ty, number)) = pending.pop() {
        work.proof(1)?;
        if number {
            if matches!(ty, Type::Sum(_)) {
                work.allocation(1, 1, 1)?;
                let mut owned =
                    Forest(alloc::vec![core::mem::replace(ty, Type::Unit)]);
                normalize_number(&mut owned, &work)?;
                *ty = owned.0.pop().expect("normalized number");
            } else if !matches!(
                ty,
                Type::Number(_) | Type::Parameter(_) | Type::Session(_)
            ) {
                return Err(Reason::Host(
                    "invalid projected number kind".into(),
                ));
            }
            continue;
        }
        match ty {
            Type::Array { element, length } => {
                work.allocation(0, 2, 2)?;
                pending.push((element, false));
                pending.push((length, true));
            }
            Type::Function { parameter, result } => {
                work.allocation(0, 2, 2)?;
                pending.push((parameter, false));
                pending.push((result, false));
            }
            Type::Meaning { index, arguments } => {
                work.proof(1)?;
                let meaning = tables.meanings.get(*index).ok_or_else(|| {
                    Reason::Host("invalid projected meaning".into())
                })?;
                if meaning.parameter_kinds.len() != arguments.len()
                    || meaning.parameters.len() != arguments.len()
                {
                    return Err(Reason::Host(
                        "invalid projected number roles".into(),
                    ));
                }
                work.allocation(0, arguments.len(), arguments.len())?;
                for (part, is_type) in
                    arguments.iter_mut().zip(&meaning.parameter_kinds)
                {
                    pending.push((part, !is_type));
                }
            }
            Type::Tuple(parts)
            | Type::Packed(parts)
            | Type::All(parts)
            | Type::Sum(parts) => {
                work.allocation(0, parts.len(), parts.len())?;
                pending.extend(parts.iter_mut().map(|part| (part, false)));
            }
            Type::Not(inner) => {
                work.allocation(0, 1, 1)?;
                pending.push((inner, false));
            }
            _ => (),
        }
    }
    Ok(())
}

fn normalize_number(
    owned: &mut Forest,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    use crate::{
        types::{SourceTypes, Type as S, TypeWork},
        value::Reason,
    };
    work.allocation(2, 1, 1)?;
    let mut source = SourceTypes::default();
    while let Some(ty) = owned.0.last() {
        work.proof(1)?;
        match ty {
            Type::Sum(parts) => {
                work.allocation(0, parts.len(), parts.len())?;
            }
            Type::Number(_) => work.allocation(0, 1, 1)?,
            Type::Parameter(_) | Type::Session(_) => work.allocation(
                1,
                work.sum(core::mem::size_of::<usize>() * 2, 2)?,
                core::mem::size_of::<usize>() * 2 + 2,
            )?,
            _ => return Err(Reason::Host("invalid numeric expression".into())),
        }
        match owned.0.pop().expect("numeric term") {
            Type::Sum(parts) => owned.0.extend(parts),
            Type::Number(n) => source.0.push(S::Number(n)),
            Type::Parameter(id) => source.0.push(S::Rigid(alloc::format!(
                "p{id:0width$x}",
                width = core::mem::size_of::<usize>() * 2
            ))),
            Type::Session(id) => source.0.push(S::Rigid(alloc::format!(
                "s{id:0width$x}",
                width = core::mem::size_of::<usize>() * 2
            ))),
            _ => unreachable!("validated numeric term"),
        }
    }
    let mut charge = |nodes, edges, amount| {
        work.allocation(nodes, edges, usize::try_from(amount).map_err(|_| ())?)
            .map_err(|_| ())
    };
    let mut policy = if work.is_bounded() {
        TypeWork::bounded(&mut charge)
    } else {
        TypeWork::ordinary()
    };
    let mut result = crate::types::normalize_sum(source, &mut policy)
        .map_err(|_| work.overflow())?;
    let summed = matches!(result.0.first(), Some(S::Sum(_)));
    if summed {
        let S::Sum(parts) = result.0.pop().expect("sum") else {
            unreachable!()
        };
        result.0 = parts;
    }
    work.allocation(1, result.0.len(), result.0.len())?;
    while let Some(term) = result.0.last() {
        work.proof(1)?;
        if let S::Rigid(name) = term {
            work.proof(
                u64::try_from(name.len()).map_err(|_| work.overflow())?,
            )?;
        }
        let term = match result.0.pop().expect("canonical term") {
            S::Number(n) => Type::Number(n),
            S::Rigid(name) => {
                let id =
                    usize::from_str_radix(&name[1..], 16).map_err(|_| {
                        Reason::Host("invalid numeric identity".into())
                    })?;
                match name.as_bytes()[0] {
                    b'p' => Type::Parameter(id),
                    b's' => Type::Session(id),
                    _ => {
                        return Err(Reason::Host(
                            "invalid numeric identity".into(),
                        ))
                    }
                }
            }
            _ => {
                return Err(Reason::Host(
                    "invalid canonical numeric expression".into(),
                ))
            }
        };
        owned.0.push(term);
    }
    work.proof(u64::try_from(owned.0.len()).map_err(|_| work.overflow())?)?;
    owned.0.reverse();
    if summed {
        work.allocation(1, 1, 1)?;
        let parts = core::mem::take(&mut owned.0);
        owned.0.push(Type::Sum(parts));
    }
    Ok(())
}

fn project_context(
    ty: &Type,
    body: &crate::mir::Body,
    shape: &crate::compile::admission::BodyShape,
    meanings: &[Type],
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    use crate::value::Reason;
    if shape.source_node != body.node
        || meanings.len()
            != work.sum(body.hidden.len(), shape.parameters.len())?
    {
        return Err(Reason::Host("invalid checked witness layout".into()));
    }
    let prefix = super::resource::materialize(
        ty,
        &body.hidden,
        &meanings[..body.hidden.len()],
        tables,
        work,
        &mut Ok,
    )?;
    let mut projected = if shape.parameters.is_empty() {
        prefix
    } else {
        super::resource::materialize(
            &prefix.0[0],
            &shape.parameters,
            &meanings[body.hidden.len()..],
            tables,
            work,
            &mut Ok,
        )?
    };
    normalize_projected(&mut projected, tables, work)?;
    Ok(projected)
}

impl super::Machine {
    /// Extend the original meanings owner; never change hidden-driven evaluation.
    pub(super) fn checked_meanings(
        &self,
        program: &crate::mir::Program,
        body_index: usize,
        meanings: &mut Forest,
        invocation: Option<&InvocationShape>,
        filled: usize,
        explicit: Option<&ir::Instantiation>,
    ) -> Result<(), crate::value::Reason> {
        use crate::value::Reason;
        if self.admission_shapes.is_empty() {
            return Ok(());
        }
        let work = self.resource_work().independent();
        let body = program
            .bodies
            .get(body_index)
            .ok_or_else(|| Reason::Host("invalid checked body".into()))?;
        let shape = self
            .admission_shapes
            .get(body_index)
            .and_then(Option::as_ref)
            .ok_or_else(|| Reason::Host("missing checked body shape".into()))?;
        if shape.source_node != body.node {
            return Err(Reason::Host("mismatched checked body shape".into()));
        }
        let prefix = body.hidden.len();
        let total = work.sum(prefix, shape.parameters.len())?;
        if meanings.0.len() == prefix {
            work.edges(shape.parameters.len())?;
            for (position, parameter) in shape.parameters.iter().enumerate() {
                let creator = if position < shape.creator {
                    self.frames.last()
                } else {
                    None
                };
                let mut projected =
                    if let Some(super::Frame::Body(frame)) = creator {
                        project_frame(
                            self,
                            frame,
                            program,
                            &Type::Parameter(*parameter),
                            &work,
                        )?
                    } else {
                        work.nodes(1)?;
                        Forest(alloc::vec![Type::Parameter(*parameter)])
                    };
                meanings.0.append(&mut projected.0);
            }
        } else if meanings.0.len() != total {
            return Err(Reason::Host(
                "invalid checked closure witnesses".into(),
            ));
        }
        if shape.parameters.is_empty() {
            return Ok(());
        }
        if let Some(explicit) = explicit
            .or_else(|| {
                invocation
                    .and_then(|invocation| invocation.instantiation.as_ref())
            })
            .filter(|explicit| shape.owner == Some(explicit.target))
        {
            apply_instantiation(
                body,
                shape,
                meanings,
                explicit,
                &program.tables.borrow(),
                &work,
            )?;
        }
        let Some(invocation) = invocation else {
            return Ok(());
        };
        let tables = program.tables.borrow();
        let actual = invocation.callable(&work, &tables)?;
        specialize_meanings(
            (body, shape),
            meanings,
            &actual.0[0],
            filled,
            &tables,
            body.hidden.len(),
            &work,
        )?;
        Ok(())
    }
}

fn apply_instantiation(
    body: &crate::mir::Body,
    shape: &crate::compile::admission::BodyShape,
    meanings: &mut Forest,
    explicit: &ir::Instantiation,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    use crate::value::Reason;
    let prefix = body.hidden.len();
    let bindings = &explicit.bindings;
    if bindings.parameters.len() != bindings.arguments.0.len() {
        return Err(Reason::Host("invalid checked instantiation count".into()));
    }
    work.edges(bindings.parameters.len())?;
    work.proof(
        u64::try_from(bindings.parameters.len())
            .map_err(|_| work.overflow())?,
    )?;
    let mut actual: alloc::vec::Vec<(usize, &Type)> = alloc::vec::Vec::new();
    for (parameter, ty) in bindings.parameters.iter().zip(&bindings.arguments.0)
    {
        work.proof(u64::try_from(actual.len()).map_err(|_| work.overflow())?)?;
        if let Some((_, known)) =
            actual.iter().find(|(known, _)| known == parameter)
        {
            if !super::resource::equal_current(known, ty, work)? {
                return Err(Reason::Host(
                    "inconsistent checked source binder".into(),
                ));
            }
        } else {
            actual.push((*parameter, ty));
        }
    }
    let mut suffix = Forest::default();
    work.edges(shape.parameters.len())?;
    for (parameter, ty) in shape.parameters.iter().zip(&meanings.0[prefix..]) {
        work.proof(u64::try_from(actual.len()).map_err(|_| work.overflow())?)?;
        let source = actual
            .iter()
            .find_map(|(id, ty)| (id == parameter).then_some(*ty));
        let mut copied = if let Some(source) = source {
            // Explicit arguments already belong to the caller's scope.
            super::resource::materialize_borrowed(source, &[], tables, work)?
        } else {
            super::resource::materialize_borrowed(ty, &actual, tables, work)?
        };
        suffix.0.append(&mut copied.0);
    }
    while meanings.0.len() > prefix {
        drop(Forest(alloc::vec![meanings.0.pop().expect("suffix")]));
    }
    meanings.0.append(&mut suffix.0);
    Ok(())
}

/// Project an original direct call or closure creation into its target body.
/// Creator suffixes use the actual source context; unbound syntax stays symbolic.
fn extend_parameters(
    projected: &mut Forest,
    shape: &crate::compile::admission::BodyShape,
    capture_creator: bool,
    work: &super::resource::Work,
    mut project: impl FnMut(&Type) -> Result<Forest, crate::value::Reason>,
) -> Result<(), crate::value::Reason> {
    work.edges(shape.parameters.len())?;
    for (position, parameter) in shape.parameters.iter().enumerate() {
        if capture_creator && position < shape.creator {
            let mut ty = project(&Type::Parameter(*parameter))?;
            projected.0.append(&mut ty.0);
        } else {
            work.nodes(1)?;
            projected.0.push(Type::Parameter(*parameter));
        }
    }
    Ok(())
}

/// Original stage and lazy-global entry starts with no captures, arguments or
/// hidden prefix. Only the checked symbolic suffix is added, as at `enter_next`.
fn initial_body_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    index: usize,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(index),
        ..Locator::default()
    };
    let invalid = || RunError::InvalidReference { at };
    meter.nodes(1)?;
    meter.work(1)?;
    let body = program.bodies.get(index).ok_or_else(invalid)?;
    let shape = shapes
        .get(index)
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    if body.node != shape.source_node
        || body.arity != 0
        || body.captures != 0
        || !body.hidden.is_empty()
    {
        return Err(invalid());
    }
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut meanings = Forest::default();
    extend_parameters(&mut meanings, shape, false, &work, |_| {
        unreachable!("no creator frame")
    })
    .map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))?;
    Ok(meanings)
}

#[expect(
    clippy::too_many_lines,
    reason = "one ordered projection of the emitted body's meanings, parameters, instantiation and invocation"
)]
pub fn emitted_body_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    creation: Option<usize>,
    caller_meanings: &[Type],
    invocation: Option<&InvocationShape>,
    meter: &Rc<RunMeter>,
) -> Result<(usize, Forest), crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid = || {
            SpecializationError::from(Reason::Host(
                "invalid emitted body context".into(),
            ))
        };
        let caller = program.bodies.get(site.0).ok_or_else(invalid)?;
        let caller_shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let block = caller.blocks.get(site.1).ok_or_else(invalid)?;
        let (index, meanings, captures) = if let Some(statement) = creation {
            let Some(crate::mir::Statement::Assign(
                _,
                crate::mir::Rvalue::Closure {
                    body,
                    meanings,
                    captures,
                },
            )) = block.statements.get(statement)
            else {
                return Err(invalid());
            };
            (*body, meanings.as_slice(), captures.len())
        } else {
            let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Body(index),
                args,
                meanings,
                ..
            } = &block.terminator
            else {
                return Err(invalid());
            };
            if program
                .bodies
                .get(*index)
                .is_none_or(|body| body.arity != args.len())
            {
                return Err(invalid());
            }
            (*index, meanings.as_slice(), 0)
        };
        let body = program.bodies.get(index).ok_or_else(invalid)?;
        let shape = shapes
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if body.captures != captures
            || body.hidden.len() != meanings.len()
            || shape.source_node != body.node
        {
            return Err(invalid());
        }
        let tables = program.tables.borrow();
        let mut projected = Forest::default();
        work.edges(meanings.len())?;
        for ty in meanings {
            let mut ty = project_context(
                ty,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )?;
            projected.0.append(&mut ty.0);
        }
        extend_parameters(
            &mut projected,
            shape,
            creation.is_some(),
            &work,
            |ty| {
                project_context(
                    ty,
                    caller,
                    caller_shape,
                    caller_meanings,
                    &tables,
                    &work,
                )
            },
        )?;
        let mut explicit = None;
        if let Some(statement) = creation {
            let next =
                statement.checked_add(1).ok_or_else(|| work.overflow())?;
            work.proof(
                u64::try_from(caller_shape.creations.len())
                    .map_err(|_| work.overflow())?
                    .saturating_add(1),
            )?;
            if let Some((_, record)) = caller_shape
                .creations
                .iter()
                .find(|(position, _)| *position == (site.1, next))
            {
                explicit =
                    Some(project_record(record, &tables, &work, &mut |ty| {
                        project_context(
                            ty,
                            caller,
                            caller_shape,
                            caller_meanings,
                            &tables,
                            &work,
                        )
                    })?);
            }
        }
        if let Some(explicit) = explicit
            .as_ref()
            .or_else(|| {
                invocation
                    .and_then(|invocation| invocation.instantiation.as_ref())
            })
            .filter(|explicit| shape.owner == Some(explicit.target))
        {
            apply_instantiation(
                body,
                shape,
                &mut projected,
                explicit,
                &tables,
                &work,
            )?;
        }
        if let Some(invocation) = invocation {
            // An invoked Declared receiver adapter holds the caller's full
            // callable where its result belongs; the VM peels it on entry
            // (`admit_call_receiver`), so the invoked body's shape is matched
            // against the peeled result, as `closure_meanings` does.
            if let Some(result) = program
                .receiver_contexts
                .get(index)
                .and_then(Option::as_ref)
                .and_then(|context| context.protocol_result.as_ref())
            {
                let mut peeled = super::calls::peel_protocol_result(
                    &mut projected,
                    result,
                    &work,
                )?;
                projected.0[result.meaning] =
                    peeled.0.pop().ok_or_else(invalid)?;
            }
            let actual = invocation.callable(&work, &tables)?;
            specialize_meanings(
                (body, shape),
                &mut projected,
                &actual.0[0],
                0,
                &tables,
                0,
                &work,
            )?;
        }
        Ok((index, projected))
    })();
    result.map_err(|error| {
        if let Some(bound) = meter.exhausted() {
            return RunError::LimitExceeded { bound, at };
        }
        match error {
            SpecializationError::ShapeMismatch => RunError::Incomplete { at },
            SpecializationError::Reason(_) => RunError::InvalidReference { at },
        }
    })
}

/// The row a Dispatch call selects for one receiver, as the VM's `row` runs it.
pub enum DispatchedRow {
    /// The receiver-first adapter body, its member and row, and its witnesses.
    Adapter(usize, usize, usize, Forest),
    /// A field row reads this field of the receiver (`field_call`).
    Field(usize),
    /// A receiverless declared row selected by its witness meaning.
    Declared(usize),
}

/// Select through the original dispatcher and retain the selected adapter's
/// genuine row/site, never an invented MIR closure-creation position.
/// `receiver_type` replaces the operand's projected type when the receiver was
/// opened from a pack built at the call; it is the pack's actual source type.
#[expect(
    clippy::too_many_lines,
    reason = "one ordered validation of the adapter call site, its receiver and the selected row"
)]
pub fn dispatched_adapter_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    caller: ((usize, usize), &[Type]),
    invocation: &InvocationShape,
    receiver: (Option<&crate::value::Value>, Option<&Type>),
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<DispatchedRow>, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        mir::{Callee, Terminator, Witness},
        value::Reason,
    };
    let (site, caller_meanings) = caller;
    let (receiver, receiver_type) = receiver;
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid =
            || Reason::Host("invalid dispatched receiver context".into());
        let caller = program.bodies.get(site.0).ok_or_else(invalid)?;
        let caller_shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let block = caller.blocks.get(site.1).ok_or_else(invalid)?;
        let Terminator::Call {
            callee: Callee::Dispatch { member, witness },
            args,
            meanings,
            ..
        } = &block.terminator
        else {
            return Ok(None);
        };
        work.proof(u64::try_from(args.len()).map_err(|_| work.overflow())?)?;
        let tables = program.tables.borrow();
        let operand = match witness {
            Witness::Value(operand) => operand,
            Witness::Meaning(ty) => {
                // `Self.x`: the projected witness alone decides the row; only a
                // receiverless declared row runs without an adapter or a body.
                let ty = project_context(
                    ty,
                    caller,
                    caller_shape,
                    caller_meanings,
                    &tables,
                    &work,
                )?;
                if !super::resource::concrete(&ty.0[0], &work)? {
                    return Ok(None);
                }
                let Some(selected) = super::dispatch::select_for(
                    &tables,
                    prelude,
                    *member,
                    Some(&ty.0[0]),
                    None,
                    &work,
                )?
                else {
                    return Ok(None);
                };
                let row = tables
                    .dispatch
                    .get(*member)
                    .and_then(|member| member.rows.get(selected.row))
                    .ok_or_else(invalid)?;
                return Ok(match row.target {
                    ir::Implementation::Declared(declaration)
                        if row.receiver_spot.is_none() =>
                    {
                        Some(DispatchedRow::Declared(declaration))
                    }
                    _ => None,
                });
            }
        };
        let mut spots = args
            .iter()
            .enumerate()
            .filter_map(|(index, value)| (value == operand).then_some(index));
        let from = spots.next().ok_or_else(invalid)?;
        if spots.next().is_some() {
            return Err(invalid());
        }
        if from != 0 {
            return Ok(None);
        }
        let ty = if let Some(ty) = receiver_type {
            Some(super::resource::materialize(
                ty,
                &[],
                &[],
                &tables,
                &work,
                &mut Ok,
            )?)
        } else if let crate::mir::Operand::Local(local) = operand {
            Some(project_context(
                &caller.locals.get(*local).ok_or_else(invalid)?.ty,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )?)
        } else {
            None
        };
        if receiver.is_none() {
            // Without an actual value the concrete type must decide the head:
            // a constructed meaning, a primitive scalar or a structural tuple or array.
            let Some(ty) = &ty else {
                return Ok(None);
            };
            if !super::resource::concrete(&ty.0[0], &work)? {
                return Ok(None);
            }
            let decided = match &ty.0[0] {
                Type::Meaning { index, .. } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    !meaning.resource
                        && (!meaning.constructors.is_empty()
                            || [
                                prelude.integer,
                                prelude.f32,
                                prelude.f64,
                                prelude.string,
                            ]
                            .contains(&Some(*index)))
                }
                Type::Tuple(_) | Type::Array { .. } => true,
                _ => false,
            };
            if !decided {
                return Ok(None);
            }
        }
        let Some(selected) = super::dispatch::select_for(
            &tables,
            prelude,
            *member,
            ty.as_ref().map(|ty| &ty.0[0]),
            receiver,
            &work,
        )?
        else {
            return Ok(None);
        };
        let row = tables
            .dispatch
            .get(*member)
            .and_then(|member| member.rows.get(selected.row))
            .ok_or_else(invalid)?;
        if let ir::Implementation::Field(index) = row.target {
            // A packed field receiver opens first; that opening stays unmodeled.
            return Ok((!matches!(
                receiver,
                Some(crate::value::Value::Packed(_))
            ))
            .then_some(DispatchedRow::Field(index)));
        }
        let mut adapter = None;
        for candidate in &program.receiver_adapters {
            work.proof(1)?;
            if candidate.member == *member && candidate.row == selected.row {
                adapter = Some(candidate);
                break;
            }
        }
        let Some(adapter) = adapter else {
            return Ok(None);
        };
        let body = program.bodies.get(adapter.body).ok_or_else(invalid)?;
        let shape = shapes
            .get(adapter.body)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if body.captures != 0 || shape.source_node != body.node {
            return Err(invalid());
        }
        let mut projected = super::calls::adapter_prefix(
            program,
            adapter,
            row,
            &selected.bindings,
            &work,
        )?;
        if program
            .receiver_contexts
            .get(adapter.body)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?
            .protocol_result
            .is_some()
        {
            if meanings.len() != 1 {
                return Err(invalid());
            }
            let mut callable = project_context(
                meanings.last().ok_or_else(invalid)?,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )?;
            work.pay(1)?;
            work.edges(1)?;
            projected.0.push(callable.0.pop().ok_or_else(invalid)?);
        }
        if projected.0.len() != body.hidden.len() {
            return Err(invalid());
        }
        extend_parameters(&mut projected, shape, true, &work, |ty| {
            project_context(
                ty,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )
        })?;
        if let Some(explicit) = invocation
            .instantiation
            .as_ref()
            .filter(|explicit| shape.owner == Some(explicit.target))
        {
            apply_instantiation(
                body,
                shape,
                &mut projected,
                explicit,
                &tables,
                &work,
            )?;
        }
        Ok(Some(DispatchedRow::Adapter(
            *member,
            selected.row,
            adapter.body,
            projected,
        )))
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}

/// How a sort's comparison walk orders two keys of `key` type at its root.
pub enum WalkedComparison {
    /// No written row: the walk orders the keys structurally.
    Structural,
    /// A written row the graph does not model, such as a declared one.
    Unmodeled,
    /// The written row's function body, its witnesses, and the receiver's spot.
    Definition(usize, Forest, usize),
}

/// Select the `cmp` row `Walk::cmp` enters for a receiver key, by its actual
/// value when there is one, else by the key type, and its target as
/// `member_invoke` calls it with the receiver and one other key.
pub fn walked_comparison(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    key: &Type,
    receiver: Option<&crate::value::Value>,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<WalkedComparison, crate::admission::RunError> {
    let ordering = Type::Meaning {
        index: prelude.ordering.ok_or_else(|| {
            crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            }
        })?,
        arguments: alloc::vec::Vec::new(),
    };
    walked_row(
        program,
        shapes,
        (WalkedMember::Cmp, &ordering),
        key,
        receiver,
        prelude,
        meter,
    )
}

/// A member a native calls on a value with a written row: a structural walk
/// (`walk.rs`) calls `show` with the receiver alone, `eq` and `cmp` with one
/// other value; the free `read` (`written_read`) calls `read` with the text;
/// `len` and `concat` (`member_call`) call theirs on the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkedMember {
    Eq,
    Cmp,
    Show,
    Read,
    Add,
    Len,
    Concat,
}

impl WalkedMember {
    /// The member of a walk native's or derived walk's member label.
    pub fn of(label: &str) -> Option<Self> {
        match label {
            "eq" => Some(Self::Eq),
            "cmp" => Some(Self::Cmp),
            "show" => Some(Self::Show),
            _ => None,
        }
    }
    /// The row's parameters; the native's receiver is the last.
    pub(crate) const fn arity(self) -> usize {
        match self {
            Self::Show | Self::Read | Self::Len => 1,
            Self::Eq | Self::Cmp | Self::Add | Self::Concat => 2,
        }
    }
    /// The member's label, alone.
    pub const fn labels(self) -> &'static [&'static str] {
        match self {
            Self::Eq => &["eq"],
            Self::Cmp => &["cmp"],
            Self::Show => &["show"],
            Self::Read => &["read"],
            Self::Add => &["add"],
            Self::Len => &["len"],
            Self::Concat => &["concat"],
        }
    }
    const fn label(self) -> &'static str {
        self.labels()[0]
    }
    /// Whether the ordinary machine selects this member's row by the
    /// value's tag (a walk, `len`, `concat`), not by a type: the sum's
    /// `add` goes by its result type and `read` by its target.
    const fn by_tag(self) -> bool {
        !matches!(self, Self::Add | Self::Read)
    }
    /// The fixed result meaning `member_invoke` gives a walk's row; `read`
    /// has the call's own result.
    pub fn result(self, prelude: &crate::value::Prelude) -> Option<Type> {
        let index = match self {
            Self::Eq => prelude.bool,
            Self::Cmp => prelude.ordering,
            Self::Show => prelude.string,
            Self::Read | Self::Add | Self::Len | Self::Concat => None,
        }?;
        Some(Type::Meaning {
            index,
            arguments: alloc::vec::Vec::new(),
        })
    }
}

/// Whether `ty` is a meaning without constructors: its values are the
/// Host's, tagged as the Host built them, not by this type.
pub fn opaque_meaning(program: &crate::mir::Program, ty: &Type) -> bool {
    matches!(ty, Type::Meaning { index, .. }
        if program.tables.borrow().meanings.get(*index)
            .is_some_and(|meaning| meaning.constructors.is_empty()))
}

/// Select the row of `member` a native enters for a value of type `key`
/// (by the actual value when there is one, else by the type), as
/// `member_invoke` and `written_read` select it, and its target as they
/// call it with the `result` type. A written row the ordinary machine
/// selects by tag is unmodelled at an [`opaque_meaning`] key.
pub fn walked_row(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    (member, result): (WalkedMember, &Type),
    key: &Type,
    receiver: Option<&crate::value::Value>,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<WalkedComparison, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let selected = (|| {
        let invalid = || Reason::Host("invalid walked comparison".into());
        let tables = program.tables.borrow();
        let index = match member {
            WalkedMember::Cmp => super::natives::cmp_member(&tables, &work)?,
            // The member `Natives::members` finds by the same label.
            member => {
                let label = member.label();
                work.proof(
                    u64::try_from(tables.dispatch.len())
                        .map_err(|_| work.overflow())?
                        .checked_mul(8)
                        .ok_or_else(|| work.overflow())?,
                )?;
                tables
                    .dispatch
                    .iter()
                    .position(|member| member.label == label)
            }
        };
        let Some(index) = index else {
            return Ok(None);
        };
        let Some(selected) = super::dispatch::select_for(
            &tables,
            prelude,
            index,
            Some(key),
            receiver,
            &work,
        )?
        else {
            return Ok(None);
        };
        let row = tables
            .dispatch
            .get(index)
            .and_then(|member| member.rows.get(selected.row))
            .ok_or_else(invalid)?;
        let spot = row.receiver_spot.unwrap_or(0);
        // A prelude declaration is an intrinsic the walk keeps structural;
        // any other declared row is a host's written row.
        let written = match row.target {
            ir::Implementation::Definition { .. } => Some(true),
            ir::Implementation::Declared(declaration) => (Some(
                tables
                    .declarations
                    .get(declaration)
                    .ok_or_else(invalid)?
                    .namespace,
            ) != tables
                .prelude_namespace)
                .then_some(false),
            _ => None,
        };
        Ok(Some((index, selected, written, spot)))
    })()
    .map_err(|_: Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidReference {
                at: Locator::default(),
            },
            |bound| RunError::LimitExceeded {
                bound,
                at: Locator::default(),
            },
        )
    })?;
    let Some((index, selection, written, spot)) = selected else {
        return Ok(WalkedComparison::Structural);
    };
    match written {
        Some(true) => (),
        Some(false) => return Ok(WalkedComparison::Unmodeled),
        None => return Ok(WalkedComparison::Structural),
    }
    // A Host-built value's tag, not its opaque type, selects its row.
    if member.by_tag() && receiver.is_none() && opaque_meaning(program, key) {
        return Ok(WalkedComparison::Unmodeled);
    }
    let arity = member.arity();
    Ok(
        match row_target(
            program,
            shapes,
            &(index, selection),
            arity,
            result,
            meter,
        )? {
            Some(DefaultTarget::Function { body, meanings, .. })
                if spot < arity =>
            {
                WalkedComparison::Definition(body, meanings, spot)
            }
            _ => WalkedComparison::Unmodeled,
        },
    )
}

/// The value or initializer selected by an empty sum's `zero_of`.
/// Function-valued and declared rows remain outside this data-only path.
pub fn sum_zero_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    result: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultTarget>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let selected = (|| {
        let tables = program.tables.borrow();
        work.proof(
            u64::try_from(tables.dispatch.len())
                .map_err(|_| work.overflow())?,
        )?;
        let Some(member) = tables
            .dispatch
            .iter()
            .position(|member| member.label == "zero")
        else {
            return Ok(None);
        };
        let Some(selected) = super::dispatch::select_for(
            &tables,
            prelude,
            member,
            Some(result),
            None,
            &work,
        )?
        else {
            return Ok(None);
        };
        let row = &tables.dispatch[member].rows[selected.row];
        if row.input_contract.is_some()
            || !matches!(row.target, ir::Implementation::Definition { .. })
        {
            return Ok(None);
        }
        selected_row_references(
            program,
            shapes,
            site,
            (member, selected.row),
            prepared.map(PreparedProgram::target_catalog),
            meter,
        )?;
        Ok(Some((member, selected)))
    })()
    .map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidReference {
                at: Locator {
                    body: Some(site.0),
                    block: Some(site.1),
                    ..Locator::default()
                },
            },
            Into::into,
        )
    })?;
    selected
        .map(|selected| {
            default_target(program, shapes, &selected, result, meter)
        })
        .transpose()
        .map(Option::flatten)
}

/// A written `cmp` row the comparison walk reaches below a structural key
/// root: the field path to it, innermost first as `SourceWork` reads it, and
/// the row's function body, witnesses and receiver spot.
pub struct NestedComparison {
    pub(crate) fields: alloc::vec::Vec<usize>,
    pub(crate) body: usize,
    pub(crate) meanings: Forest,
    pub(crate) spot: usize,
}

/// A key position: its type, forward field path (when every step to it is
/// a known field), the meaning types above it, and whether it is the root.
type KeyPosition = (
    Type,
    Option<alloc::vec::Vec<usize>>,
    alloc::vec::Vec<Type>,
    bool,
);

/// The written `cmp` rows `Walk::cmp` can reach by recursing structurally
/// into a key of `key` type whose root has no written row: record fields,
/// tuple parts, sequence elements and packed payloads, as `ordered_children`
/// and `child` project them. `None` when a reachable position may select a
/// row the graph cannot enter at a known field: a declared row, a packed or
/// open type, a written row at an opaque type (see [`walked_row`]), or a
/// written row under a sequence or multi-constructor record.
#[expect(
    clippy::too_many_lines,
    reason = "one explicit-stack walk over the key's positions"
)]
pub fn nested_comparisons(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    key: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<alloc::vec::Vec<NestedComparison>>, crate::admission::RunError>
{
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    use alloc::vec::Vec;
    let at = Locator::default();
    let refuse = |_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut found = Vec::new();
    let mut unplaced: Vec<Type> = Vec::new();
    let mut pending: Vec<KeyPosition> =
        alloc::vec![(key.clone(), Some(Vec::new()), Vec::new(), true)];
    while let Some((ty, path, above, root)) = pending.pop() {
        work.allocation(
            1,
            above.len().saturating_add(1),
            above.len().saturating_add(1),
        )
        .map_err(refuse)?;
        if !root {
            match walked_comparison(program, shapes, &ty, None, prelude, meter)?
            {
                WalkedComparison::Structural => (),
                WalkedComparison::Unmodeled => return Ok(None),
                WalkedComparison::Definition(body, meanings, spot) => {
                    let Some(mut fields) = path else {
                        return Ok(None);
                    };
                    fields.reverse();
                    found.push(NestedComparison {
                        fields,
                        body,
                        meanings,
                        spot,
                    });
                    // A written row orders the pair itself: no recursion below it.
                    continue;
                }
            }
        }
        let tables = program.tables.borrow();
        let child = |path: &Option<Vec<usize>>, field: Option<usize>| {
            path.as_ref().zip(field).map(|(path, field)| {
                let mut path = path.clone();
                path.push(field);
                path
            })
        };
        let mut children: Vec<(Type, Option<Vec<usize>>)> = Vec::new();
        match &ty {
            Type::Unit | Type::Number(_) | Type::Function { .. } => (),
            Type::Tuple(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    children.push((part.clone(), child(&path, Some(index))));
                }
            }
            // The element count is not a type-level field path here.
            Type::Array { element, .. } => {
                children.push(((**element).clone(), None));
            }
            Type::Meaning { index, arguments }
                if Some(*index) == prelude.vec
                    || Some(*index) == prelude.deque =>
            {
                if let Some(element) = arguments.first() {
                    children.push((element.clone(), None));
                }
            }
            Type::Meaning { index, arguments } => {
                let meaning = tables
                    .meanings
                    .get(*index)
                    .ok_or(RunError::InvalidReference { at })?;
                let single = meaning.constructors.len() == 1;
                for constructor in &meaning.constructors {
                    for (field, original) in
                        constructor.fields.iter().enumerate()
                    {
                        let mut projected = super::resource::materialize(
                            &original.ty,
                            &meaning.parameters,
                            arguments,
                            &tables,
                            &work,
                            &mut Ok,
                        )
                        .map_err(refuse)?;
                        let projected = projected
                            .0
                            .pop()
                            .ok_or(RunError::InvalidReference { at })?;
                        children.push((
                            projected,
                            child(&path, single.then_some(field)),
                        ));
                    }
                }
            }
            Type::Packed(_)
            | Type::Parameter(_)
            | Type::Session(_)
            | Type::All(_)
            | Type::Not(_)
            | Type::Sum(_) => return Ok(None),
        }
        drop(tables);
        for (child, mut path) in children.into_iter().rev() {
            work.pay(
                u64::try_from(above.len().saturating_add(unplaced.len()))
                    .unwrap_or(u64::MAX),
            )
            .map_err(refuse)?;
            // A recursive position has no finite field path. Positions
            // without one reach the same rows wherever they occur, so each
            // such type is walked once.
            if child == ty || above.contains(&child) {
                path = None;
            }
            if path.is_none() {
                if unplaced.contains(&child) {
                    continue;
                }
                unplaced.push(child.clone());
            }
            let mut next = above.clone();
            if matches!(ty, Type::Meaning { .. }) {
                next.push(ty.clone());
            }
            pending.push((child, path, next, false));
        }
    }
    Ok(Some(found))
}

pub fn protocol_body_context(
    program: &crate::mir::Program,
    body: usize,
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(body),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let tables = program.tables.borrow();
        work.nodes(1)?;
        work.edges(meanings.len())?;
        let mut copied = Forest::default();
        for ty in meanings {
            let mut ty = super::resource::materialize(
                ty,
                &[],
                &[],
                &tables,
                &work,
                &mut Ok,
            )?;
            copied.0.append(&mut ty.0);
        }
        let context =
            program.receiver_contexts.get(body).and_then(Option::as_ref);
        if let Some(context) = context {
            context_witnesses(None, context, &copied.0, &|units| {
                work.proof(units)
                    .map_err(|_| RunError::from(RunBound::Work))
            })
            .map_err(|_| Reason::Host("invalid adapter witness".into()))?;
        }
        if let Some(result) =
            context.and_then(|context| context.protocol_result.as_ref())
        {
            let mut ty =
                super::calls::peel_protocol_result(&mut copied, result, &work)?;
            copied.0[result.meaning] = ty.0.pop().expect("one protocol result");
        }
        Ok(copied)
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, Into::into)
    })
}

pub fn local_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    body: usize,
    local: usize,
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(body),
        ..Locator::default()
    };
    let invalid = || RunError::InvalidReference { at };
    let body = program.bodies.get(body).ok_or_else(invalid)?;
    let shape = shapes
        .get(at.body.unwrap())
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    let ty = &body.locals.get(local).ok_or_else(invalid)?.ty;
    project_context(
        ty,
        body,
        shape,
        meanings,
        &program.tables.borrow(),
        &super::resource::Work::bounded(Rc::clone(meter)),
    )
    .map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))
}

/// A scratch expectation for a retained function value, with no supplied spots.
/// It is never installed as an invocation witness or execution authority.
pub fn callable_expectation(
    ty: &Type,
    meter: &Rc<RunMeter>,
) -> Result<InvocationShape, crate::admission::RunError> {
    meter.nodes(1)?;
    meter.edges(1)?;
    let mut ty = copy_type(ty, meter)?;
    Ok(InvocationShape::result_only(
        ty.0.pop().expect("copied expectation"),
    ))
}

/// The VM's application of main's result to the run's input: one
/// parameter, the result after it. A scratch expectation, never an
/// installed witness.
pub fn input_application<'t>(
    mut ty: &'t Type,
    tables: &'t ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<InvocationShape, crate::admission::RunError> {
    // A session meaning stands for its fixed type, as `borrowed_input_spot`
    // reads it.
    while let Type::Session(index) = ty {
        meter.work(1)?;
        ty = match tables.session_meanings.get(*index) {
            Some(Some(fixed)) => fixed,
            _ => break,
        };
    }
    let Type::Function { parameter, result } = ty else {
        return Err(crate::admission::RunError::InvalidReference {
            at: crate::admission::Locator::default(),
        });
    };
    meter.nodes(1)?;
    meter.edges(2)?;
    let mut types = copy_type(parameter, meter)?;
    types.0.append(&mut copy_type(result, meter)?.0);
    Ok(InvocationShape {
        types,
        arity: 1,
        instantiation: None,
    })
}

pub fn primitive_local(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    body_index: usize,
    local: usize,
    meanings: &[Type],
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    Ok(
        parameter_type(program, shapes, body_index, local, meanings, meter)?
            .is_some_and(|ty| {
                matches!(ty, Type::Unit)
                    || matches!(&ty, Type::Meaning { index, arguments }
                        if arguments.is_empty()
                            && [prelude.bool, prelude.integer, prelude.f32, prelude.f64, prelude.string]
                                .contains(&Some(*index)))
            }),
    )
}

/// The type of parameter `local` of a body in its projected context;
/// `None` for a local that is not a parameter or a body with no shape.
pub fn parameter_type(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    body_index: usize,
    local: usize,
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Option<Type>, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(body_index),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid =
            || Reason::Host("invalid projected parameter place".into());
        let body = program.bodies.get(body_index).ok_or_else(invalid)?;
        if local == 0 || local > body.arity {
            return Ok(None);
        }
        let Some(shape) = shapes.get(body_index).and_then(Option::as_ref)
        else {
            return Ok(None);
        };
        let ty = &body.locals.get(local).ok_or_else(invalid)?.ty;
        let mut projected = project_context(
            ty,
            body,
            shape,
            meanings,
            &program.tables.borrow(),
            &work,
        )?;
        Ok(Some(core::mem::replace(&mut projected.0[0], Type::Unit)))
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, Into::into)
    })
}

pub fn preflight_value(
    program: &crate::mir::Program,
    value: &crate::value::Value,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    super::dispatch::preflight(value, &program.tables.borrow(), &work).map_err(
        |_| {
            meter.exhausted().map_or_else(
                || crate::admission::RunError::InvalidInputReference {
                    at: crate::admission::Locator::default(),
                },
                Into::into,
            )
        },
    )
}

fn record_parts(
    value: &crate::mir::Rvalue,
) -> Option<(usize, usize, &[crate::mir::Operand])> {
    match value {
        crate::mir::Rvalue::Construct {
            meaning,
            constructor,
            fields,
        } => Some((*meaning, *constructor, fields)),
        crate::mir::Rvalue::Wrap {
            meaning,
            constructor,
            value,
        } => Some((*meaning, *constructor, core::slice::from_ref(value))),
        _ => None,
    }
}

pub fn switch_value_key(value: &crate::value::Value) -> Option<usize> {
    super::step::switch_key(value)
}
pub fn switch_aggregate_key(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Option<usize>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let invalid = || RunError::InvalidReference { at };
    meter.work(1)?;
    let body = program.bodies.get(site.0).ok_or_else(invalid)?;
    let Some(crate::mir::Statement::Assign(_, value)) = body
        .blocks
        .get(site.1)
        .and_then(|block| block.statements.get(site.2))
    else {
        return Err(invalid());
    };
    if let Some((_, constructor, _)) = record_parts(value) {
        return Ok(Some(constructor));
    }
    if let crate::mir::Rvalue::Pack { tag, .. } = value {
        let work = super::resource::Work::bounded(Rc::clone(meter));
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if shape.source_node != body.node || meanings.len() < body.hidden.len()
        {
            return Err(invalid());
        }
        let source = super::resource::materialize(
            tag,
            &body.hidden,
            &meanings[..body.hidden.len()],
            &program.tables.borrow(),
            &work,
            &mut Ok,
        )
        .map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))?;
        return Ok(match &source.0[0] {
            Type::Meaning { index, .. } => Some(*index),
            Type::Parameter(_) | Type::Session(_) => None,
            _ => Some(usize::MAX),
        });
    }
    Ok(None)
}

/// Which VM read a hidden witness feeds (contract C4); a position has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiddenUse {
    /// `assign::repeat`: a `Number` that fits `u64` and `usize`.
    Length,
    /// `calls::admit_receiver_only` opens spot 0 against it, and
    /// `calls::adapter_prefix` writes it first: a value type at position 0.
    Receiver,
    /// `calls::peel_protocol_result` strips `arity` arrows from it, and
    /// `calls::adapter_meanings` writes it last: a callable at the last position.
    Callable { arity: usize },
}

/// The one hidden-witness role check, for all three uses.
///
/// `roles` is the compiler record of the body: when given, `position` must be
/// in it and carry exactly `used` at the place the VM writes that witness.
/// `actual` is the witnesses when known: the one at `position` must then be
/// the kind that VM read expects. Unresolved witnesses stay unknown.
/// `Ok(Some(n))` is only a known length.
pub fn hidden_witness(
    roles: Option<&[crate::compile::admission::HiddenRole]>,
    position: usize,
    used: HiddenUse,
    actual: Option<&[Type]>,
    pay: &dyn Fn(u64) -> Result<(), crate::admission::RunError>,
) -> Result<Option<u64>, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        compile::admission::HiddenRole,
    };
    let invalid = || RunError::InvalidInputReference {
        at: Locator::default(),
    };
    pay(1)?;
    if let Some(roles) = roles {
        let (expected, place) = match used {
            HiddenUse::Length => (
                HiddenRole {
                    length: true,
                    ..HiddenRole::default()
                },
                true,
            ),
            HiddenUse::Receiver => (
                HiddenRole {
                    receiver: true,
                    ..HiddenRole::default()
                },
                position == 0,
            ),
            HiddenUse::Callable { .. } => (
                HiddenRole {
                    callable: true,
                    ..HiddenRole::default()
                },
                position != 0 && position + 1 == roles.len(),
            ),
        };
        if !place || roles.get(position) != Some(&expected) {
            return Err(invalid());
        }
    }
    let Some(actual) = actual else {
        return Ok(None);
    };
    let ty = actual.get(position).ok_or_else(invalid)?;
    match (used, ty) {
        (_, Type::Parameter(_) | Type::Session(_))
            if !matches!(used, HiddenUse::Callable { .. }) =>
        {
            Ok(None)
        }
        (HiddenUse::Length, Type::Sum(_)) => Ok(None),
        (HiddenUse::Length, Type::Number(number)) => {
            pay(u64::try_from(number.bit_length().div_ceil(64))
                .map_err(|_| invalid())?)?;
            number
                .to_u64()
                .filter(|length| usize::try_from(*length).is_ok())
                .map(Some)
                .ok_or_else(invalid)
        }
        (HiddenUse::Receiver, Type::Number(_) | Type::Sum(_))
        | (HiddenUse::Length, _) => Err(invalid()),
        (HiddenUse::Receiver, _) => Ok(None),
        (HiddenUse::Callable { arity }, mut ty) => {
            // The VM peels exactly this spine; an unknown head is not callable.
            for _ in 0..arity {
                pay(1)?;
                let Type::Function { result, .. } = ty else {
                    return Err(invalid());
                };
                ty = result;
            }
            Ok(None)
        }
    }
}

pub fn repeat_length(
    length: &crate::mir::Length,
    meanings: &[Type],
    meter: &RunMeter,
) -> Result<Option<u64>, crate::admission::RunError> {
    meter.work(1)?;
    match length {
        crate::mir::Length::Fixed(length) => Ok(Some(*length)),
        crate::mir::Length::Hidden(index) => hidden_witness(
            None,
            *index,
            HiddenUse::Length,
            Some(meanings),
            &|units| meter.work(units).map_err(Into::into),
        ),
    }
}

/// The receiver and callable witnesses of one actual adapter context, before
/// the protocol result is peeled from them.
fn context_witnesses(
    roles: Option<&[crate::compile::admission::HiddenRole]>,
    context: &crate::mir::ReceiverContext,
    meanings: &[Type],
    pay: &dyn Fn(u64) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    hidden_witness(
        roles,
        context.receiver_meaning,
        HiddenUse::Receiver,
        Some(meanings),
        pay,
    )?;
    if let Some(result) = &context.protocol_result {
        hidden_witness(
            roles,
            result.meaning,
            HiddenUse::Callable {
                arity: result.arity,
            },
            Some(meanings),
            pay,
        )?;
    }
    Ok(())
}

pub fn aggregate_operands<'a>(
    value: &'a crate::mir::Rvalue,
    meanings: &[Type],
    meter: &RunMeter,
) -> Result<(&'a [crate::mir::Operand], bool), crate::admission::RunError> {
    meter.work(1)?;
    Ok(match value {
        crate::mir::Rvalue::Construct { fields, .. }
        | crate::mir::Rvalue::Tuple(fields)
        | crate::mir::Rvalue::Array(fields) => (fields, true),
        crate::mir::Rvalue::Wrap { value, .. }
        | crate::mir::Rvalue::Pack { value, .. } => {
            (core::slice::from_ref(value), true)
        }
        crate::mir::Rvalue::Repeat { value, length } => {
            match repeat_length(length, meanings, meter)? {
                Some(0) => (&[], true),
                Some(_) => (core::slice::from_ref(value), true),
                None => (core::slice::from_ref(value), false),
            }
        }
        _ => {
            return Err(crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            })
        }
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one ordered validation of the aggregate's source site and schema"
)]
pub fn aggregate_schema<'a>(
    program: &'a crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    creator_meanings: &[Type],
    expected: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<
    (Forest, &'a [crate::mir::Operand], bool, bool),
    crate::admission::RunError,
> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let invalid =
        || crate::value::Reason::Host("invalid aggregate source schema".into());
    let body = program
        .bodies
        .get(site.0)
        .ok_or(RunError::InvalidReference { at })?;
    let shape = shapes
        .get(site.0)
        .and_then(Option::as_ref)
        .ok_or(RunError::InvalidReference { at })?;
    let Some(crate::mir::Statement::Assign(local, value)) = body
        .blocks
        .get(site.1)
        .and_then(|block| block.statements.get(site.2))
    else {
        return Err(RunError::InvalidReference { at });
    };
    let (operands, ready) = aggregate_operands(value, creator_meanings, meter)?;
    if record_parts(value).is_some() {
        return constructed_fields(
            program,
            shapes,
            site,
            creator_meanings,
            expected,
            meter,
        )
        .map(|fields| (fields, operands, ready, false));
    }
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let tables = program.tables.borrow();
        let actual = project_context(
            &body.locals.get(*local).ok_or_else(invalid)?.ty,
            body,
            shape,
            creator_meanings,
            &tables,
            &work,
        )?;
        if !super::resource::equal_current(&actual.0[0], expected, &work)? {
            return Err(invalid());
        }
        work.nodes(1)?;
        work.edges(operands.len())?;
        let mut types = Forest::default();
        let mut identity_layer = false;
        match value {
            crate::mir::Rvalue::Tuple(parts) => {
                let Type::Tuple(fields) = &actual.0[0] else {
                    return Err(invalid());
                };
                if fields.len() != parts.len() {
                    return Err(invalid());
                }
                for field in fields {
                    let mut ty = super::resource::materialize(
                        field,
                        &[],
                        &[],
                        &tables,
                        &work,
                        &mut Ok,
                    )?;
                    types.0.append(&mut ty.0);
                }
            }
            crate::mir::Rvalue::Array(_)
            | crate::mir::Rvalue::Repeat { .. } => {
                let element = match &actual.0[0] {
                    Type::Array { element, .. } => &**element,
                    Type::Meaning { index, arguments }
                        if [prelude.vec, prelude.deque]
                            .contains(&Some(*index))
                            && arguments.len() == 1 =>
                    {
                        &arguments[0]
                    }
                    _ => return Err(invalid()),
                };
                for _ in operands {
                    let mut ty = super::resource::materialize(
                        element,
                        &[],
                        &[],
                        &tables,
                        &work,
                        &mut Ok,
                    )?;
                    types.0.append(&mut ty.0);
                }
            }
            crate::mir::Rvalue::Pack { tag, .. } => {
                let mut source = project_context(
                    tag,
                    body,
                    shape,
                    creator_meanings,
                    &tables,
                    &work,
                )?;
                if let Type::Packed(parts) = &actual.0[0] {
                    let mut found = false;
                    for part in parts {
                        work.proof(1)?;
                        if super::resource::equal_current(
                            part,
                            &source.0[0],
                            &work,
                        )? {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        if !super::resource::equal_current(
                            &source.0[0],
                            &actual.0[0],
                            &work,
                        )? {
                            return Err(invalid());
                        }
                        identity_layer = true;
                    }
                }
                types.0.append(&mut source.0);
            }
            _ => return Err(invalid()),
        }
        Ok::<_, crate::value::Reason>((types, identity_layer))
    })();
    result
        .map(|(types, identity_layer)| (types, operands, ready, identity_layer))
        .map_err(|_| {
            meter
                .exhausted()
                .map_or(RunError::InvalidInputReference { at }, Into::into)
        })
}

pub fn packed_source_link(
    program: &crate::mir::Program,
    source: &Type,
    inner: &crate::value::Packed,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let tables = program.tables.borrow();
    let result = (|| {
        let bindings =
            super::resource::capture_bindings(&[source], &tables, &work)?;
        super::resource::source_link(source, &bindings, inner, &work)
    })();
    result.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || crate::admission::RunError::InvalidInputReference {
                at: crate::admission::Locator::default(),
            },
            Into::into,
        )
    })
}

/// Materialize only the actual constructor fields. Callers separately retain
/// the authority for the schema being projected (source or native result).
fn record_field_types(
    tables: &ir::Tables,
    meaning: usize,
    arguments: &[Type],
    constructor: usize,
    count: usize,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    let invalid =
        || crate::value::Reason::Host("invalid selected record fields".into());
    let meaning = tables.meanings.get(meaning).ok_or_else(invalid)?;
    let variant = meaning.constructors.get(constructor).ok_or_else(invalid)?;
    if meaning.resource || variant.fields.len() != count {
        return Err(invalid());
    }
    work.edges(count)?;
    let mut result = Forest::default();
    for field in &variant.fields {
        work.proof(1)?;
        let mut ty = super::resource::materialize(
            &field.ty,
            &meaning.parameters,
            arguments,
            tables,
            work,
            &mut Ok,
        )?;
        result.0.append(&mut ty.0);
    }
    normalize_projected(&mut result, tables, work)?;
    Ok(result)
}

pub fn constructed_fields(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    creator_meanings: &[Type],
    expected: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let invalid = || {
        crate::value::Reason::Host("invalid constructed field source".into())
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        work.nodes(1)?;
        work.proof(1)?;
        let body = program.bodies.get(site.0).ok_or_else(invalid)?;
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let Some(crate::mir::Statement::Assign(local, value)) = body
            .blocks
            .get(site.1)
            .and_then(|block| block.statements.get(site.2))
        else {
            return Err(invalid());
        };
        let (meaning, constructor, fields) =
            record_parts(value).ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        let actual = project_context(
            &body.locals.get(*local).ok_or_else(invalid)?.ty,
            body,
            shape,
            creator_meanings,
            &tables,
            &work,
        )?;
        let Type::Meaning { index, arguments } = &actual.0[0] else {
            return Err(invalid());
        };
        if *index != meaning
            || !super::resource::equal_current(&actual.0[0], expected, &work)?
        {
            return Err(invalid());
        }
        record_field_types(
            &tables,
            *index,
            arguments,
            constructor,
            fields.len(),
            &work,
        )
    })();
    result.map_err(|_| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, Into::into)
    })
}

/// Recognize only the compiler's unchanged inactive Lift/Marked copy.
pub fn outcome_passthrough(
    program: &crate::mir::Program,
    site: (usize, usize, usize),
    meter: &Rc<RunMeter>,
) -> Result<Option<(usize, usize, usize)>, crate::admission::RunError> {
    use crate::mir::{Rvalue, Statement, Terminator};
    let invalid = || crate::admission::RunError::InvalidReference {
        at: crate::admission::Locator::default(),
    };
    let body = program.bodies.get(site.0).ok_or_else(invalid)?;
    let block = body.blocks.get(site.1).ok_or_else(invalid)?;
    let Some(Statement::Assign(local, Rvalue::Use(value))) =
        block.statements.get(site.2)
    else {
        return Ok(None);
    };
    let node = *block.nodes.get(site.2).ok_or_else(invalid)?;
    let tables = program.tables.borrow();
    let source = match tables.nodes.get(node).map(|node| &node.kind) {
        Some(ir::Kind::Lift { value, .. }) => *value,
        Some(ir::Kind::Marked { left, .. }) => *left,
        _ => return Ok(None),
    };
    if types_equal(&tables.nodes[source].ty, &body.locals[*local].ty, meter)? {
        return Ok(None);
    }
    for (index, predecessor) in body.blocks.iter().enumerate() {
        meter.work(1)?;
        if predecessor.nodes.last() != Some(&node) {
            continue;
        }
        let Terminator::Switch {
            value: switched,
            cases,
            otherwise,
        } = &predecessor.terminator
        else {
            continue;
        };
        if switched != value {
            continue;
        }
        meter
            .work(u64::try_from(cases.len()).map_err(|_| {
                meter.refuse(crate::admission::RunBound::Work)
            })?)?;
        let inactive = match tables.nodes[node].kind {
            ir::Kind::Lift { .. } => *otherwise == Some(site.1),
            ir::Kind::Marked { .. } => {
                cases.get(1).is_some_and(|case| case.1 == site.1)
            }
            _ => false,
        };
        if inactive {
            return Ok(Some((source, *local, index)));
        }
    }
    Ok(None)
}

/// Validate every inactive constructor of an authentic compiler copy once.
/// Return the original and copied schemas; projected sources retain their identity.
pub fn outcome_copy_schema(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidInputReference {
        at: Locator {
            body: Some(site.0),
            block: Some(site.1),
            ..Locator::default()
        },
    };
    let (node, local, predecessor) =
        outcome_passthrough(program, site, meter)?.ok_or_else(invalid)?;
    let body = &program.bodies[site.0];
    let crate::mir::Terminator::Switch {
        cases, otherwise, ..
    } = &body.blocks[predecessor].terminator
    else {
        return Err(invalid());
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let tables = program.tables.borrow();
        let reason =
            || crate::value::Reason::Host("invalid outcome copy".into());
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(reason)?;
        let mut source = project_context(
            &tables.nodes[node].ty,
            body,
            shape,
            meanings,
            &tables,
            &work,
        )?;
        let mut target = project_context(
            &body.locals[local].ty,
            body,
            shape,
            meanings,
            &tables,
            &work,
        )?;
        let Type::Meaning { index, arguments } = &source.0[0] else {
            return Err(reason());
        };
        let mut selected = false;
        for (key, constructor) in tables
            .meanings
            .get(*index)
            .ok_or_else(reason)?
            .constructors
            .iter()
            .enumerate()
        {
            work.proof(
                u64::try_from(cases.len())
                    .map_err(|_| work.overflow())?
                    .saturating_add(1),
            )?;
            if cases
                .iter()
                .find_map(|(case, target)| (*case == key).then_some(*target))
                .or(*otherwise)
                != Some(site.1)
            {
                continue;
            }
            selected = true;
            let fields = record_field_types(
                &tables,
                *index,
                arguments,
                key,
                constructor.fields.len(),
                &work,
            )?;
            let _target = unchanged_record_fields(
                &tables,
                &fields,
                &target.0[0],
                *index,
                key,
                constructor.fields.len(),
                &work,
            )?;
        }
        if !selected {
            return Err(reason());
        }
        source.0.append(&mut target.0);
        Ok(source)
    })();
    result.map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))
}

fn unchanged_record_fields(
    tables: &ir::Tables,
    source: &Forest,
    result: &Type,
    meaning: usize,
    constructor: usize,
    count: usize,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    let invalid =
        || crate::value::Reason::Host("invalid native record output".into());
    let Type::Meaning { index, arguments } = result else {
        return Err(invalid());
    };
    if *index != meaning {
        return Err(invalid());
    }
    let fields = record_field_types(
        tables,
        *index,
        arguments,
        constructor,
        count,
        work,
    )?;
    if fields.0.len() != source.0.len() {
        return Err(invalid());
    }
    for (source, result) in source.0.iter().zip(&fields.0) {
        work.proof(1)?;
        if !super::resource::equal_current(source, result, work)? {
            return Err(invalid());
        }
    }
    Ok(fields)
}

fn sequence_element<'a>(
    ty: &'a Type,
    length: u64,
    prelude: &crate::value::Prelude,
    work: &super::resource::Work,
) -> Result<Option<&'a Type>, crate::value::Reason> {
    work.proof(1)?;
    match ty {
        Type::Array {
            element,
            length: expected,
        } => match &**expected {
            Type::Number(number) => {
                work.proof(
                    u64::try_from(number.bit_length().div_ceil(64))
                        .map_err(|_| work.overflow())?,
                )?;
                if number.to_u64() != Some(length) {
                    return Err(crate::value::Reason::Host(
                        "invalid mapped array extent".into(),
                    ));
                }
                Ok(Some(element))
            }
            Type::Parameter(_) | Type::Session(_) | Type::Sum(_) => Ok(None),
            _ => Err(crate::value::Reason::Host(
                "invalid mapped array length".into(),
            )),
        },
        Type::Meaning { index, arguments }
            if [prelude.vec, prelude.deque].contains(&Some(*index))
                && arguments.len() == 1 =>
        {
            Ok(Some(&arguments[0]))
        }
        _ => Err(crate::value::Reason::Host(
            "invalid mapped sequence schema".into(),
        )),
    }
}

/// Project only the runtime fields created by the selected Map operation.
pub fn mapped_output_fields(
    types: (&Type, &Type),
    invocation: &InvocationShape,
    record: Option<(usize, usize)>,
    length: u64,
    prelude: &crate::value::Prelude,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<Option<Forest>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let (input, result) = types;
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid mapped output layout".into())
        };
        let (mut input_fields, mut output_fields) =
            if let Some((meaning, constructor)) = record {
                if constructor != 0 {
                    return Err(invalid());
                }
                let Type::Meaning { index, arguments } = input else {
                    return Err(invalid());
                };
                let Type::Meaning {
                    index: output,
                    arguments: output_arguments,
                } = result
                else {
                    return Err(invalid());
                };
                if *index != meaning || *output != meaning {
                    return Err(invalid());
                }
                (
                    record_field_types(
                        tables,
                        meaning,
                        arguments,
                        constructor,
                        1,
                        &work,
                    )?,
                    record_field_types(
                        tables,
                        meaning,
                        output_arguments,
                        constructor,
                        1,
                        &work,
                    )?,
                )
            } else {
                let Some(input) =
                    sequence_element(input, length, prelude, &work)?
                else {
                    return Ok(None);
                };
                let Some(output) =
                    sequence_element(result, length, prelude, &work)?
                else {
                    return Ok(None);
                };
                (
                    super::resource::materialize(
                        input,
                        &[],
                        &[],
                        tables,
                        &work,
                        &mut Ok,
                    )?,
                    super::resource::materialize(
                        output,
                        &[],
                        &[],
                        tables,
                        &work,
                        &mut Ok,
                    )?,
                )
            };
        normalize_projected(&mut input_fields, tables, &work)?;
        normalize_projected(&mut output_fields, tables, &work)?;
        if invocation.parameters().len() != 1
            || !super::resource::equal_current(
                &input_fields.0[0],
                &invocation.parameters()[0],
                &work,
            )?
            || !super::resource::equal_current(
                &output_fields.0[0],
                invocation.result(),
                &work,
            )?
        {
            return Err(invalid());
        }
        Ok(Some(output_fields))
    })();
    result.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            Into::into,
        )
    })
}

pub fn filtered_output_element(
    types: (&Type, &Type),
    predicate: &InvocationShape,
    callback: NativeCallback,
    input_extent: u64,
    prelude: &crate::value::Prelude,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<Option<Forest>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let (input, result) = types;
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let checked = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid filtered output schema".into())
        };
        // Filter's predicate answers Bool; Sort's key feeds only its comparisons.
        if !matches!(callback, NativeCallback::Filter | NativeCallback::Sort) {
            return Err(invalid());
        }
        let Some(input) =
            sequence_element(input, input_extent, prelude, &work)?
        else {
            return Ok(None);
        };
        let Type::Meaning { index, arguments } = result else {
            return Err(invalid());
        };
        if ![prelude.vec, prelude.deque].contains(&Some(*index))
            || arguments.len() != 1
        {
            return Err(invalid());
        }
        let mut input = super::resource::materialize(
            input,
            &[],
            &[],
            tables,
            &work,
            &mut Ok,
        )?;
        let mut output = super::resource::materialize(
            &arguments[0],
            &[],
            &[],
            tables,
            &work,
            &mut Ok,
        )?;
        normalize_projected(&mut input, tables, &work)?;
        normalize_projected(&mut output, tables, &work)?;
        if !super::resource::equal_current(&input.0[0], &output.0[0], &work)?
            || predicate.parameters().len() != 1
            || !super::resource::equal_current(
                &input.0[0],
                &predicate.parameters()[0],
                &work,
            )?
            || (callback == NativeCallback::Filter
                && !matches!(predicate.result(), Type::Meaning {index, arguments}
                    if Some(*index) == prelude.bool && arguments.is_empty()))
        {
            return Err(invalid());
        }
        Ok(Some(output))
    })();
    checked.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            Into::into,
        )
    })
}

pub fn native_record_output_leaf(
    leaf: DefaultLeaf,
    input: &Type,
    result: &Type,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let checked = (|| {
        let invalid = || {
            crate::value::Reason::Host(
                "invalid native leaf record output".into(),
            )
        };
        let DefaultLeaf::Record {
            meaning,
            constructor,
        } = leaf
        else {
            return Err(invalid());
        };
        let Type::Meaning { index, arguments } = input else {
            return Err(invalid());
        };
        if *index != meaning {
            return Err(invalid());
        }
        let source = record_field_types(
            tables,
            meaning,
            arguments,
            constructor,
            0,
            &work,
        )?;
        let _output = unchanged_record_fields(
            tables,
            &source,
            result,
            meaning,
            constructor,
            0,
            &work,
        )?;
        Ok(())
    })();
    checked.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            Into::into,
        )
    })
}

pub fn native_record_output_value(
    value: &crate::value::Value,
    input: &Type,
    result: &Type,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let projected = (|| {
        let invalid =
            || crate::value::Reason::Host("invalid native record value".into());
        work.proof(1)?;
        let crate::value::Value::Record(record) = value else {
            return Err(invalid());
        };
        let Type::Meaning { index, arguments } = input else {
            return Err(invalid());
        };
        if *index != record.meaning {
            return Err(invalid());
        }
        let source = record_field_types(
            tables,
            *index,
            arguments,
            record.constructor,
            record.fields.len(),
            &work,
        )?;
        let _result = unchanged_record_fields(
            tables,
            &source,
            result,
            record.meaning,
            record.constructor,
            record.fields.len(),
            &work,
        )?;
        Ok(())
    })();
    projected.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            Into::into,
        )
    })
}

/// Native field-preserving output projection. General constructor matching
/// remains strict against the original input; only unused result arguments vary.
pub fn native_record_output_fields<'a>(
    program: &'a crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    creator_meanings: &[Type],
    input: &Type,
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<(Forest, &'a [crate::mir::Operand]), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let source = constructed_fields(
        program,
        shapes,
        site,
        creator_meanings,
        input,
        meter,
    )?;
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let projected = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid native record output".into())
        };
        let Some(crate::mir::Statement::Assign(_, value)) = program
            .bodies
            .get(site.0)
            .and_then(|body| body.blocks.get(site.1))
            .and_then(|block| block.statements.get(site.2))
        else {
            return Err(invalid());
        };
        let (meaning, constructor, operands) =
            record_parts(value).ok_or_else(invalid)?;
        let fields = unchanged_record_fields(
            &program.tables.borrow(),
            &source,
            result,
            meaning,
            constructor,
            operands.len(),
            &work,
        )?;
        Ok((fields, operands))
    })();
    projected.map_err(|_: crate::value::Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}

pub fn constructed_receiver(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    creator_meanings: &[Type],
    target: usize,
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid =
            || Reason::Host("invalid constructed receiver source".into());
        let creator = program.bodies.get(site.0).ok_or_else(invalid)?;
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if shape.source_node != creator.node {
            return Err(invalid());
        }
        let Some(crate::mir::Statement::Assign(local, value)) = creator
            .blocks
            .get(site.1)
            .and_then(|block| block.statements.get(site.2))
        else {
            return Err(invalid());
        };
        let (meaning, constructor, fields) =
            record_parts(value).ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        let declared = tables.meanings.get(meaning).ok_or_else(invalid)?;
        if declared.resource {
            return Ok(false);
        }
        let variant =
            declared.constructors.get(constructor).ok_or_else(invalid)?;
        if variant.fields.len() != fields.len() {
            return Err(invalid());
        }
        work.proof(u64::try_from(fields.len()).map_err(|_| work.overflow())?)?;
        let actual = project_context(
            &creator.locals.get(*local).ok_or_else(invalid)?.ty,
            creator,
            shape,
            creator_meanings,
            &tables,
            &work,
        )?;
        if !matches!(&actual.0[0],Type::Meaning {index,..} if *index==meaning) {
            return Err(invalid());
        }
        let receiver = program
            .receiver_contexts
            .get(target)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        work.allocation(1, 1, 0)?;
        let expected = super::resource::substitute_bindings(
            meanings
                .get(receiver.receiver_meaning)
                .ok_or_else(invalid)?,
            &[],
            &tables,
            &work,
        )?;
        let expected = Forest(alloc::vec![expected]);
        super::resource::equal_current(&actual.0[0], &expected.0[0], &work)
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, Into::into)
    })
}

pub fn receiver_openings<'a>(
    program: &crate::mir::Program,
    body: usize,
    meanings: &[Type],
    values: &[&'a crate::value::Value],
    meter: &Rc<RunMeter>,
) -> Result<
    Option<alloc::vec::Vec<(usize, &'a crate::value::Value)>>,
    crate::admission::RunError,
> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let invalid = || RunError::InvalidInputReference {
        at: Locator {
            body: Some(body),
            ..Locator::default()
        },
    };
    let context = program
        .receiver_contexts
        .get(body)
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    let ty = meanings.get(context.receiver_meaning).ok_or_else(invalid)?;
    let tables = program.tables.borrow();
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut receiver = Forest::default();
    let result = (|| {
        work.nodes(1)?;
        let ty = super::resource::substitute_bindings(ty, &[], &tables, &work)?;
        receiver.0.push(ty);
        let mut row =
            super::calls::receiver_row(receiver.0.pop().expect("one receiver"));
        let mut replacements = alloc::vec::Vec::new();
        let result = super::dispatch::unpack_borrowed(
            (values.len(), &|index| values[index]),
            0,
            (&row, &[]),
            (
                context.comparison == crate::mir::ReceiverComparison::Eq,
                context.comparison == crate::mir::ReceiverComparison::Cmp,
            ),
            &tables,
            &work,
            |index, value| {
                work.edges(1)?;
                replacements.push((index, value));
                Ok(())
            },
        );
        receiver
            .0
            .push(core::mem::replace(&mut row.receiver, Type::Unit));
        Ok::<_, Reason>(result?.then_some(replacements))
    })();
    result.map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))
}

/// Open the paired operand of a comparison row whose receiver was constructed
/// at the call, as `unpack_borrowed` does; `None` means the row is not entered.
pub fn constructed_pair<'a>(
    program: &crate::mir::Program,
    body: usize,
    meanings: &[Type],
    other: &'a crate::value::Value,
    meter: &Rc<RunMeter>,
) -> Result<Option<&'a crate::value::Value>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidInputReference {
        at: Locator {
            body: Some(body),
            ..Locator::default()
        },
    };
    let context = program
        .receiver_contexts
        .get(body)
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    let ty = meanings.get(context.receiver_meaning).ok_or_else(invalid)?;
    let tables = program.tables.borrow();
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        work.nodes(1)?;
        let receiver =
            Forest(alloc::vec![super::resource::substitute_bindings(
                ty,
                &[],
                &tables,
                &work
            )?]);
        super::dispatch::constructed_pair(other, &receiver.0[0], &tables, &work)
    })();
    result.map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))
}

/// Borrow a value only from this unchanged physical program's current state.
/// A prospective join must establish its own mapping before using this seam.
pub fn known_global<'a>(
    machine: &'a super::Machine,
    program: &crate::mir::Program,
    index: usize,
    meter: &Rc<RunMeter>,
) -> Result<Option<&'a crate::value::Value>, crate::admission::RunError> {
    meter.work(1)?;
    if !machine
        .program()
        .is_some_and(|current| core::ptr::eq(current, program))
        || index >= program.tables.borrow().definitions.len()
    {
        return Err(crate::admission::RunError::InvalidReference {
            at: crate::admission::Locator::default(),
        });
    }
    Ok(machine.globals.get(index).and_then(Option::as_ref))
}

/// All global operands of a body, for its finite constructor-flow state.
pub fn constructor_globals(
    program: &crate::mir::Program,
    index: usize,
    meter: &RunMeter,
) -> Result<alloc::vec::Vec<usize>, crate::admission::RunError> {
    let mut globals = alloc::vec::Vec::new();
    let mut failure = None;
    let mut operand = |operand: &crate::mir::Operand| {
        let result = (|| {
            meter.work(1)?;
            if let crate::mir::Operand::Global(index) = operand {
                meter.work(u64::try_from(globals.len()).map_err(|_| {
                    meter.refuse(crate::admission::RunBound::Work)
                })?)?;
                if !globals.contains(index) {
                    meter.edges(1)?;
                    globals.push(*index);
                }
            }
            Ok::<_, crate::admission::RunBound>(())
        })();
        if let Err(error) = result {
            failure = Some(error);
            return Err(crate::value::Reason::Budget);
        }
        Ok(None)
    };
    let result = (|| {
        for block in &program.bodies[index].blocks {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
        }
        Ok::<_, crate::value::Reason>(())
    })();
    result.map_err(|_| {
        failure.map_or_else(
            || crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            },
            Into::into,
        )
    })?;
    Ok(globals)
}

/// A read may run a lazy initializer, whose writes invalidate constructor facts.
pub fn may_initialize(
    program: &crate::mir::Program,
    statement: Option<&crate::mir::Statement>,
    terminator: &crate::mir::Terminator,
    meter: &RunMeter,
) -> Result<bool, crate::admission::RunError> {
    let mut found = false;
    let mut failure = None;
    let mut operand = |operand: &crate::mir::Operand| {
        if let Err(error) = meter.work(1) {
            failure = Some(crate::admission::RunError::from(error));
            return Err(crate::value::Reason::Budget);
        }
        if let crate::mir::Operand::Global(index) = operand {
            found |= program.globals.get(*index).copied().flatten().is_some();
        }
        Ok(None)
    };
    let result = if let Some(statement) = statement {
        super::globals::in_statement(statement, &mut operand)
    } else {
        super::globals::in_terminator(terminator, &mut operand)
    };
    result.map_err(|_| {
        failure.unwrap_or_else(|| {
            crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            }
        })
    })?;
    Ok(found)
}

/// Whether this statement, or with `None` the terminator, reads `definition`.
/// The step runs an unset global's initializer before any such read and stores it.
pub fn reads_global(
    statement: Option<&crate::mir::Statement>,
    terminator: &crate::mir::Terminator,
    definition: usize,
    meter: &RunMeter,
) -> Result<bool, crate::admission::RunError> {
    let mut visited = 0u64;
    let mut visit = |operand: &crate::mir::Operand| {
        visited += 1;
        Ok::<_,crate::value::Reason>(matches!(operand,crate::mir::Operand::Global(index) if *index==definition).then_some(definition))
    };
    let found = match statement {
        Some(statement) => super::globals::in_statement(statement, &mut visit),
        None => super::globals::in_terminator(terminator, &mut visit),
    }
    .map_err(|_| crate::admission::RunError::InvalidReference {
        at: crate::admission::Locator::default(),
    })?;
    meter.work(visited)?;
    Ok(found.is_some())
}

pub fn remaining_invocation(
    shape: &InvocationShape,
    applied: usize,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<InvocationShape, crate::admission::RunError> {
    shape
        .remainder(
            applied,
            tables,
            &super::resource::Work::bounded(Rc::clone(meter)),
        )
        .map_err(|_| {
            meter.exhausted().map_or_else(
                || crate::admission::RunError::InvalidInputReference {
                    at: crate::admission::Locator::default(),
                },
                Into::into,
            )
        })
}

pub fn supplied_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    body_index: usize,
    meanings: &[Type],
    filled: usize,
    invocation: &InvocationShape,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid =
            || Reason::Host("invalid supplied callable context".into());
        let body = program.bodies.get(body_index).ok_or_else(invalid)?;
        let shape = shapes
            .get(body_index)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if shape.source_node != body.node
            || filled > body.arity
            || meanings.len()
                != work.sum(body.hidden.len(), shape.parameters.len())?
        {
            return Err(invalid());
        }
        let tables = program.tables.borrow();
        work.allocation(1, meanings.len(), meanings.len())?;
        let mut copied = Forest::default();
        for ty in meanings {
            let mut ty = super::resource::materialize(
                ty,
                &[],
                &[],
                &tables,
                &work,
                &mut Ok,
            )?;
            copied.0.append(&mut ty.0);
        }
        if shape.parameters.is_empty() {
            return Ok(copied);
        }
        if let Some(explicit) = invocation
            .instantiation
            .as_ref()
            .filter(|explicit| shape.owner == Some(explicit.target))
        {
            apply_instantiation(
                body,
                shape,
                &mut copied,
                explicit,
                &tables,
                &work,
            )?;
        }
        // The incoming graph projection already owns any validated own-prefix
        // specialization; further supply preserves it like checked_meanings.
        let actual = invocation.callable(&work, &tables)?;
        specialize_meanings(
            (body, shape),
            &mut copied,
            &actual.0[0],
            filled,
            &tables,
            body.hidden.len(),
            &work,
        )?;
        Ok(copied)
    })();
    result.map_err(|_: Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator {
                    body: Some(body_index),
                    ..Locator::default()
                },
            },
            Into::into,
        )
    })
}

enum SpecializationError {
    ShapeMismatch,
    Reason(crate::value::Reason),
}

impl From<crate::value::Reason> for SpecializationError {
    fn from(reason: crate::value::Reason) -> Self {
        Self::Reason(reason)
    }
}

impl From<SpecializationError> for crate::value::Reason {
    fn from(error: SpecializationError) -> Self {
        match error {
            SpecializationError::ShapeMismatch => {
                Self::Host("checked callable shape mismatch".into())
            }
            SpecializationError::Reason(reason) => reason,
        }
    }
}

fn specialize_meanings(
    (body, shape): (&crate::mir::Body, &crate::compile::admission::BodyShape),
    meanings: &mut Forest,
    actual: &Type,
    filled: usize,
    tables: &ir::Tables,
    from: usize,
    work: &super::resource::Work,
) -> Result<(), SpecializationError> {
    use crate::value::Reason;
    let mut callable = shape
        .callable
        .0
        .first()
        .ok_or_else(|| Reason::Host("missing checked callable".into()))?;
    for _ in 0..filled {
        work.proof(1)?;
        let Type::Function { result, .. } = callable else {
            return Err(
                Reason::Host("invalid checked filled callable".into()).into()
            );
        };
        callable = result;
    }
    let pattern =
        project_context(callable, body, shape, &meanings.0, tables, work)?;
    let mut actual = super::resource::materialize(
        actual,
        &[],
        &[],
        tables,
        &work.independent(),
        &mut Ok,
    )?;
    normalize_projected(&mut actual, tables, work)?;
    let mut bindings = alloc::vec::Vec::new();
    if !super::resource::matches(
        &pattern.0[0],
        &actual.0[0],
        &mut bindings,
        work,
    )? {
        return Err(SpecializationError::ShapeMismatch);
    }
    let mut projected = Forest::default();
    let parts = meanings.0.get(from..).ok_or_else(|| {
        Reason::Host("invalid witness specialization range".into())
    })?;
    work.edges(parts.len())?;
    for ty in parts {
        let mut copied =
            super::resource::materialize_borrowed(ty, &bindings, tables, work)?;
        projected.0.append(&mut copied.0);
    }
    while meanings.0.len() > from {
        drop(Forest(alloc::vec![meanings
            .0
            .pop()
            .expect("specialized witness")]));
    }
    meanings.0.append(&mut projected.0);
    Ok(())
}

/// Scratch witnesses for one actual closure. Missing checked suffixes stay open
/// until actual callable evidence binds them; no caller frame supplies captures.
pub fn closure_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    closure: &crate::value::Closure,
    expected: Option<&Type>,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(closure.body),
        ..Locator::default()
    };
    let invalid = || RunError::InvalidInputReference { at };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = closure_meanings(program, shapes, closure, expected, &work);
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or_else(invalid, |bound| RunError::LimitExceeded { bound, at })
    })
}

/// Materialize the actual callable expectation for borrowed Value-edge matching.
pub fn invocation_callable(
    invocation: &InvocationShape,
    tables: &ir::Tables,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    invocation.callable(&work, tables).map_err(|_: Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidReference {
                at: Locator::default(),
            },
            |bound| RunError::LimitExceeded {
                bound,
                at: Locator::default(),
            },
        )
    })
}

fn closure_meanings(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    closure: &crate::value::Closure,
    expected: Option<&Type>,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    use crate::value::Reason;
    work.nodes(1)?;
    let bad = || Reason::Host("invalid closure context".into());
    let body = program.bodies.get(closure.body).ok_or_else(bad)?;
    let shape = shapes
        .get(closure.body)
        .and_then(Option::as_ref)
        .ok_or_else(bad)?;
    let prefix = body.hidden.len();
    let total = work.sum(prefix, shape.parameters.len())?;
    if shape.source_node != body.node
        || closure.captures.len() != body.captures
        || shape.captures.0.len() != body.captures
        || closure.filled.len() > body.arity
        || (closure.meanings.len() != prefix && closure.meanings.len() != total)
    {
        return Err(bad());
    }
    let tables = program.tables.borrow();
    for guard in &closure.guards {
        work.nodes(1)?;
        work.proof(1)?;
        if tables.entries.get(guard.entry).is_none() {
            return Err(bad());
        }
        predicate_references(&guard.predicate, &tables, work)?;
        for (_, meaning) in guard.witnesses.iter() {
            work.proof(1)?;
            type_references(meaning.as_type(), &tables, work)?;
        }
    }
    let mut meanings = Forest::default();
    work.edges(total)?;
    for ty in &closure.meanings {
        type_references(ty, &tables, work)?;
        let mut copied =
            super::resource::materialize(ty, &[], &[], &tables, work, &mut Ok)?;
        meanings.0.append(&mut copied.0);
    }
    if meanings.0.len() == prefix {
        for parameter in &shape.parameters {
            work.nodes(1)?;
            meanings.0.push(Type::Parameter(*parameter));
        }
    }
    let context = program
        .receiver_contexts
        .get(closure.body)
        .and_then(Option::as_ref);
    if let Some(context) = context {
        context_witnesses(Some(&shape.roles), context, &meanings.0, &|units| {
            work.proof(units).map_err(|_| {
                crate::admission::RunError::from(
                    crate::admission::RunBound::Work,
                )
            })
        })
        .map_err(|_| bad())?;
    }
    if let Some(result) =
        context.and_then(|context| context.protocol_result.as_ref())
    {
        let mut projected =
            super::calls::peel_protocol_result(&mut meanings, result, work)?;
        meanings.0[result.meaning] = projected.0.pop().ok_or_else(bad)?;
    }
    if let Some(context) = context {
        // An actual closure runs with its own meanings, and the VM projects
        // each adapter call's context from these hidden witnesses: the
        // receiver and the peeled callable result. An unresolved one would
        // fault there, after earlier effects.
        let projected = core::iter::once(context.receiver_meaning).chain(
            context
                .protocol_result
                .as_ref()
                .map(|result| result.meaning),
        );
        for position in projected {
            let witness = meanings.0.get(position).ok_or_else(bad)?;
            if !super::resource::concrete(witness, work)? {
                return Err(bad());
            }
        }
    }
    if let Some(expected) = expected {
        specialize_meanings(
            (body, shape),
            &mut meanings,
            expected,
            closure.filled.len(),
            &tables,
            0,
            work,
        )?;
    }
    Ok(meanings)
}

/// Stream actual closure-owned values with their original projected place types.
pub fn visit_closure_parts<'a>(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    closure: &'a crate::value::Closure,
    meanings: &[Type],
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        &'a crate::value::Value,
        Forest,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(closure.body),
        ..Locator::default()
    };
    let invalid = || RunError::InvalidInputReference { at };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let project = |ty: &Type| {
        let result = (|| {
            let body = program
                .bodies
                .get(closure.body)
                .ok_or_else(|| Reason::Host("invalid closure body".into()))?;
            let shape = shapes
                .get(closure.body)
                .and_then(Option::as_ref)
                .ok_or_else(|| Reason::Host("missing closure shape".into()))?;
            project_context(
                ty,
                body,
                shape,
                meanings,
                &program.tables.borrow(),
                &work,
            )
        })();
        result.map_err(|_: Reason| {
            meter.exhausted().map_or_else(invalid, |bound| {
                RunError::LimitExceeded { bound, at }
            })
        })
    };
    let shape = shapes
        .get(closure.body)
        .and_then(Option::as_ref)
        .ok_or_else(invalid)?;
    if shape.captures.0.len() != closure.captures.len() {
        return Err(invalid());
    }
    for (value, ty) in closure.captures.iter().zip(&shape.captures.0) {
        meter.work(1)?;
        visit(value, project(ty)?)?;
    }
    let mut callable = shape.callable.0.first().ok_or_else(invalid)?;
    for value in &closure.filled {
        meter.work(1)?;
        let Type::Function { parameter, result } = callable else {
            return Err(invalid());
        };
        visit(value, project(parameter)?)?;
        callable = result;
    }
    Ok(())
}

/// Original remaining callable syntax, without inventing an invocation context.
pub fn closure_callable(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    closure: &crate::value::Closure,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let meanings = closure_meanings(program, shapes, closure, None, &work)?;
        let body = &program.bodies[closure.body];
        let shape = shapes[closure.body].as_ref().expect("validated shape");
        let mut callable = &shape.callable.0[0];
        for _ in &closure.filled {
            work.proof(1)?;
            let Type::Function { result, .. } = callable else {
                return Err(crate::value::Reason::Host(
                    "invalid remaining callable".into(),
                ));
            };
            callable = result;
        }
        project_context(
            callable,
            body,
            shape,
            &meanings.0,
            &program.tables.borrow(),
            &work,
        )
    })();
    result.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || crate::admission::RunError::InvalidInputReference {
                at: crate::admission::Locator {
                    body: Some(closure.body),
                    ..crate::admission::Locator::default()
                },
            },
            crate::admission::RunError::from,
        )
    })
}

/// The remaining zero/one-spot convention of an authenticated retained root.
/// Arity is decided before any supplied value is inspected.
pub fn root_application(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    root: &crate::value::Value,
    supplied: bool,
    meter: &Rc<RunMeter>,
) -> Result<Option<InvocationShape>, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Value,
    };
    let Value::Function(function) = root else {
        return if supplied {
            Err(RunError::InputArity { spots: 0 })
        } else {
            Ok(None)
        };
    };
    meter.work(1)?;
    let body = program.bodies.get(function.body).ok_or_else(|| {
        RunError::InvalidReference {
            at: Locator::default(),
        }
    })?;
    let spots =
        body.arity
            .checked_sub(function.filled.len())
            .ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?;
    if spots != usize::from(supplied) {
        return Err(RunError::InputArity { spots });
    }
    let callable = closure_callable(program, shapes, function, meter)?;
    if supplied {
        Ok(Some(input_application(
            &callable.0[0],
            &program.tables.borrow(),
            meter,
        )?))
    } else {
        Ok(Some(callable_expectation(&callable.0[0], meter)?))
    }
}

/// Scoped scratch equations for retained callable prototypes. A solution is
/// consistency evidence only; invocation and creator authority stay separate.
#[derive(Clone, Copy)]
enum PrototypeNamespace {
    Formal(usize),
    Image(usize),
    Solved,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProofStep {
    Choice(usize),
    Discovering,
    NumericPending,
    Compatible,
    Contradiction,
}
pub struct Prototype<'a> {
    subst: crate::types::Subst,
    variables: alloc::vec::Vec<(usize, bool, usize, bool, crate::types::Var)>,
    next_scope: usize,
    sessions: alloc::vec::Vec<(usize, bool)>,
    retained: alloc::vec::Vec<(*const crate::value::Closure, usize)>,
    images: alloc::vec::Vec<(usize, usize, usize)>,
    obligations: alloc::vec::Vec<(
        &'a crate::value::Value,
        crate::types::SourceTypes,
        usize,
    )>,
    meter: Rc<RunMeter>,
}
impl<'a> Prototype<'a> {
    pub(crate) fn new(meter: Rc<RunMeter>) -> Result<Self, RunBound> {
        meter.nodes(7)?;
        Ok(Self {
            subst: crate::types::Subst::default(),
            variables: alloc::vec::Vec::new(),
            next_scope: 1,
            sessions: alloc::vec::Vec::new(),
            retained: alloc::vec::Vec::new(),
            images: alloc::vec::Vec::new(),
            obligations: alloc::vec::Vec::new(),
            meter,
        })
    }
    fn replay(
        &mut self,
        operation: impl FnOnce(
            &mut Self,
        )
            -> Result<ProofStep, crate::admission::RunError>,
    ) -> Result<ProofStep, crate::admission::RunError> {
        self.meter.work(6)?;
        let lengths = (
            self.variables.len(),
            self.sessions.len(),
            self.retained.len(),
            self.images.len(),
            self.obligations.len(),
            self.next_scope,
        );
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let copied = self
            .subst
            .copied_using(&mut crate::types::TypeWork::bounded(&mut charge))
            .map_err(|_| self.limit())?;
        let baseline = core::mem::replace(&mut self.subst, copied);
        let result = operation(self);
        // No early return after entering replay: even exhausted quotas restore
        // the sole baseline and retire all appended owners before the trial.
        let trial = core::mem::replace(&mut self.subst, baseline);
        self.obligations.truncate(lengths.4);
        self.images.truncate(lengths.3);
        self.retained.truncate(lengths.2);
        self.sessions.truncate(lengths.1);
        self.variables.truncate(lengths.0);
        self.next_scope = lengths.5;
        drop(trial);
        result
    }
    fn search(
        &mut self,
        mut branch: impl FnMut(
            &mut Self,
            &[usize],
            u64,
            u64,
        )
            -> Result<ProofStep, crate::admission::RunError>,
    ) -> Result<bool, crate::admission::RunError> {
        self.charge(2, 1, 1)?;
        let mut pending = alloc::collections::VecDeque::new();
        pending.push_back((alloc::vec::Vec::new(), 0u64));
        let mut allowance = 1u64;
        while !pending.is_empty() {
            let count = pending.len();
            for _ in 0..count {
                self.meter.work(1)?;
                let (prefix, position) =
                    pending.pop_front().expect("round entry");
                match self.replay(|proof| {
                    branch(proof, &prefix, position, allowance)
                })? {
                    ProofStep::Compatible => return Ok(true),
                    ProofStep::Contradiction => {}
                    ProofStep::Choice(count) => {
                        for choice in 0..count {
                            let extent = prefix
                                .len()
                                .checked_add(1)
                                .ok_or_else(|| self.limit())?;
                            self.charge(
                                1,
                                extent
                                    .checked_add(1)
                                    .ok_or_else(|| self.limit())?,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            let mut child =
                                alloc::vec::Vec::with_capacity(extent);
                            child.extend_from_slice(&prefix);
                            child.push(choice);
                            pending.push_back((child, 0));
                        }
                    }
                    step @ (ProofStep::Discovering
                    | ProofStep::NumericPending) => {
                        let next = if step == ProofStep::NumericPending {
                            position
                                .checked_add(1)
                                .ok_or_else(|| self.limit())?
                        } else {
                            position
                        };
                        // Replayed structural work and numeric prefix scans are paid
                        // again. New choices cannot starve siblings in this round.
                        self.meter.edges(1)?;
                        pending.push_back((prefix, next));
                    }
                }
            }
            allowance = allowance.saturating_mul(2);
        }
        Ok(false)
    }
    fn invalid() -> crate::admission::RunError {
        crate::admission::RunError::InvalidInputReference {
            at: crate::admission::Locator::default(),
        }
    }
    fn limit(&self) -> crate::admission::RunError {
        self.meter
            .exhausted()
            .unwrap_or_else(|| self.meter.refuse(RunBound::Work))
            .into()
    }
    fn charge(
        &self,
        nodes: usize,
        edges: usize,
        work: u64,
    ) -> Result<(), crate::admission::RunError> {
        self.meter
            .reserve(crate::admission::Charges {
                nodes,
                edges,
                work,
                ..Default::default()
            })
            .map_err(Into::into)
    }
    fn variable(
        &mut self,
        scope: usize,
        formal: bool,
        id: usize,
        number: bool,
    ) -> Result<crate::types::Var, crate::admission::RunError> {
        let mut scope = scope;
        if !formal {
            for &(source, parameter, retained) in &self.images {
                self.meter.work(1)?;
                if source == scope && parameter == id {
                    scope = retained;
                    break;
                }
            }
        }
        for &(known, namespace, parameter, kind, var) in &self.variables {
            self.meter.work(1)?;
            if (known, namespace, parameter) == (scope, formal, id) {
                if kind != number {
                    return Err(Self::invalid());
                }
                return Ok(var);
            }
        }
        self.meter.edges(1)?;
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let var = self
            .subst
            .fresh_using(&mut crate::types::TypeWork::bounded(&mut charge))
            .map_err(|_| self.limit())?;
        self.variables.push((scope, formal, id, number, var));
        Ok(var)
    }
    fn nominal(
        &self,
        tag: &str,
        index: Option<usize>,
        arguments: &mut crate::types::SourceTypes,
    ) -> Result<crate::types::Type, crate::admission::RunError> {
        // These private symbols encode physical table identity, never labels.
        self.charge(
            1,
            tag.len(),
            u64::try_from(tag.len()).map_err(|_| self.limit())?,
        )?;
        let origin = index
            .map_or(crate::resolve::Origin::This, crate::resolve::Origin::Line);
        Ok(crate::types::Type::Named {
            name: crate::types::TypeName {
                origin,
                name: tag.into(),
            },
            arguments: core::mem::take(&mut arguments.0),
        })
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one explicit-stack conversion; each arm is one type former"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn convert(
        &mut self,
        root: &Type,
        namespace: PrototypeNamespace,
        number: bool,
        tables: &ir::Tables,
    ) -> Result<crate::types::SourceTypes, crate::admission::RunError> {
        use crate::types::{SourceTypes, Type as S};
        enum Job<'a> {
            Read(&'a Type, bool),
            Build(&'a Type, bool, usize),
        }
        self.charge(2, 1, 1)?;
        let mut pending = alloc::vec![Job::Read(root, number)];
        let mut built = SourceTypes::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(ty, number) => {
                    self.charge(1, 1, 1)?;
                    match ty {
                        Type::Parameter(id) => {
                            let var = match namespace {
                                PrototypeNamespace::Formal(scope) => {
                                    self.variable(scope, true, *id, number)?
                                }
                                PrototypeNamespace::Image(scope) => {
                                    self.variable(scope, false, *id, number)?
                                }
                                PrototypeNamespace::Solved => {
                                    let var = crate::types::Var(
                                        u32::try_from(*id)
                                            .map_err(|_| Self::invalid())?,
                                    );
                                    let mut known = false;
                                    for &(_, _, _, kind, prior) in
                                        &self.variables
                                    {
                                        self.meter.work(1)?;
                                        if prior == var {
                                            if kind != number {
                                                return Err(Self::invalid());
                                            }
                                            known = true;
                                            break;
                                        }
                                    }
                                    if !known {
                                        return Err(Self::invalid());
                                    }
                                    var
                                }
                            };
                            built.0.push(S::Var(var));
                        }
                        Type::Session(id) => {
                            let mut known = false;
                            for &(prior, kind) in &self.sessions {
                                self.meter.work(1)?;
                                if prior == *id {
                                    if kind != number {
                                        return Err(Self::invalid());
                                    }
                                    known = true;
                                    break;
                                }
                            }
                            if !known {
                                self.meter.edges(1)?;
                                self.sessions.push((*id, number));
                            }
                            let fixed = tables
                                .session_meanings
                                .get(*id)
                                .ok_or_else(Self::invalid)?;
                            if let Some(fixed) = fixed {
                                pending.push(Job::Read(fixed, number));
                            } else {
                                self.charge(1, 32, 32)?;
                                built.0.push(S::Rigid(alloc::format!(
                                    "session{id}"
                                )));
                            }
                        }
                        Type::Number(value) if number => {
                            let limbs = value.bit_length() / 64 + 1;
                            self.charge(
                                1,
                                limbs,
                                u64::try_from(limbs)
                                    .map_err(|_| self.limit())?,
                            )?;
                            built.0.push(S::Number(value.clone()));
                        }
                        Type::Unit if !number => built.0.push(S::Unit),
                        Type::Array { element, length } if !number => {
                            self.charge(0, 3, 3)?;
                            pending.push(Job::Build(ty, false, 2));
                            pending.push(Job::Read(length, true));
                            pending.push(Job::Read(element, false));
                        }
                        Type::Function { parameter, result } if !number => {
                            self.charge(0, 3, 3)?;
                            pending.push(Job::Build(ty, false, 2));
                            pending.push(Job::Read(result, false));
                            pending.push(Job::Read(parameter, false));
                        }
                        Type::Not(inner) if !number => {
                            self.charge(0, 2, 2)?;
                            pending.push(Job::Build(ty, false, 1));
                            pending.push(Job::Read(inner, false));
                        }
                        Type::Meaning { index, arguments } if !number => {
                            let meaning = tables
                                .meanings
                                .get(*index)
                                .ok_or_else(Self::invalid)?;
                            if meaning.parameter_kinds.len()
                                != meaning.parameters.len()
                                || meaning.parameters.len() != arguments.len()
                            {
                                return Err(Self::invalid());
                            }
                            let n = arguments.len();
                            let extent =
                                n.checked_add(1).ok_or_else(|| self.limit())?;
                            self.charge(
                                0,
                                extent,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            pending.push(Job::Build(ty, false, n));
                            for (part, is_type) in arguments
                                .iter()
                                .zip(&meaning.parameter_kinds)
                                .rev()
                            {
                                pending.push(Job::Read(part, !is_type));
                            }
                        }
                        Type::Tuple(parts)
                        | Type::Packed(parts)
                        | Type::All(parts)
                        | Type::Sum(parts)
                            if !number || matches!(ty, Type::Sum(_)) =>
                        {
                            let n = parts.len();
                            let extent =
                                n.checked_add(1).ok_or_else(|| self.limit())?;
                            self.charge(
                                0,
                                extent,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            pending.push(Job::Build(ty, number, n));
                            for part in parts.iter().rev() {
                                pending.push(Job::Read(part, number));
                            }
                        }
                        _ => return Err(Self::invalid()),
                    }
                }
                Job::Build(ty, number, n) => {
                    self.charge(
                        1,
                        n,
                        u64::try_from(n).map_err(|_| self.limit())?,
                    )?;
                    let mut parts =
                        SourceTypes(built.0.split_off(built.0.len() - n));
                    let result = match ty {
                        Type::Array { .. } | Type::Function { .. } => {
                            self.charge(2, 2, 2)?;
                            let second = alloc::boxed::Box::new(
                                parts.0.pop().expect("second child"),
                            );
                            let first = alloc::boxed::Box::new(
                                parts.0.pop().expect("first child"),
                            );
                            if matches!(ty, Type::Array { .. }) {
                                S::Array {
                                    element: first,
                                    length: second,
                                }
                            } else {
                                S::Function {
                                    parameter: first,
                                    result: second,
                                }
                            }
                        }
                        Type::Tuple(_) => {
                            S::Tuple(core::mem::take(&mut parts.0))
                        }
                        Type::Packed(_) => {
                            S::Either(core::mem::take(&mut parts.0))
                        }
                        Type::Sum(_) if number => {
                            S::Sum(core::mem::take(&mut parts.0))
                        }
                        Type::Meaning { index, .. } => {
                            self.nominal("meaning", Some(*index), &mut parts)?
                        }
                        Type::All(_) => {
                            self.nominal("all", None, &mut parts)?
                        }
                        Type::Not(_) => {
                            self.nominal("not", None, &mut parts)?
                        }
                        Type::Sum(_) => {
                            self.nominal("alternatives", None, &mut parts)?
                        }
                        _ => unreachable!("scheduled constructor"),
                    };
                    built.0.push(result);
                }
            }
        }
        Ok(built)
    }
    fn source_schema(
        &mut self,
        root: &Type,
        scope: usize,
        tables: &ir::Tables,
    ) -> Result<crate::types::SourceTypes, crate::admission::RunError> {
        self.convert(root, PrototypeNamespace::Image(scope), false, tables)
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one proof step: collect the sources, class them, then freeze them in order"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn freeze_sources(
        &mut self,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        prefix: &[usize],
    ) -> Result<ProofStep, crate::admission::RunError> {
        use crate::types::{Type as S, Var};
        self.charge(2, 0, 1)?;
        let mut sources: alloc::vec::Vec<(usize, Var, bool)> =
            alloc::vec::Vec::new();
        let mut pending = alloc::vec::Vec::new();
        for (_, _, source) in schemas {
            self.meter.edges(1)?;
            pending.push(&source.0[0]);
            while let Some(part) = pending.pop() {
                self.meter.work(1)?;
                match part {
                    S::Var(var) => {
                        let mut known = false;
                        for &(_, prior, _) in &sources {
                            self.meter.work(1)?;
                            if prior == *var {
                                known = true;
                                break;
                            }
                        }
                        if known {
                            continue;
                        }
                        let mut origin = None;
                        for &(scope, formal, _, number, prior) in
                            &self.variables
                        {
                            self.meter.work(1)?;
                            if prior == *var && !formal {
                                origin = Some((scope, number));
                                break;
                            }
                        }
                        let (origin, number) =
                            origin.ok_or_else(Self::invalid)?;
                        self.meter.edges(1)?;
                        sources.push((origin, *var, number));
                    }
                    S::Array { element, length }
                    | S::Function {
                        parameter: element,
                        result: length,
                    } => {
                        self.charge(0, 2, 2)?;
                        pending.push(length);
                        pending.push(element);
                    }
                    S::Tuple(parts)
                    | S::Either(parts)
                    | S::Sum(parts)
                    | S::Named {
                        arguments: parts, ..
                    } => {
                        self.charge(
                            0,
                            parts.len(),
                            u64::try_from(parts.len())
                                .map_err(|_| self.limit())?,
                        )?;
                        pending.extend(parts.iter().rev());
                    }
                    S::Unit | S::Number(_) | S::Rigid(_) => {}
                    _ => return Err(Self::invalid()),
                }
            }
        }
        self.meter.nodes(1)?;
        let mut classes: alloc::vec::Vec<(usize, Var, Var)> =
            alloc::vec::Vec::new();
        for &(origin, var, number) in &sources {
            self.meter.work(1)?;
            if number {
                continue;
            }
            let meter = Rc::clone(&self.meter);
            let mut charge = |nodes, edges, work| {
                meter
                    .reserve(crate::admission::Charges {
                        nodes,
                        edges,
                        work,
                        ..Default::default()
                    })
                    .map_err(|_| ())
            };
            let applied = self
                .subst
                .apply_using(
                    &S::Var(var),
                    &mut crate::types::TypeWork::bounded(&mut charge),
                )
                .map_err(|_| self.limit())?;
            let S::Var(representative) = &applied.0[0] else {
                return Ok(ProofStep::Contradiction);
            };
            for &(prior, _, class) in &classes {
                self.meter.work(1)?;
                if prior == origin && class == *representative {
                    return Ok(ProofStep::Contradiction);
                }
            }
            self.meter.edges(1)?;
            classes.push((origin, var, *representative));
        }
        for (index, &(_, source, representative)) in classes.iter().enumerate()
        {
            let mut known = false;
            for &(_, _, prior) in &classes[..index] {
                self.meter.work(1)?;
                if prior == representative {
                    known = true;
                    break;
                }
            }
            if known {
                continue;
            }
            self.charge(1, 32, 32)?;
            let rigid = S::Rigid(alloc::format!("image{}", source.0));
            if !self.equation(&S::Var(representative), &rigid)? {
                return Ok(ProofStep::Contradiction);
            }
        }
        // Original numeric variables can already denote sums. Assign their
        // identities, leaving the original equations to prove those sums.
        self.meter.nodes(2)?;
        let mut groups: alloc::vec::Vec<Var> = alloc::vec::Vec::new();
        let mut assigned = alloc::vec::Vec::new();
        let mut cursor = 0;
        for &(origin, var, number) in &sources {
            self.meter.work(1)?;
            if !number {
                continue;
            }
            self.meter.nodes(1)?;
            let mut options = alloc::vec::Vec::new();
            for group in 0..groups.len() {
                self.meter.work(1)?;
                let mut occupied = false;
                for &(prior, prior_group) in &assigned {
                    self.meter.work(1)?;
                    if prior == origin && prior_group == group {
                        occupied = true;
                        break;
                    }
                }
                if !occupied {
                    self.meter.edges(1)?;
                    options.push(group);
                }
            }
            let choice = if options.is_empty() {
                0
            } else {
                let count =
                    options.len().checked_add(1).ok_or_else(|| self.limit())?;
                let Some(&choice) = prefix.get(cursor) else {
                    return Ok(ProofStep::Choice(count));
                };
                cursor += 1;
                if choice >= count {
                    return Ok(ProofStep::Contradiction);
                }
                choice
            };
            let group = if choice == 0 {
                self.meter.edges(1)?;
                let group = groups.len();
                groups.push(var);
                group
            } else {
                options[choice - 1]
            };
            self.meter.edges(1)?;
            assigned.push((origin, group));
            self.charge(1, 32, 32)?;
            let rigid = S::Rigid(alloc::format!("image{}", groups[group].0));
            if !self.equation(&S::Var(var), &rigid)? {
                return Ok(ProofStep::Contradiction);
            }
        }
        Ok(ProofStep::Compatible)
    }
    fn equation(
        &mut self,
        left: &crate::types::Type,
        right: &crate::types::Type,
    ) -> Result<bool, crate::admission::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        self.subst
            .unify_using(
                left,
                right,
                &mut crate::types::TypeWork::bounded(&mut charge),
            )
            .map_err(|_| self.limit())
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one ordered projection of a retained closure's images"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn retained_images(
        &mut self,
        closure: &crate::value::Closure,
        body: &crate::mir::Body,
        shape: &crate::compile::admission::BodyShape,
        meanings: &[Type],
        scope: usize,
        tables: &ir::Tables,
    ) -> Result<(), crate::admission::RunError> {
        let mut retained = None;
        for &(prior, index) in &self.retained {
            self.meter.work(1)?;
            if core::ptr::eq(prior, closure) {
                retained = Some(index);
                break;
            }
        }
        let retained = if let Some(index) = retained {
            index
        } else {
            let index = self.next_scope;
            self.next_scope =
                self.next_scope.checked_add(1).ok_or_else(|| self.limit())?;
            self.meter.edges(1)?;
            self.retained.push((closure, index));
            index
        };
        let (own, local_hidden) = match shape.owner {
            Some(ir::InstantiationTarget::Definition(index)) => (
                tables
                    .definitions
                    .get(index)
                    .ok_or_else(Self::invalid)?
                    .parameters
                    .as_slice(),
                &[][..],
            ),
            Some(ir::InstantiationTarget::Slot(slot)) => (
                tables
                    .slots
                    .get(slot)
                    .ok_or_else(Self::invalid)?
                    .parameters
                    .as_slice(),
                &[][..],
            ),
            None => match &tables
                .nodes
                .get(shape.source_node)
                .ok_or_else(Self::invalid)?
                .kind
            {
                ir::Kind::Function {
                    parameters, hidden, ..
                } => (parameters.as_slice(), hidden.as_slice()),
                _ => (&[][..], &[][..]),
            },
        };
        let work = super::resource::Work::bounded(Rc::clone(&self.meter));
        for id in body
            .hidden
            .iter()
            .chain(shape.parameters.iter().take(shape.creator))
        {
            let scans = own
                .len()
                .checked_add(local_hidden.len())
                .ok_or_else(|| self.limit())?;
            self.meter
                .work(u64::try_from(scans).map_err(|_| self.limit())?)?;
            if own.contains(id) || local_hidden.contains(id) {
                continue;
            }
            let mut quantified = false;
            if let ir::Kind::Function { captures, .. } =
                &tables.nodes[shape.source_node].kind
            {
                for slot in captures {
                    self.meter.work(1)?;
                    let parameters = &tables
                        .slots
                        .get(*slot)
                        .ok_or_else(Self::invalid)?
                        .parameters;
                    self.meter.work(
                        u64::try_from(parameters.len())
                            .map_err(|_| self.limit())?,
                    )?;
                    if parameters.contains(id) {
                        quantified = true;
                        break;
                    }
                }
            }
            if quantified {
                continue;
            }
            let image = project_context(
                &Type::Parameter(*id),
                body,
                shape,
                meanings,
                tables,
                &work,
            )
            .map_err(|_| {
                self.meter
                    .exhausted()
                    .map_or_else(Self::invalid, Into::into)
            })?;
            self.charge(1, 1, 1)?;
            let mut pending = alloc::vec![&image.0[0]];
            while let Some(part) = pending.pop() {
                self.meter.work(1)?;
                if let Type::Parameter(parameter) = part {
                    let mut known = false;
                    for &(prior, id, _) in &self.images {
                        self.meter.work(1)?;
                        if prior == scope && id == *parameter {
                            known = true;
                            break;
                        }
                    }
                    if !known {
                        self.meter.edges(1)?;
                        self.images.push((scope, *parameter, retained));
                    }
                }
                super::resource::children(part, &mut pending, &work)
                    .map_err(|_| self.limit())?;
            }
        }
        Ok(())
    }
    fn view(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        closure: &'a crate::value::Closure,
        meanings: &[Type],
        scope: usize,
    ) -> Result<crate::types::SourceTypes, crate::admission::RunError> {
        let body =
            program.bodies.get(closure.body).ok_or_else(Self::invalid)?;
        let shape = shapes
            .get(closure.body)
            .and_then(Option::as_ref)
            .ok_or_else(Self::invalid)?;
        let tables = program.tables.borrow();
        self.retained_images(closure, body, shape, meanings, scope, &tables)?;
        if shape.captures.0.len() != closure.captures.len() {
            return Err(Self::invalid());
        }
        for (value, ty) in closure.captures.iter().zip(&shape.captures.0) {
            self.meter.edges(1)?;
            let ty = self.convert(
                ty,
                PrototypeNamespace::Formal(scope),
                false,
                &tables,
            )?;
            self.obligations.push((value, ty, scope));
        }
        let mut callable =
            shape.callable.0.first().ok_or_else(Self::invalid)?;
        for value in &closure.filled {
            self.meter.work(1)?;
            let Type::Function { parameter, result } = callable else {
                return Err(Self::invalid());
            };
            self.meter.edges(1)?;
            let ty = self.convert(
                parameter,
                PrototypeNamespace::Formal(scope),
                false,
                &tables,
            )?;
            self.obligations.push((value, ty, scope));
            callable = result;
        }
        let result = self.convert(
            callable,
            PrototypeNamespace::Formal(scope),
            false,
            &tables,
        )?;
        // Original formals and already-projected images are disjoint namespaces.
        // An image B is not recursively interpreted as another formal B.
        let count = self.variables.len();
        for index in 0..count {
            self.meter.work(1)?;
            let (known, formal, id, number, var) = self.variables[index];
            if known != scope || !formal {
                continue;
            }
            let work = super::resource::Work::bounded(Rc::clone(&self.meter));
            let image = project_context(
                &Type::Parameter(id),
                body,
                shape,
                meanings,
                &tables,
                &work,
            )
            .map_err(|_| {
                self.meter
                    .exhausted()
                    .map_or_else(Self::invalid, Into::into)
            })?;
            let image = self.convert(
                &image.0[0],
                PrototypeNamespace::Image(scope),
                number,
                &tables,
            )?;
            if !self.equation(&crate::types::Type::Var(var), &image.0[0])? {
                return Err(Self::invalid());
            }
        }
        Ok(result)
    }
    #[cfg(test)]
    pub(crate) fn compare(
        &mut self,
        required: &Type,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        child: &'a crate::value::Closure,
    ) -> Result<bool, crate::admission::RunError> {
        let scope = self.next_scope;
        self.next_scope =
            self.next_scope.checked_add(1).ok_or_else(|| self.limit())?;
        let required = self.convert(
            required,
            PrototypeNamespace::Image(0),
            false,
            &program.tables.borrow(),
        )?;
        let meanings =
            closure_context(program, shapes, child, None, &self.meter)?;
        let actual = self.view(program, shapes, child, &meanings.0, scope)?;
        self.equation(&required.0[0], &actual.0[0])
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one explicit-stack projection; each arm is one type former"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn projected(
        &self,
        root: &crate::types::Type,
    ) -> Result<Forest, crate::admission::RunError> {
        use crate::types::Type as S;
        enum Job<'a> {
            Read(&'a S),
            Build(&'a S, usize),
        }
        self.charge(2, 1, 1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut built = Forest::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(ty) => {
                    self.charge(1, 1, 1)?;
                    match ty {
                        S::Unit => built.0.push(Type::Unit),
                        // Unsolved scratch variables keep the original open-domain
                        // meaning; they are never published as invocation witnesses.
                        S::Var(var) => {
                            built.0.push(Type::Parameter(var.0 as usize));
                        }
                        S::Rigid(name) => {
                            self.meter.work(
                                u64::try_from(name.len())
                                    .map_err(|_| self.limit())?,
                            )?;
                            if let Some(id) = name
                                .strip_prefix("session")
                                .and_then(|id| id.parse().ok())
                            {
                                built.0.push(Type::Session(id));
                            } else {
                                let id: u32 = name
                                    .strip_prefix("image")
                                    .and_then(|id| id.parse().ok())
                                    .ok_or_else(Self::invalid)?;
                                let mut known = false;
                                for &(_, _, _, _, var) in &self.variables {
                                    self.meter.work(1)?;
                                    if var.0 == id {
                                        known = true;
                                        break;
                                    }
                                }
                                if !known {
                                    return Err(Self::invalid());
                                }
                                built.0.push(Type::Parameter(id as usize));
                            }
                        }
                        S::Number(value) => {
                            let limbs = value.bit_length() / 64 + 1;
                            self.charge(
                                1,
                                limbs,
                                u64::try_from(limbs)
                                    .map_err(|_| self.limit())?,
                            )?;
                            built.0.push(Type::Number(value.clone()));
                        }
                        S::Array { element, length }
                        | S::Function {
                            parameter: element,
                            result: length,
                        } => {
                            self.charge(0, 3, 3)?;
                            pending.push(Job::Build(ty, 2));
                            pending.push(Job::Read(length));
                            pending.push(Job::Read(element));
                        }
                        S::Tuple(parts)
                        | S::Either(parts)
                        | S::Sum(parts)
                        | S::Named {
                            arguments: parts, ..
                        } => {
                            let n = parts.len();
                            let extent =
                                n.checked_add(1).ok_or_else(|| self.limit())?;
                            self.charge(
                                0,
                                extent,
                                u64::try_from(extent)
                                    .map_err(|_| self.limit())?,
                            )?;
                            pending.push(Job::Build(ty, n));
                            for part in parts.iter().rev() {
                                pending.push(Job::Read(part));
                            }
                        }
                        _ => return Err(Self::invalid()),
                    }
                }
                Job::Build(ty, n) => {
                    self.charge(
                        1,
                        n,
                        u64::try_from(n).map_err(|_| self.limit())?,
                    )?;
                    let mut parts =
                        Forest(built.0.split_off(built.0.len() - n));
                    let result = match ty {
                        S::Array { .. } | S::Function { .. } => {
                            self.charge(2, 2, 2)?;
                            let second = alloc::boxed::Box::new(
                                parts.0.pop().expect("second"),
                            );
                            let first = alloc::boxed::Box::new(
                                parts.0.pop().expect("first"),
                            );
                            if matches!(ty, S::Array { .. }) {
                                Type::Array {
                                    element: first,
                                    length: second,
                                }
                            } else {
                                Type::Function {
                                    parameter: first,
                                    result: second,
                                }
                            }
                        }
                        S::Tuple(_) => {
                            Type::Tuple(core::mem::take(&mut parts.0))
                        }
                        S::Either(_) => {
                            Type::Packed(core::mem::take(&mut parts.0))
                        }
                        S::Sum(_) => Type::Sum(core::mem::take(&mut parts.0)),
                        S::Named { name, .. } => {
                            self.meter.work(
                                u64::try_from(name.name.len())
                                    .map_err(|_| self.limit())?,
                            )?;
                            match (&name.origin, name.name.as_str()) {
                                (crate::resolve::Origin::This, "all") => {
                                    Type::All(core::mem::take(&mut parts.0))
                                }
                                (
                                    crate::resolve::Origin::This,
                                    "alternatives",
                                ) => Type::Sum(core::mem::take(&mut parts.0)),
                                (crate::resolve::Origin::This, "not")
                                    if parts.0.len() == 1 =>
                                {
                                    self.charge(1, 1, 1)?;
                                    Type::Not(alloc::boxed::Box::new(
                                        parts.0.pop().expect("not operand"),
                                    ))
                                }
                                (
                                    crate::resolve::Origin::Line(index),
                                    "meaning",
                                ) => Type::Meaning {
                                    index: *index,
                                    arguments: core::mem::take(&mut parts.0),
                                },
                                _ => return Err(Self::invalid()),
                            }
                        }
                        _ => unreachable!("scheduled source constructor"),
                    };
                    built.0.push(result);
                }
            }
        }
        Ok(built)
    }
    pub(crate) fn retain_root(
        &mut self,
        program: &crate::mir::Program,
        shape: &crate::compile::admission::BodyShape,
        closure: &crate::value::Closure,
        meanings: &[Type],
    ) -> Result<(), crate::admission::RunError> {
        let body =
            program.bodies.get(closure.body).ok_or_else(Self::invalid)?;
        self.retained_images(
            closure,
            body,
            shape,
            meanings,
            0,
            &program.tables.borrow(),
        )
    }
    pub(crate) fn retain(
        &mut self,
        value: &'a crate::value::Value,
        ty: &Type,
        tables: &ir::Tables,
    ) -> Result<(), crate::admission::RunError> {
        self.meter.edges(1)?;
        let ty =
            self.convert(ty, PrototypeNamespace::Image(0), false, tables)?;
        self.obligations.push((value, ty, 0));
        Ok(())
    }
    fn solved_source(
        &self,
        subst: &crate::types::Subst,
        source: &crate::types::Type,
    ) -> Result<Forest, crate::admission::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let solved = subst
            .apply_using(
                source,
                &mut crate::types::TypeWork::bounded(&mut charge),
            )
            .map_err(|_| self.limit())?;
        self.projected(&solved.0[0])
    }
    fn trial_values(
        &self,
        trial: &crate::types::Subst,
        facts: &[(&'a crate::value::Value, crate::types::SourceTypes)],
        tables: &ir::Tables,
        prelude: &crate::value::Prelude,
        work: &mut crate::types::TypeWork<'_>,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
    ) -> Result<bool, crate::admission::RunError> {
        self.charge(
            1,
            facts.len(),
            u64::try_from(facts.len()).map_err(|_| self.limit())?,
        )?;
        let mut expected = alloc::vec::Vec::new();
        for (value, ty) in facts {
            self.meter.work(1)?;
            let solved = trial
                .apply_using(&ty.0[0], work)
                .map_err(|_| self.limit())?;
            expected.push((*value, self.projected(&solved.0[0])?));
        }
        for (value, ty, scope) in &self.obligations {
            self.meter.work(1)?;
            let solved = trial
                .apply_using(&ty.0[0], work)
                .map_err(|_| self.limit())?;
            let projected = self.projected(&solved.0[0])?;
            let mut unknown = false;
            let matches = inspect_typed(
                value,
                &projected.0[0],
                tables,
                prelude,
                &self.meter,
                |value, ty| {
                    if !matches!(ty.0.first(), Some(Type::Function { .. })) {
                        return Ok(());
                    }
                    for (prior, expected) in &expected {
                        self.meter.work(1)?;
                        if core::ptr::eq(*prior, value)
                            && types_equal(
                                &expected.0[0],
                                &ty.0[0],
                                &self.meter,
                            )?
                        {
                            return Ok(());
                        }
                    }
                    unknown = true;
                    Ok(())
                },
                |actual, _, _| {
                    for (known, view, source) in schemas {
                        self.meter.work(1)?;
                        if *view == *scope && core::ptr::eq(*known, actual) {
                            return Ok(Some((
                                self.solved_source(trial, &source.0[0])?,
                                false,
                            )));
                        }
                    }
                    Err(Self::invalid())
                },
            )?;
            if !matches.0 || matches.1 {
                return Ok(false);
            }
            if unknown {
                return Err(Self::invalid());
            }
        }
        Ok(true)
    }
    fn consistent_values_step(
        &mut self,
        callbacks: alloc::vec::Vec<(&'a crate::value::Value, Forest)>,
        tables: &ir::Tables,
        prelude: &crate::value::Prelude,
        schemas: &[(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )],
        position: u64,
    ) -> Result<ProofStep, crate::admission::RunError> {
        self.charge(
            2,
            callbacks.len(),
            u64::try_from(callbacks.len()).map_err(|_| self.limit())?,
        )?;
        let mut facts = alloc::vec::Vec::new();
        for (value, ty) in callbacks {
            self.meter.work(1)?;
            if matches!(ty.0.first(), Some(Type::Function { .. })) {
                let source = self.convert(
                    &ty.0[0],
                    PrototypeNamespace::Solved,
                    false,
                    tables,
                )?;
                facts.push((value, source));
            }
        }
        self.charge(
            1,
            self.variables.len(),
            u64::try_from(self.variables.len()).map_err(|_| self.limit())?,
        )?;
        let numeric = self
            .variables
            .iter()
            .filter_map(|(_, _, _, number, var)| number.then_some(*var))
            .collect::<alloc::vec::Vec<_>>();
        self.meter.nodes(2)?;
        let mut vocabulary = alloc::vec::Vec::new();
        for (id, number) in &self.sessions {
            self.meter.work(1)?;
            if *number {
                self.charge(1, 33, 33)?;
                vocabulary.push(alloc::format!("session{id}"));
            }
        }
        self.charge(
            1,
            vocabulary.len(),
            u64::try_from(vocabulary.len()).map_err(|_| self.limit())?,
        )?;
        let rigids = vocabulary
            .iter()
            .map(alloc::string::String::as_str)
            .collect::<alloc::vec::Vec<_>>();
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let mut failure = None;
        let result = self.subst.consistency_step_using(
            &numeric,
            &rigids,
            position,
            &mut crate::types::TypeWork::bounded(&mut charge),
            |trial, work| match self
                .trial_values(trial, &facts, tables, prelude, work, schemas)
            {
                Ok(accepted) => Ok(accepted),
                Err(error) => {
                    failure = Some(error);
                    Err(crate::types::TypeLimit)
                }
            },
        );
        if let Some(error) = failure {
            return Err(error);
        }
        Ok(match result.map_err(|_| self.limit())? {
            Some(crate::types::LengthState::Settled) => ProofStep::Compatible,
            Some(crate::types::LengthState::Inconsistent) => {
                ProofStep::Contradiction
            }
            Some(crate::types::LengthState::Ambiguous) | None => {
                ProofStep::NumericPending
            }
        })
    }
    pub(crate) fn validate(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        prelude: &crate::value::Prelude,
    ) -> Result<bool, crate::admission::RunError> {
        self.search(|proof, prefix, position, allowance| {
            proof.validate_branch(
                program, shapes, prelude, prefix, position, allowance,
            )
        })
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one bounded fixpoint pass over the branch's obligations"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn validate_branch(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        prelude: &crate::value::Prelude,
        prefix: &[usize],
        position: u64,
        allowance: u64,
    ) -> Result<ProofStep, crate::admission::RunError> {
        let tables = program.tables.borrow();
        self.meter.nodes(3)?;
        let mut schemas: alloc::vec::Vec<(
            &'a crate::value::Value,
            usize,
            crate::types::SourceTypes,
        )> = alloc::vec::Vec::new();
        let mut chosen: alloc::vec::Vec<(
            &'a crate::value::Value,
            usize,
            Forest,
        )> = alloc::vec::Vec::new();
        let mut facts: alloc::vec::Vec<(&'a crate::value::Value, Forest)> =
            alloc::vec::Vec::new();
        let mut processed = 0;
        let mut spent = 0u64;
        loop {
            // Each pass walks the fixed finite obligation set, then expands its
            // finite typed observations. Appended obligations wait for next pass.
            if spent >= allowance {
                return Ok(ProofStep::Discovering);
            }
            spent += 1;
            // Unification can change a variable's representative. Compare old
            // typed facts in the current substitution, avoiding fresh-use churn.
            for (_, expected) in &mut facts {
                self.meter.work(1)?;
                let source = self.convert(
                    &expected.0[0],
                    PrototypeNamespace::Solved,
                    false,
                    &tables,
                )?;
                let meter = Rc::clone(&self.meter);
                let mut charge = |nodes, edges, work| {
                    meter
                        .reserve(crate::admission::Charges {
                            nodes,
                            edges,
                            work,
                            ..Default::default()
                        })
                        .map_err(|_| ())
                };
                let solved = self
                    .subst
                    .apply_using(
                        &source.0[0],
                        &mut crate::types::TypeWork::bounded(&mut charge),
                    )
                    .map_err(|_| self.limit())?;
                *expected = self.projected(&solved.0[0])?;
            }
            self.meter.nodes(3)?;
            let mut fresh = alloc::vec::Vec::new();
            let mut unknown = alloc::vec::Vec::new();
            let mut choices = alloc::vec::Vec::new();
            let mut valid = true;
            for (value, ty, scope) in &self.obligations {
                self.meter.work(1)?;
                let projected = self.solved_source(&self.subst, &ty.0[0])?;
                let inspected = inspect_typed(
                    value,
                    &projected.0[0],
                    &tables,
                    prelude,
                    &self.meter,
                    |value, expected| {
                        if matches!(
                            expected.0.first(),
                            Some(Type::Function { .. } | Type::Array { .. })
                        ) {
                            self.meter.edges(1)?;
                            fresh.push((value, expected));
                        }
                        Ok(())
                    },
                    |actual, parts, packed| {
                        for (known, view, source) in &schemas {
                            self.meter.work(1)?;
                            if *view != *scope || !core::ptr::eq(*known, actual)
                            {
                                continue;
                            }
                            let source =
                                self.solved_source(&self.subst, &source.0[0])?;
                            let mut exact = false;
                            for part in parts {
                                self.meter.work(1)?;
                                if types_equal(part, &source.0[0], &self.meter)?
                                {
                                    exact = true;
                                    break;
                                }
                            }
                            if !exact {
                                self.charge(
                                    1,
                                    parts.len(),
                                    u64::try_from(parts.len())
                                        .map_err(|_| self.limit())?,
                                )?;
                                let mut copied = Forest(alloc::vec::Vec::new());
                                for part in parts {
                                    let mut copy =
                                        copy_type(part, &self.meter)?;
                                    copied.0.push(
                                        copy.0
                                            .pop()
                                            .expect("copied alternative"),
                                    );
                                }
                                self.charge(1, 1, 1)?;
                                let packed = Type::Packed(core::mem::take(
                                    &mut copied.0,
                                ));
                                copied.0.push(packed);
                                self.meter.edges(1)?;
                                choices.push((actual, *scope, copied));
                            }
                            return Ok(Some((source, true)));
                        }
                        self.meter.edges(1)?;
                        unknown.push((actual, *scope));
                        Ok(Some((
                            copy_type(packed.source_type(), &self.meter)?,
                            true,
                        )))
                    },
                )?;
                valid &= inspected.0;
            }
            if !unknown.is_empty() {
                for (value, scope) in unknown {
                    let mut known = false;
                    for (prior, view, _) in &schemas {
                        self.meter.work(1)?;
                        if *view == scope && core::ptr::eq(*prior, value) {
                            known = true;
                            break;
                        }
                    }
                    if known {
                        continue;
                    }
                    let crate::value::Value::Packed(packed) = value else {
                        unreachable!("observed Packed")
                    };
                    let source = self.source_schema(
                        packed.source_type(),
                        scope,
                        &tables,
                    )?;
                    self.meter.edges(1)?;
                    schemas.push((value, scope, source));
                }
                continue;
            }
            if !valid {
                return Ok(ProofStep::Contradiction);
            }
            let mut selected = false;
            for (value, scope, expected) in choices {
                let mut known = false;
                for (prior, view, ty) in &chosen {
                    self.meter.work(1)?;
                    if *view != scope || !core::ptr::eq(*prior, value) {
                        continue;
                    }
                    let source = self.convert(
                        &ty.0[0],
                        PrototypeNamespace::Solved,
                        false,
                        &tables,
                    )?;
                    let projected =
                        self.solved_source(&self.subst, &source.0[0])?;
                    if types_equal(
                        &projected.0[0],
                        &expected.0[0],
                        &self.meter,
                    )? {
                        known = true;
                        break;
                    }
                }
                if known {
                    continue;
                }
                let Type::Packed(parts) = &expected.0[0] else {
                    unreachable!("copied choice")
                };
                let Some(&index) = prefix.get(chosen.len()) else {
                    return Ok(ProofStep::Choice(parts.len()));
                };
                let Some(part) = parts.get(index) else {
                    return Ok(ProofStep::Contradiction);
                };
                let required = self.convert(
                    part,
                    PrototypeNamespace::Solved,
                    false,
                    &tables,
                )?;
                let mut source = None;
                for candidate in &schemas {
                    self.meter.work(1)?;
                    if candidate.1 == scope && core::ptr::eq(candidate.0, value)
                    {
                        source = Some(candidate);
                        break;
                    }
                }
                let source = source.expect("observed scoped source");
                // Keep source borrowed only through the bounded copy, before
                // unification mutates the same original substitution.
                let actual =
                    self.solved_source(&self.subst, &source.2 .0[0])?;
                let actual = self.convert(
                    &actual.0[0],
                    PrototypeNamespace::Solved,
                    false,
                    &tables,
                )?;
                if !self.equation(&required.0[0], &actual.0[0])? {
                    return Ok(ProofStep::Contradiction);
                }
                self.meter.edges(1)?;
                chosen.push((value, scope, expected));
                selected = true;
            }
            if selected {
                continue;
            }
            for (value, expected) in fresh {
                let mut known = false;
                for (prior, ty) in &facts {
                    self.meter.work(1)?;
                    if core::ptr::eq(*prior, value)
                        && types_equal(&ty.0[0], &expected.0[0], &self.meter)?
                    {
                        known = true;
                        break;
                    }
                }
                if !known {
                    self.meter.edges(1)?;
                    facts.push((value, expected));
                }
            }
            if processed == facts.len() {
                match self.freeze_sources(&schemas, &prefix[chosen.len()..])? {
                    ProofStep::Compatible => {
                        return self.consistent_values_step(
                            facts, &tables, prelude, &schemas, position,
                        )
                    }
                    step => return Ok(step),
                }
            }
            while processed < facts.len() {
                self.meter.work(1)?;
                let value = facts[processed].0;
                let expected = &facts[processed].1;
                // These IDs are scratch Subst variables, never original IR IDs.
                if let Type::Array { length, .. } = &expected.0[0] {
                    let crate::value::Value::Seq(values) = value else {
                        unreachable!("typed array domain")
                    };
                    let length = self.convert(
                        length,
                        PrototypeNamespace::Solved,
                        true,
                        &tables,
                    )?;
                    self.charge(1, 1, 1)?;
                    let actual = crate::types::Type::Number(
                        u64::try_from(values.len())
                            .map_err(|_| self.limit())?
                            .into(),
                    );
                    if !self.equation(&length.0[0], &actual)? {
                        return Ok(ProofStep::Contradiction);
                    }
                } else {
                    let crate::value::Value::Function(child) = value else {
                        unreachable!("typed callable domain")
                    };
                    let expected = self.convert(
                        &expected.0[0],
                        PrototypeNamespace::Solved,
                        false,
                        &tables,
                    )?;
                    let scope = self.next_scope;
                    self.next_scope = self
                        .next_scope
                        .checked_add(1)
                        .ok_or_else(|| self.limit())?;
                    let meanings = closure_context(
                        program,
                        shapes,
                        child,
                        None,
                        &self.meter,
                    )?;
                    let actual =
                        self.view(program, shapes, child, &meanings.0, scope)?;
                    if !self.equation(&expected.0[0], &actual.0[0])? {
                        return Ok(ProofStep::Contradiction);
                    }
                }
                processed += 1;
            }
            if self.settle()? == crate::types::LengthState::Inconsistent {
                return Ok(ProofStep::Contradiction);
            }
        }
    }
    pub(crate) fn settle(
        &mut self,
    ) -> Result<crate::types::LengthState, crate::admission::RunError> {
        let meter = Rc::clone(&self.meter);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(crate::admission::Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        self.subst
            .settle_using(&mut crate::types::TypeWork::bounded(&mut charge))
            .map_err(|_| self.limit())
    }
}

impl InvocationShape {
    fn callable(
        &self,
        work: &super::resource::Work,
        tables: &ir::Tables,
    ) -> Result<Forest, crate::value::Reason> {
        let mut callable = super::resource::materialize(
            self.result(),
            &[],
            &[],
            tables,
            work,
            &mut Ok,
        )?;
        for parameter in self.parameters().iter().rev() {
            work.allocation(1, 2, 2)?;
            let mut parameter = super::resource::materialize(
                parameter,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            let result = callable.0.pop().expect("one result");
            callable.0.push(Type::Function {
                parameter: alloc::boxed::Box::new(
                    parameter.0.pop().expect("one parameter"),
                ),
                result: alloc::boxed::Box::new(result),
            });
        }
        Ok(callable)
    }
}

impl InvocationShape {
    pub(super) fn from_callable(
        callable: &Type,
        arity: usize,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        let mut callable = callable;
        let mut types = Forest::default();
        work.allocation(1, work.sum(arity, 1)?, arity)?;
        for _ in 0..arity {
            let Type::Function { parameter, result } = callable else {
                return Err(crate::value::Reason::Host(
                    "invalid checked callback arity".into(),
                ));
            };
            let mut parameter = super::resource::materialize(
                parameter,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut parameter.0);
            callable = result;
        }
        let mut result = super::resource::materialize(
            callable,
            &[],
            &[],
            tables,
            work,
            &mut Ok,
        )?;
        types.0.append(&mut result.0);
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }

    pub(super) fn remainder(
        &self,
        applied: usize,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        if applied > self.arity {
            return Err(crate::value::Reason::Host(
                "invalid checked applied arity".into(),
            ));
        }
        let arity = self.arity - applied;
        work.allocation(1, work.sum(arity, 1)?, arity)?;
        let mut types = Forest::default();
        for ty in self.parameters()[applied..]
            .iter()
            .chain(core::iter::once(self.result()))
        {
            let mut copied = super::resource::materialize(
                ty,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut copied.0);
        }
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }
}

impl InvocationShape {
    pub(super) fn row(
        location: (usize, usize),
        selected: (&ir::DispatchRow, &[(usize, Type)]),
        arity: usize,
        result: Option<&Type>,
        checked: bool,
        tables: &ir::Tables,
        work: &super::resource::Work,
    ) -> Result<Option<Self>, crate::value::Reason> {
        let (row, bindings) = selected;
        if !checked {
            return Ok(None);
        }
        let work = work.independent();
        let actual = tables
            .dispatch
            .get(location.0)
            .and_then(|dispatch| dispatch.rows.get(location.1))
            .ok_or_else(|| {
                crate::value::Reason::Host(
                    "invalid selected row locator".into(),
                )
            })?;
        if !core::ptr::eq(actual, row) {
            return Err(crate::value::Reason::Host(
                "mismatched selected row locator".into(),
            ));
        }
        let prototype;
        let row = if matches!(row.target, ir::Implementation::Field(_)) {
            prototype = field_prototype(row, &work)?;
            &prototype
        } else {
            row
        };
        let mut selected = &row.ty;
        for _ in 0..arity {
            work.proof(1)?;
            let Type::Function { result, .. } = selected else {
                return Err(crate::value::Reason::Host(
                    "invalid selected callable arity".into(),
                ));
            };
            selected = result;
        }
        let mut result = if let Some(result) = result {
            super::resource::materialize(
                result,
                &[],
                &[],
                tables,
                &work,
                &mut Ok,
            )?
        } else {
            Forest(alloc::vec![super::resource::substitute_bindings(
                selected, bindings, tables, &work
            )?])
        };
        let mut shape = Self::selected(
            row,
            bindings,
            arity,
            result.0.pop().expect("selected result"),
            tables,
            &work,
        )?;
        work.proof(
            u64::try_from(tables.instantiations.len())
                .map_err(|_| work.overflow())?
                .saturating_add(1),
        )?;
        if let Some(record) = tables
            .instantiations
            .iter()
            .find(|record| record.row == Some(location))
        {
            let parameters = instantiation_parameters(tables, record, &work)?;
            work.allocation(
                2,
                work.sum(parameters.len(), record.bindings.arguments.0.len())?,
                parameters.len(),
            )?;
            let mut projected = ir::InstantiationBindings {
                parameters: parameters.to_vec(),
                arguments: Forest::default(),
            };
            for ty in &record.bindings.arguments.0 {
                projected.arguments.0.push(
                    super::resource::substitute_bindings(
                        ty, bindings, tables, &work,
                    )?,
                );
            }
            shape.instantiation = Some(ir::Instantiation {
                node: record.node,
                target: record.target,
                row: record.row,
                bindings: Rc::new(projected),
            });
        }
        Ok(Some(shape))
    }
}

/// A field row's `ty` is the projected field value; its call also supplies
/// the receiver, at `receiver_spot`. The row with that callable prototype.
fn field_prototype(
    row: &ir::DispatchRow,
    work: &super::resource::Work,
) -> Result<ir::DispatchRow, crate::value::Reason> {
    let spot = row.receiver_spot.unwrap_or(0);
    let mut peeled = alloc::vec::Vec::new();
    let mut rest = &row.ty;
    for _ in 0..spot {
        work.proof(1)?;
        let Type::Function { parameter, result } = rest else {
            return Err(crate::value::Reason::Host(
                "invalid field receiver spot".into(),
            ));
        };
        peeled.push(parameter);
        rest = result;
    }
    work.allocation(1, work.sum(spot, 1)?, spot)?;
    let mut ty = Type::Function {
        parameter: alloc::boxed::Box::new(row.receiver.clone()),
        result: alloc::boxed::Box::new(rest.clone()),
    };
    for parameter in peeled.into_iter().rev() {
        ty = Type::Function {
            parameter: parameter.clone(),
            result: alloc::boxed::Box::new(ty),
        };
    }
    Ok(ir::DispatchRow { ty, ..row.clone() })
}

impl InvocationShape {
    pub(super) fn without_parameter(
        mut self,
        index: usize,
        work: &super::resource::Work,
    ) -> Result<Self, crate::value::Reason> {
        if index >= self.arity {
            return Err(crate::value::Reason::Host(
                "invalid checked receiver position".into(),
            ));
        }
        work.proof(
            u64::try_from(self.types.0.len()).map_err(|_| work.overflow())?,
        )?;
        let removed = self.types.0.remove(index);
        drop(Forest(alloc::vec![removed]));
        self.arity -= 1;
        Ok(self)
    }
}

fn instantiation_parameters<'a>(
    tables: &'a ir::Tables,
    record: &ir::Instantiation,
    work: &super::resource::Work,
) -> Result<&'a [usize], crate::value::Reason> {
    use crate::value::Reason;
    let node = tables
        .nodes
        .get(record.node)
        .ok_or_else(|| Reason::Host("invalid instantiation node".into()))?;
    let parameters = match (record.target, &node.kind) {
        (
            ir::InstantiationTarget::Definition(index),
            ir::Kind::Definition { index: actual, .. },
        ) if index == *actual => {
            &tables
                .definitions
                .get(index)
                .ok_or_else(|| {
                    Reason::Host("invalid instantiation definition".into())
                })?
                .parameters
        }
        (
            ir::InstantiationTarget::Slot(slot),
            ir::Kind::Local { slot: actual, .. }
            | ir::Kind::Capture { slot: actual, .. },
        ) if slot == *actual => {
            &tables
                .slots
                .get(slot)
                .ok_or_else(|| {
                    Reason::Host("invalid instantiation slot".into())
                })?
                .parameters
        }
        _ => {
            return Err(Reason::Host(
                "mismatched source instantiation target".into(),
            ))
        }
    };
    work.proof(u64::try_from(parameters.len()).map_err(|_| work.overflow())?)?;
    if parameters.as_slice() != record.bindings.parameters.as_slice()
        || parameters.len() != record.bindings.arguments.0.len()
    {
        return Err(Reason::Host(
            "invalid source binder correspondence".into(),
        ));
    }
    if let Some((dispatch, row)) = record.row {
        let target = tables
            .dispatch
            .get(dispatch)
            .and_then(|dispatch| dispatch.rows.get(row))
            .map(|row| &row.target)
            .ok_or_else(|| Reason::Host("invalid instantiation row".into()))?;
        if !matches!((record.target,target),(ir::InstantiationTarget::Definition(index),ir::Implementation::Definition {index:actual,..}) if index==*actual)
        {
            return Err(Reason::Host(
                "mismatched instantiation row target".into(),
            ));
        }
    }
    Ok(parameters)
}

fn project_instantiation(
    machine: &super::Machine,
    frame: &super::BodyFrame,
    program: &crate::mir::Program,
    record: &ir::Instantiation,
    work: &super::resource::Work,
) -> Result<ir::Instantiation, crate::value::Reason> {
    let work = work.independent();
    project_record(record, &program.tables.borrow(), &work, &mut |ty| {
        project_frame(machine, frame, program, ty, &work)
    })
}

fn project_record(
    record: &ir::Instantiation,
    tables: &ir::Tables,
    work: &super::resource::Work,
    project: &mut impl FnMut(&Type) -> Result<Forest, crate::value::Reason>,
) -> Result<ir::Instantiation, crate::value::Reason> {
    let parameters = instantiation_parameters(tables, record, work)?;
    work.allocation(
        2,
        work.sum(parameters.len(), record.bindings.arguments.0.len())?,
        parameters.len(),
    )?;
    let mut bindings = ir::InstantiationBindings {
        parameters: parameters.to_vec(),
        arguments: Forest::default(),
    };
    for argument in &record.bindings.arguments.0 {
        let mut argument = project(argument)?;
        bindings.arguments.0.append(&mut argument.0);
    }
    Ok(ir::Instantiation {
        node: record.node,
        target: record.target,
        row: record.row,
        bindings: Rc::new(bindings),
    })
}

impl super::Machine {
    pub(super) fn closure_instantiation(
        &self,
        program: &crate::mir::Program,
    ) -> Result<Option<ir::Instantiation>, crate::value::Reason> {
        if self.admission_shapes.is_empty() {
            return Ok(None);
        }
        let Some(super::Frame::Body(frame)) = self.frames.last() else {
            return Err(crate::value::Reason::Host(
                "missing checked closure creator".into(),
            ));
        };
        let shape = self
            .admission_shapes
            .get(frame.body)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                crate::value::Reason::Host(
                    "missing checked closure shape".into(),
                )
            })?;
        let work = self.resource_work().independent();
        work.proof(
            u64::try_from(shape.creations.len())
                .map_err(|_| work.overflow())?
                .saturating_add(1),
        )?;
        shape
            .creations
            .iter()
            .find(|(position, _)| *position == (frame.block, frame.statement))
            .map(|(_, record)| {
                project_instantiation(self, frame, program, record, &work)
            })
            .transpose()
    }
}

#[cfg(test)]
mod closure_context_tests {
    use super::*;
    use crate::{
        admission::{RunError, RunLimits},
        embed::Outcome,
        value::Value,
    };
    use alloc::{boxed::Box, vec, vec::Vec};

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn original_prefix_only_closures_project_from_actual_callable_without_caller(
    ) {
        let module=crate::parse::parse(crate::lex::lex("make = x => { y => (x,y) }\nidentity = x => x\n(make 7, identity, identity \"s\")")).unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = super::super::Machine::new(None);
        let mut mapping = Vec::new();
        // Run the original prefix-only representation, retaining the actual join
        // mapping so later checked metadata names those same physical bodies.
        let outcome = evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, _, actual| {
                mapping.extend_from_slice(actual);
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
            panic!("original returned closures")
        };
        assert!(matches!(&values[2],Value::Text(text) if text.as_str()=="s"));
        let program = machine.joined();
        install_shapes(
            &mut machine,
            &program,
            &mapping,
            &compiled.shapes,
            &RunMeter::new(RunLimits::default()),
        )
        .unwrap();
        let tables = program.tables.borrow();
        let prelude = crate::value::Prelude::new(&tables);
        let scalar = |index| Type::Meaning {
            index,
            arguments: Vec::new(),
        };
        let integer = prelude.integer.unwrap();
        let string = prelude.string.unwrap();
        let expected = [
            Type::Function {
                parameter: Box::new(scalar(string)),
                result: Box::new(Type::Tuple(vec![
                    scalar(integer),
                    scalar(string),
                ])),
            },
            Type::Function {
                parameter: Box::new(scalar(integer)),
                result: Box::new(scalar(integer)),
            },
        ];
        drop(tables);
        for (value, expected) in values.iter().zip(&expected) {
            let Value::Function(closure) = value else {
                panic!("actual original function")
            };
            let body = &program.bodies[closure.body];
            let shape =
                machine.admission_shapes[closure.body].as_ref().unwrap();
            assert_eq!(
                closure.meanings.len(),
                body.hidden.len(),
                "genuine legacy prefix-only layout"
            );
            assert!(!shape.parameters.is_empty());
            let owners = Rc::strong_count(closure);
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let meanings = closure_context(
                &program,
                &machine.admission_shapes,
                closure,
                Some(expected),
                &meter,
            )
            .unwrap();
            assert_eq!(
                meanings.0.len(),
                body.hidden.len() + shape.parameters.len()
            );
            let work = super::super::resource::Work::bounded(Rc::new(
                RunMeter::new(RunLimits::default()),
            ));
            let projected = project_context(
                &shape.callable.0[0],
                body,
                shape,
                &meanings.0,
                &program.tables.borrow(),
                &work,
            )
            .unwrap();
            assert!(super::super::resource::equal_current(
                &projected.0[0],
                expected,
                &work
            )
            .unwrap());
            if !closure.captures.is_empty() {
                assert_eq!(closure.captures.len(), 1);
                assert!(matches!(closure.captures[0], Value::Int(7)));
                let capture = project_context(
                    &shape.captures.0[0],
                    body,
                    shape,
                    &meanings.0,
                    &program.tables.borrow(),
                    &work,
                )
                .unwrap();
                assert!(
                    matches!(&capture.0[0],Type::Meaning {index,..} if *index==integer)
                );
            }
            assert_eq!(Rc::strong_count(closure), owners);
            assert_eq!(
                closure.meanings.len(),
                body.hidden.len(),
                "scratch evidence never replaces the original Rc"
            );
            let used = meter.charges();
            let exact = RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            };
            closure_context(
                &program,
                &machine.admission_shapes,
                closure,
                Some(expected),
                &Rc::new(RunMeter::new(exact)),
            )
            .unwrap();
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => limits.nodes -= 1,
                    RunBound::Edges => limits.edges -= 1,
                    RunBound::Work => limits.work -= 1,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(closure_context(&program,&machine.admission_shapes,closure,Some(expected),&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
            for case in 0..6 {
                let mut invalid = closure.as_ref().clone();
                match case {
                    0 => invalid.body = usize::MAX,
                    1 => invalid.filled = vec![Value::Unit; body.arity + 1],
                    2 => {
                        invalid.captures = vec![Value::Unit; body.captures + 1];
                    }
                    3 => {
                        invalid.meanings =
                            vec![Type::Unit; meanings.0.len() + 1];
                    }
                    4 => invalid.guards.push(crate::value::Guard {
                        spot: 0,
                        entry: usize::MAX,
                        predicate: ir::Predicate::All(Vec::new()),
                        witnesses: Rc::from([]),
                    }),
                    5 => {
                        invalid.meanings =
                            vec![Type::Session(usize::MAX); meanings.0.len()];
                    }
                    _ => unreachable!(),
                }
                assert!(matches!(
                    closure_context(
                        &program,
                        &machine.admission_shapes,
                        &invalid,
                        Some(expected),
                        &Rc::new(RunMeter::new(RunLimits::default()))
                    ),
                    Err(RunError::InvalidInputReference { .. })
                ));
            }
        }
    }
}

/// Trusted-code reference inventory, before input shape or installed membership.
/// The returned sites belong only to this borrowed prospective physical program.
#[derive(Clone, Copy)]
pub enum ReferenceOrigins<'a> {
    Uniform(&'a crate::admission::producer::Catalog),
    Bodies(&'a [Rc<crate::admission::producer::Catalog>]),
}
#[derive(Clone, Copy)]
struct GenerationReferences<'a> {
    origins: ReferenceOrigins<'a>,
    target: &'a crate::admission::producer::Catalog,
}

pub fn program_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    roots: &[usize],
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::RunError> {
    references_using(program, shapes, roots, None, meter)
}
pub fn program_generation_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    roots: &[usize],
    origins: ReferenceOrigins<'_>,
    target: &crate::admission::producer::Catalog,
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::RunError> {
    references_using(
        program,
        shapes,
        roots,
        Some(GenerationReferences { origins, target }),
        meter,
    )
}
fn references_using(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    roots: &[usize],
    generations: Option<GenerationReferences<'_>>,
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admission::Locator::default(),
        pending: alloc::vec::Vec::new(),
        seen: alloc::vec::Vec::new(),
        constants: alloc::vec::Vec::new(),
        generations,
        stale: core::cell::Cell::new(false),
    };
    let result = (|| {
        work.edges(roots.len())?;
        work.proof(u64::try_from(roots.len()).map_err(|_| work.overflow())?)?;
        scan.pending.extend(roots.iter().map(|body| (*body, 0)));
        scan.run()
    })();
    result.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || {
                if scan.stale.get() {
                    crate::admission::RunError::StaleContext { at: scan.at }
                } else {
                    crate::admission::RunError::InvalidReference { at: scan.at }
                }
            },
            |bound| crate::admission::RunError::LimitExceeded {
                bound,
                at: scan.at,
            },
        )
    })?;
    Ok(scan.seen)
}

struct References<'a> {
    program: &'a crate::mir::Program,
    shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
    work: &'a super::resource::Work,
    at: crate::admission::Locator,
    pending: alloc::vec::Vec<(usize, usize)>,
    seen: alloc::vec::Vec<(usize, usize)>,
    constants: alloc::vec::Vec<(usize, usize)>,
    generations: Option<GenerationReferences<'a>>,
    stale: core::cell::Cell<bool>,
}
impl References<'_> {
    /// A program of declaration-only lines has no node yet: the compiler
    /// lowers its main and each module init, which only yield `Unit`, at
    /// the placeholder node 0. Their statements and terminators are still
    /// scanned, and each must be a [`Self::unit_placeholder`].
    fn empty_unit_body(
        &self,
        body: usize,
        tables: &ir::Tables,
    ) -> Result<bool, crate::value::Reason> {
        if !tables.nodes.is_empty() {
            return Ok(false);
        }
        if body == self.program.main {
            return Ok(true);
        }
        let inits = &self.program.inits;
        self.work
            .proof(u64::try_from(inits.len()).unwrap_or(u64::MAX))?;
        Ok(inits.iter().any(|(_, init)| *init == body))
    }
    /// Whether the part at `index` of an exempt body's `block` is one the
    /// compiler's unit body holds: a constant copy, an empty charge or a
    /// `Return`. None of them can fault, so no node is needed to locate a
    /// fault there.
    fn unit_placeholder(block: &crate::mir::Block, index: usize) -> bool {
        use crate::mir::{Operand, Rvalue, Statement, Terminator};
        match block.statements.get(index) {
            None => matches!(block.terminator, Terminator::Return),
            Some(Statement::Assign(_, Rvalue::Use(Operand::Const(_)))) => true,
            Some(Statement::Charge(nodes)) => nodes.is_empty(),
            Some(_) => false,
        }
    }
    fn check(
        &self,
        body: usize,
        space: crate::admission::producer::Space,
        index: usize,
    ) -> Result<(), crate::value::Reason> {
        let Some(generations) = self.generations else {
            return Ok(());
        };
        self.work.proof(1)?;
        let origin = match generations.origins {
            ReferenceOrigins::Uniform(origin) => origin,
            ReferenceOrigins::Bodies(origins) => {
                origins.get(body).ok_or_else(Self::invalid)?.as_ref()
            }
        };
        let original = origin.generations.get(space, index);
        if original.is_none()
            || original != generations.target.generations.get(space, index)
        {
            self.stale.set(true);
            return Err(crate::value::Reason::Host(
                "stale code reference".into(),
            ));
        }
        Ok(())
    }
    fn resolved_check(
        &self,
        body: usize,
        space: Space,
        index: usize,
        current: bool,
    ) -> Result<(), crate::value::Reason> {
        if !current {
            return self.check(body, space, index);
        }
        let Some(generations) = self.generations else {
            return Ok(());
        };
        self.work.proof(1)?;
        if generations.target.generations.get(space, index).is_none() {
            return Err(Self::invalid());
        }
        Ok(())
    }
    fn ty(
        &self,
        body: usize,
        ty: &Type,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        let target = self
            .generations
            .map(|generations| generations.target.tables.borrow());
        type_references_using(
            ty,
            tables,
            target.as_deref().unwrap_or(tables),
            self.work,
            &mut |space, index, current| {
                self.resolved_check(body, space, index, current)
            },
        )
    }
    fn predicate(
        &self,
        body: usize,
        predicate: &ir::Predicate,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        let target = self
            .generations
            .map(|generations| generations.target.tables.borrow());
        visit_predicate_tests_using(
            predicate,
            tables,
            target.as_deref().unwrap_or(tables),
            self.work,
            &mut |_, _, _| Ok(()),
            &mut |space, index, current| {
                self.resolved_check(body, space, index, current)
            },
        )
    }
    fn origin(
        &self,
        body: usize,
    ) -> Result<
        Option<&crate::admission::producer::Catalog>,
        crate::value::Reason,
    > {
        let Some(generations) = self.generations else {
            return Ok(None);
        };
        Ok(Some(match generations.origins {
            ReferenceOrigins::Uniform(origin) => origin,
            ReferenceOrigins::Bodies(origins) => {
                origins.get(body).ok_or_else(Self::invalid)?.as_ref()
            }
        }))
    }
    fn row(
        &self,
        body: usize,
        dispatch: usize,
        row: usize,
    ) -> Result<(), crate::value::Reason> {
        let Some(origin) = self.origin(body)? else {
            return Ok(());
        };
        self.work.proof(1)?;
        let original = origin.generations.row(dispatch, row);
        if original.is_none()
            || original
                != self
                    .generations
                    .expect("generation origin")
                    .target
                    .generations
                    .row(dispatch, row)
        {
            self.stale.set(true);
            return Err(crate::value::Reason::Host(
                "stale row reference".into(),
            ));
        }
        Ok(())
    }
    fn instantiation(
        &self,
        body: usize,
        record: &ir::Instantiation,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        self.check(body, Space::Node, record.node)?;
        match record.target {
            ir::InstantiationTarget::Definition(index) => {
                self.check(body, Space::Definition, index)?;
            }
            ir::InstantiationTarget::Slot(index) => {
                self.check(body, Space::Slot, index)?;
            }
        }
        if let Some((dispatch, row)) = record.row {
            self.check(body, Space::Dispatch, dispatch)?;
            self.row(body, dispatch, row)?;
        }
        self.work.proof(
            u64::try_from(record.bindings.arguments.0.len())
                .map_err(|_| self.work.overflow())?,
        )?;
        for ty in &record.bindings.arguments.0 {
            self.ty(body, ty, tables)?;
        }
        Ok(())
    }
    fn constant(
        &self,
        body: usize,
        value: &crate::value::Value,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        if self.generations.is_none() {
            return Ok(());
        }
        match value {
            crate::value::Value::Record(record) => {
                self.check(body, Space::Meaning, record.meaning)?;
            }
            crate::value::Value::Meaning(meaning) => {
                self.ty(body, meaning.as_type(), tables)?;
            }
            crate::value::Value::Packed(packed) => {
                self.ty(body, packed.source_type(), tables)?;
                self.ty(body, packed.target_type(), tables)?;
            }
            _ => (),
        }
        Ok(())
    }
    fn invalid() -> crate::value::Reason {
        crate::value::Reason::Host("invalid code reference".into())
    }
    /// A receiver context's roles, and no receiver or callable role without it.
    fn context_roles(
        &self,
        index: usize,
        roles: &[crate::compile::admission::HiddenRole],
    ) -> Result<(), crate::value::Reason> {
        let context = self
            .program
            .receiver_contexts
            .get(index)
            .and_then(Option::as_ref);
        if let Some(context) = context {
            self.role(roles, context.receiver_meaning, HiddenUse::Receiver)?;
            if let Some(result) = &context.protocol_result {
                if result.arity != self.program.bodies[index].arity {
                    return Err(Self::invalid());
                }
                let arity = result.arity;
                self.role(
                    roles,
                    result.meaning,
                    HiddenUse::Callable { arity },
                )?;
            }
        }
        self.work.proof(
            u64::try_from(roles.len()).map_err(|_| self.work.overflow())?,
        )?;
        let receivers = roles.iter().filter(|role| role.receiver).count();
        let callables = roles.iter().filter(|role| role.callable).count();
        let protocol = context.is_some_and(|c| c.protocol_result.is_some());
        if receivers != usize::from(context.is_some())
            || callables != usize::from(protocol)
        {
            return Err(Self::invalid());
        }
        Ok(())
    }
    fn role(
        &self,
        roles: &[crate::compile::admission::HiddenRole],
        position: usize,
        used: HiddenUse,
    ) -> Result<(), crate::value::Reason> {
        let work = self.work;
        hidden_witness(Some(roles), position, used, None, &|units| {
            work.proof(units).map_err(|_| {
                crate::admission::RunError::from(
                    crate::admission::RunBound::Work,
                )
            })
        })
        .map(drop)
        .map_err(|_| Self::invalid())
    }
    fn queue(
        &mut self,
        body: usize,
        block: usize,
    ) -> Result<(), crate::value::Reason> {
        if self
            .program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .is_none()
        {
            return Err(Self::invalid());
        }
        self.work.edges(1)?;
        self.pending.push((body, block));
        Ok(())
    }
    fn operand(
        &mut self,
        body: usize,
        operand: &crate::mir::Operand,
    ) -> Result<Option<usize>, crate::value::Reason> {
        use crate::mir::Operand;
        self.work.proof(1)?;
        let current = &self.program.bodies[body];
        match operand {
            Operand::Local(index) if *index < current.locals.len() => (),
            Operand::Capture(index) if *index < current.captures => (),
            Operand::Hidden(index) if *index < current.hidden.len() => (),
            Operand::Const(index) => {
                let program = self.program;
                let value =
                    program.constants.get(*index).ok_or_else(Self::invalid)?;
                self.work.proof(
                    u64::try_from(self.constants.len())
                        .map_err(|_| self.work.overflow())?,
                )?;
                let scope = match self
                    .generations
                    .map(|generations| generations.origins)
                {
                    Some(ReferenceOrigins::Bodies(_)) => body,
                    _ => 0,
                };
                let key = (*index, scope);
                if !self.constants.contains(&key) {
                    self.work.edges(1)?;
                    self.constants.push(key);
                    let work = self.work;
                    let shapes = self.shapes;
                    crate::value::resource::bounded_values(
                        value,
                        &mut |kind, amount| {
                            super::resource::data_charge(kind, amount, work)
                        },
                        &mut |value| {
                            self.constant(
                                body,
                                value,
                                &program.tables.borrow(),
                            )?;
                            value_reference(
                                value,
                                &program.tables.borrow(),
                                work,
                            )?;
                            if let crate::value::Value::Function(closure) =
                                value
                            {
                                drop(closure_meanings(
                                    program, shapes, closure, None, work,
                                )?);
                                self.queue(closure.body, 0)?;
                            }
                            Ok(())
                        },
                    )?;
                }
            }
            Operand::Global(index) => {
                self.check(body, Space::Definition, *index)?;
                if self
                    .program
                    .tables
                    .borrow()
                    .definitions
                    .get(*index)
                    .is_none()
                {
                    return Err(Self::invalid());
                }
                if let Some(Some(body)) = self.program.globals.get(*index) {
                    self.queue(*body, 0)?;
                }
            }
            _ => return Err(Self::invalid()),
        }
        Ok(None)
    }
    fn body(&self, index: usize) -> Result<(), crate::value::Reason> {
        let body = &self.program.bodies[index];
        let shape = self
            .shapes
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(Self::invalid)?;
        if shape.source_node != body.node
            || shape.captures.0.len() != body.captures
            || shape.roles.len() != body.hidden.len()
            || body.locals.len() < self.work.sum(body.arity, 1)?
            || shape.callable.0.len() != 1
        {
            return Err(Self::invalid());
        }
        let tables = self.program.tables.borrow();
        if !self.empty_unit_body(index, &tables)? {
            self.check(index, Space::Node, body.node)?;
            if tables.nodes.get(body.node).is_none() {
                return Err(Self::invalid());
            }
        }
        if let Some(owner) = shape.owner {
            match owner {
                ir::InstantiationTarget::Definition(definition) => {
                    self.check(index, Space::Definition, definition)?;
                }
                ir::InstantiationTarget::Slot(slot) => {
                    self.check(index, Space::Slot, slot)?;
                }
            }
        }
        if let Some(binding) = &body.binding {
            if binding.callee_capture >= body.captures
                || binding.open.len() != body.arity
            {
                return Err(Self::invalid());
            }
        }
        if let Some(Some(context)) = self.program.receiver_contexts.get(index) {
            if let Some(entry) = context.input_contract {
                self.check(index, Space::Entry, entry)?;
            }
            if context
                .input_contract
                .is_some_and(|entry| tables.entries.get(entry).is_none())
            {
                return Err(Self::invalid());
            }
        }
        self.context_roles(index, &shape.roles)?;
        for local in &body.locals {
            self.work.nodes(1)?;
            if let Some(slot) = local.slot {
                self.check(index, Space::Slot, slot)?;
            }
            if local
                .slot
                .is_some_and(|slot| tables.slots.get(slot).is_none())
            {
                return Err(Self::invalid());
            }
            self.ty(index, &local.ty, &tables)?;
        }
        for ty in shape.captures.0.iter().chain(&shape.callable.0) {
            self.ty(index, ty, &tables)?;
        }
        if self.generations.is_some() {
            self.work.proof(
                u64::try_from(shape.calls.len())
                    .map_err(|_| self.work.overflow())?,
            )?;
            for call in &shape.calls {
                for ty in &call.parameters.0 {
                    self.ty(index, ty, &tables)?;
                }
                if let Some(record) = &call.instantiation {
                    self.instantiation(index, record, &tables)?;
                }
            }
            self.work.proof(
                u64::try_from(shape.creations.len())
                    .map_err(|_| self.work.overflow())?,
            )?;
            for (_, record) in &shape.creations {
                self.instantiation(index, record, &tables)?;
            }
        }
        Ok(())
    }
    fn rvalue(
        &mut self,
        current: usize,
        value: &crate::mir::Rvalue,
    ) -> Result<(), crate::value::Reason> {
        use crate::mir::{Length, Rvalue};
        let program = self.program;
        let tables = program.tables.borrow();
        match value {
            Rvalue::Construct {
                meaning,
                constructor,
                fields,
            } => {
                self.check(current, Space::Meaning, *meaning)?;
                let fields_count = tables
                    .meanings
                    .get(*meaning)
                    .and_then(|meaning| meaning.constructors.get(*constructor))
                    .ok_or_else(Self::invalid)?
                    .fields
                    .len();
                if fields_count != fields.len() {
                    return Err(Self::invalid());
                }
            }
            Rvalue::Wrap {
                meaning,
                constructor,
                ..
            } => {
                self.check(current, Space::Meaning, *meaning)?;
                if tables
                    .meanings
                    .get(*meaning)
                    .and_then(|meaning| meaning.constructors.get(*constructor))
                    .is_none_or(|constructor| constructor.fields.len() != 1)
                {
                    return Err(Self::invalid());
                }
            }
            Rvalue::Closure {
                body,
                captures,
                meanings,
            } => {
                let target =
                    program.bodies.get(*body).ok_or_else(Self::invalid)?;
                if captures.len() != target.captures
                    || meanings.len() != target.hidden.len()
                {
                    return Err(Self::invalid());
                }
                for ty in meanings {
                    self.ty(current, ty, &tables)?;
                }
                self.queue(*body, 0)?;
            }
            Rvalue::Repeat {
                length: Length::Hidden(position),
                ..
            } => {
                let shape =
                    self.shapes[current].as_ref().ok_or_else(Self::invalid)?;
                self.role(&shape.roles, *position, HiddenUse::Length)?;
            }
            Rvalue::Cast { from, to, .. } => {
                self.ty(current, from, &tables)?;
                self.ty(current, to, &tables)?;
            }
            Rvalue::Convert { predicate, .. } => {
                self.predicate(current, predicate, &tables)?;
            }
            Rvalue::Pack { tag, .. } => self.ty(current, tag, &tables)?,
            Rvalue::Native { op, .. } => {
                self.check(current, Space::Declaration, *op)?;
                if tables.declarations.get(*op).is_none() {
                    return Err(Self::invalid());
                }
            }
            Rvalue::Use(_)
            | Rvalue::Admit { .. }
            | Rvalue::Tuple(_)
            | Rvalue::Array(_)
            | Rvalue::Repeat {
                length: Length::Fixed(_),
                ..
            }
            | Rvalue::Field(_, _)
            | Rvalue::Length(_) => (),
        }
        Ok(())
    }
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn run(&mut self) -> Result<(), crate::value::Reason> {
        use crate::mir::{Callee, Statement, Terminator, Witness};
        while let Some((body_index, block_index)) = self.pending.pop() {
            self.at = crate::admission::Locator {
                body: Some(body_index),
                block: Some(block_index),
                ..crate::admission::Locator::default()
            };
            self.work.nodes(1)?;
            let mut known_body = false;
            let mut known = false;
            for prior in &self.seen {
                self.work.proof(1)?;
                known_body |= prior.0 == body_index;
                if *prior == (body_index, block_index) {
                    known = true;
                    break;
                }
            }
            if known {
                continue;
            }
            let program = self.program;
            let body =
                program.bodies.get(body_index).ok_or_else(Self::invalid)?;
            let block =
                body.blocks.get(block_index).ok_or_else(Self::invalid)?;
            if !known_body {
                self.body(body_index)?;
            }
            if block.nodes.len() != self.work.sum(block.statements.len(), 1)? {
                return Err(Self::invalid());
            }
            self.work.edges(1)?;
            self.seen.push((body_index, block_index));
            for (index, node) in block.nodes.iter().enumerate() {
                self.work.nodes(1)?;
                let tables = program.tables.borrow();
                if !self.empty_unit_body(body_index, &tables)? {
                    self.check(body_index, Space::Node, *node)?;
                    let original =
                        tables.nodes.get(*node).ok_or_else(Self::invalid)?;
                    self.check(
                        body_index,
                        Space::Namespace,
                        original.namespace,
                    )?;
                    self.at.node = Some(*node);
                    self.at.span = original.span;
                } else if !Self::unit_placeholder(block, index) {
                    return Err(Self::invalid());
                }
                let Some(statement) = block.statements.get(index) else {
                    break;
                };
                super::globals::in_statement(statement, &mut |operand| {
                    self.operand(body_index, operand)
                })?;
                match statement {
                    Statement::Assign(dest, value) => {
                        if *dest >= body.locals.len() {
                            return Err(Self::invalid());
                        }
                        self.rvalue(body_index, value)?;
                    }
                    Statement::Charge(nodes) => {
                        self.work.proof(
                            u64::try_from(nodes.len())
                                .map_err(|_| self.work.overflow())?,
                        )?;
                        for node in nodes {
                            self.check(body_index, Space::Node, *node)?;
                            if tables.nodes.get(*node).is_none() {
                                return Err(Self::invalid());
                            }
                        }
                    }
                    Statement::Store { definition, .. } => {
                        self.check(body_index, Space::Definition, *definition)?;
                        if tables.definitions.get(*definition).is_none() {
                            return Err(Self::invalid());
                        }
                    }
                    Statement::Enter { entry, .. } => {
                        self.check(body_index, Space::Entry, *entry)?;
                        let entry = tables
                            .entries
                            .get(*entry)
                            .ok_or_else(Self::invalid)?;
                        self.predicate(body_index, &entry.predicate, &tables)?;
                    }
                    Statement::Push { key, .. } => {
                        self.check(body_index, Space::Key, *key)?;
                        if tables.keys.get(*key).is_none() {
                            return Err(Self::invalid());
                        }
                    }
                    Statement::Pop | Statement::Line(_) => (),
                }
            }
            super::globals::in_terminator(&block.terminator, &mut |operand| {
                self.operand(body_index, operand)
            })?;
            match &block.terminator {
                Terminator::Goto(target) => self.queue(body_index, *target)?,
                Terminator::Switch {
                    cases, otherwise, ..
                } => {
                    for (_, target) in cases {
                        self.work.proof(1)?;
                        self.queue(body_index, *target)?;
                    }
                    if let Some(target) = otherwise {
                        self.queue(body_index, *target)?;
                    }
                }
                Terminator::Test {
                    predicate,
                    pass,
                    fail,
                    ..
                } => {
                    self.predicate(
                        body_index,
                        predicate,
                        &program.tables.borrow(),
                    )?;
                    self.queue(body_index, *pass)?;
                    self.queue(body_index, *fail)?;
                }
                Terminator::Call {
                    callee,
                    meanings,
                    dest,
                    target,
                    ..
                } => {
                    let tables = program.tables.borrow();
                    if *dest >= body.locals.len() {
                        return Err(Self::invalid());
                    }
                    for ty in meanings {
                        self.ty(body_index, ty, &tables)?;
                    }
                    match callee {
                        Callee::Body(body) => self.queue(*body, 0)?,
                        Callee::Host(index) | Callee::Native(index) => {
                            self.check(body_index, Space::Declaration, *index)?;
                            if tables.declarations.get(*index).is_none() {
                                return Err(Self::invalid());
                            }
                        }
                        Callee::Derived { ty, .. } => {
                            self.ty(body_index, ty, &tables)?;
                        }
                        Callee::Dispatch { member, witness } => {
                            self.check(body_index, Space::Dispatch, *member)?;
                            if tables.dispatch.get(*member).is_none() {
                                return Err(Self::invalid());
                            }
                            match witness {
                                Witness::Meaning(ty) => {
                                    self.ty(body_index, ty, &tables)?;
                                }
                                Witness::Value(_) => (),
                            }
                        }
                        Callee::Value(_) => (),
                    }
                    self.queue(body_index, *target)?;
                }
                Terminator::Return | Terminator::Unreachable => (),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod code_reference_tests {
    use super::*;
    use crate::{
        admission::{RunError, RunLimits},
        mir::{Operand, Rvalue, Statement, Terminator},
    };
    use alloc::{vec, vec::Vec};

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn genuine_reachable_cfg_references_are_bounded_and_never_execute() {
        let module=crate::parse::parse(crate::lex::lex("type Pair<T> { left: T, right: T }\nidentity = x => x\nmake = x => { y => (x,y) }\nf: Integer -> Integer = { 0 => 7, x => x + 1 }\nr = Pair 1 2\na = [r.left, f 0]\n((make 7) \"s\", identity a)")).unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let shapes = compiled
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        let roots = [compiled.program.main];
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let sites =
            program_references(&compiled.program, &shapes, &roots, &meter)
                .unwrap();
        assert!(sites.contains(&(compiled.program.main, 0)));
        assert!(
            sites.iter().any(|(body, _)| *body != compiled.program.main),
            "actual emitted closure/direct-call bodies contribute references"
        );
        assert!(
            sites.iter().any(|(_, block)| *block != 0),
            "original pattern CFG successors contribute references"
        );
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        assert_eq!(
            program_references(
                &compiled.program,
                &shapes,
                &roots,
                &Rc::new(RunMeter::new(exact))
            )
            .unwrap(),
            sites
        );
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            for zero in [false, true] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = if zero { 0 } else { limits.nodes - 1 }
                    }
                    RunBound::Edges => {
                        limits.edges = if zero { 0 } else { limits.edges - 1 }
                    }
                    RunBound::Work => {
                        limits.work = if zero { 0 } else { limits.work - 1 }
                    }
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(program_references(&compiled.program,&shapes,&roots,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
        }
        // Mechanical metadata corruptions are distinct from the genuine source
        // above and cannot construct an Executable or an admission permit.
        for case in 0..4 {
            let mut program = compiled.program.clone();
            let main = program.main;
            match case {
                0 => {
                    program.bodies[main].blocks[0].terminator =
                        Terminator::Goto(usize::MAX);
                }
                1 => {
                    program.bodies[main].blocks[0].statements.insert(
                        0,
                        Statement::Assign(
                            usize::MAX,
                            Rvalue::Use(Operand::Const(0)),
                        ),
                    );
                    let node = program.bodies[main].node;
                    program.bodies[main].blocks[0].nodes.insert(0, node);
                }
                2 => {
                    program.bodies[main].blocks[0].statements.insert(
                        0,
                        Statement::Line(Operand::Hidden(usize::MAX)),
                    );
                    let node = program.bodies[main].node;
                    program.bodies[main].blocks[0].nodes.insert(0, node);
                }
                3 => program.bodies[main].blocks[0].nodes[0] = usize::MAX,
                _ => unreachable!(),
            }
            assert!(matches!(
                program_references(
                    &program,
                    &shapes,
                    &[main],
                    &Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidReference { .. })
            ));
            crate::compile::admission::drain_program(&mut program);
        }
        assert_eq!(
            program_references(
                &compiled.program,
                &shapes,
                &roots,
                &Rc::new(RunMeter::new(RunLimits::default()))
            )
            .unwrap(),
            sites,
            "refused scratch scans leave authentic source intact"
        );
    }
    #[test]
    fn actual_function_constant_adds_its_physical_body_to_reference_work() {
        let module = crate::parse::parse(crate::lex::lex(
            "make = x => { y => (x,y) }\nmake 7",
        ))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = super::super::Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let crate::embed::Outcome::Done(Ok(function)) = outcome else {
            panic!("genuine closure value")
        };
        let crate::value::Value::Function(closure) = &function else {
            panic!("returned closure")
        };
        assert!(matches!(
            closure.captures.as_slice(),
            [crate::value::Value::Int(7)]
        ));
        let mut program = machine.program().unwrap().clone();
        let main = program.main;
        let body = closure.body;
        let constant = program.constants.len();
        program.constants.push(function.clone());
        // Mechanical constant installation isolates the edge; the original
        // compiler does not emit Function constants. This is not a producer.
        let node = program.bodies[main].node;
        program.bodies[main].blocks[0] = crate::mir::Block {
            statements: vec![Statement::Line(Operand::Const(constant))],
            terminator: Terminator::Return,
            nodes: vec![node, node],
        };
        let visited = program_references(
            &program,
            &shapes,
            &[main],
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(visited.contains(&(body, 0)));
        assert!(matches!(
            closure.captures.as_slice(),
            [crate::value::Value::Int(7)]
        ));
        crate::compile::admission::drain_program(&mut program);
    }
    // A program of declarations only has no node, so its main is exempt
    // from the node lookup; a forged statement there has no node to fault
    // at and is refused.
    #[test]
    fn an_exempt_main_holds_only_what_cannot_fault() {
        let module =
            crate::parse::parse(crate::lex::lex("type X { n: Integer }"))
                .unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(compiled.program.tables.borrow().nodes.is_empty());
        let shapes = compiled
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        let main = compiled.program.main;
        let scan = |program: &crate::mir::Program| {
            program_references(
                program,
                &shapes,
                &[main],
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
        };
        assert!(scan(&compiled.program).is_ok());
        let block = &compiled.program.bodies[main].blocks[0];
        let unit_constant = block
            .statements
            .iter()
            .find_map(|statement| match statement {
                Statement::Assign(_, Rvalue::Use(operand)) => Some(*operand),
                _ => None,
            })
            .expect("the unit body copies its constant");
        let mut program = compiled.program.clone();
        program.bodies[main].blocks[0]
            .statements
            .insert(0, Statement::Line(unit_constant));
        program.bodies[main].blocks[0].nodes.insert(0, 0);
        assert!(matches!(
            scan(&program),
            Err(RunError::InvalidReference { .. })
        ));
        crate::compile::admission::drain_program(&mut program);
    }
}

#[cfg(test)]
mod call_context_tests {
    use super::*;
    use crate::{
        admission::RunLimits,
        embed::{Outcome, Reply, Request},
        value::Value,
    };
    use alloc::vec::Vec;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn genuine_nested_call_projects_parameters_result_and_witnesses_once() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module = crate::parse::parse(crate::lex::lex(
            "outer = x => { y => echo (x,y) }\n(outer 7) \"s\"",
        ))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = super::super::Machine::new(None);
        let outcome = evaluate_prepared(
            &mut machine,
            &compiled.program,
            |machine, program, mapping| {
                install_shapes(
                    machine,
                    program,
                    mapping,
                    &compiled.shapes,
                    &RunMeter::new(RunLimits::default()),
                )?;
                install_meter(
                    machine,
                    Rc::new(RunMeter::new(RunLimits::default())),
                );
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Request(Request::Call { arguments, .. }) = outcome else {
            panic!("real nested echo")
        };
        assert!(
            matches!(arguments.as_slice(),[Value::Tuple(parts)] if matches!(parts.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s"))
        );
        let program = machine.joined();
        let frame = machine
            .frames
            .iter()
            .rev()
            .find_map(|frame| {
                if let super::super::Frame::Body(frame) = frame {
                    Some(frame)
                } else {
                    None
                }
            })
            .unwrap();
        let site = (frame.body, frame.block);
        let shape = machine.admission_shapes[frame.body].as_ref().unwrap();
        let tables = program.tables.borrow();
        let prelude = crate::value::Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let string = prelude.string.unwrap();
        let pair = |ty: &Type| {
            assert!(
                matches!(ty,Type::Tuple(parts) if matches!(parts.as_slice(),[Type::Meaning {index:a,arguments:x},Type::Meaning {index:b,arguments:y}] if *a==integer && *b==string && x.is_empty() && y.is_empty()))
            );
        };
        let fuel = machine.charged();
        let projected = call_context(
            &program,
            &machine.admission_shapes,
            site,
            &frame.meanings,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert_eq!(projected.parameters().len(), 1);
        pair(&projected.parameters()[0]);
        pair(projected.result());
        assert_eq!(projected.witnesses().len(), 1);
        pair(&projected.witnesses()[0]);
        let (parameters, result, witnesses) = pending_shape(&machine).unwrap();
        assert_eq!(parameters.len(), 1);
        pair(&parameters[0]);
        pair(result);
        assert_eq!(witnesses.len(), 1);
        pair(&witnesses[0]);
        // Mechanical alias stress uses the genuine body's two original IDs;
        // it does not alter the live frame or manufacture a source inference.
        let body = &program.bodies[frame.body];
        let Type::Parameter(a) = shape.captures.0[0] else {
            panic!("original capture binder")
        };
        let Type::Parameter(b) = body.locals[1].ty else {
            panic!("original argument binder")
        };
        assert_ne!(a, b);
        assert_eq!(body.hidden.len() + shape.parameters.len(), 2);
        let mut aliases = Forest::default();
        for parameter in body.hidden.iter().chain(&shape.parameters) {
            aliases.0.push(if *parameter == a {
                Type::Parameter(b)
            } else {
                assert_eq!(*parameter, b);
                Type::Meaning {
                    index: integer,
                    arguments: Vec::new(),
                }
            });
        }
        let alias = call_context(
            &program,
            &machine.admission_shapes,
            site,
            &aliases.0,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let once = |ty: &Type| {
            assert!(
                matches!(ty,Type::Tuple(parts) if matches!(parts.as_slice(),[Type::Parameter(first),Type::Meaning {index,..}] if *first==b && *index==integer))
            );
        };
        once(&alias.parameters()[0]);
        once(alias.result());
        once(&alias.witnesses()[0]);
        assert_eq!(machine.charged(), fuel);
        drop(tables);
        let reply = arguments[0].clone();
        let Outcome::Done(Ok(Value::Tuple(done))) =
            machine.reply(&program, Reply::Value(Ok(reply.clone())))
        else {
            panic!("nested result")
        };
        assert!(
            matches!(done.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s")
        );
        let mut legacy = super::super::Machine::new(None);
        assert!(matches!(
            legacy.run(&compiled.program),
            Outcome::Request(Request::Call { .. })
        ));
        assert!(matches!(
            legacy.reply(&compiled.program, Reply::Value(Ok(reply))),
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        assert_eq!(
            machine.charged(),
            legacy.charged(),
            "metadata projection preserves original runtime fuel"
        );
    }
}

#[cfg(test)]
mod instantiation_scope_tests {
    use super::*;
    use crate::admission::RunLimits;
    use alloc::{vec, vec::Vec};

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn explicit_caller_arguments_are_atomic_and_fallback_substitution_is_parallel(
    ) {
        let executable=crate::admission::producer::Executable::check_source("type W<A,B> { unit: () }\nimpl W<a,b> { probe: () -> Integer = _ => { x: W<a,b> = W ()\ny: W<c,c> = W ()\n0 }, call: Self -> Integer = self => Self.probe () }\nx: W<Integer,String> = W ()\nx.call",crate::decl::Declarations::new(),Vec::new(),crate::check::Options::default(),crate::admission::Limits::default(),crate::admission::ProducerLimits::default()).unwrap();
        let compiled = &executable.0;
        let tables = compiled.program.tables.borrow();
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "probe")
            .unwrap();
        let body_index = compiled
            .shapes
            .iter()
            .position(|shape| {
                shape.owner
                    == Some(ir::InstantiationTarget::Definition(definition))
            })
            .unwrap();
        let body = &compiled.program.bodies[body_index];
        let shape = &compiled.shapes[body_index];
        assert!(body.hidden.is_empty());
        assert_eq!(tables.definitions[definition].parameters.len(), 2);
        let a = tables.definitions[definition].parameters[0];
        let b = tables.definitions[definition].parameters[1];
        let c = *shape
            .parameters
            .iter()
            .find(|parameter| **parameter != a && **parameter != b)
            .expect("original annotation-only binder");
        let original = tables
            .instantiations
            .iter()
            .find(|record| {
                record.target == ir::InstantiationTarget::Definition(definition)
            })
            .unwrap();
        let integer = crate::value::Prelude::new(&tables).integer.unwrap();
        // Mechanical overlap uses the genuine source target and original formal
        // order, not a manufactured successful source inference or executable.
        let mut record = original.clone();
        record.bindings = Rc::new(ir::InstantiationBindings {
            parameters: vec![a, b],
            arguments: Forest(vec![
                Type::Parameter(b),
                Type::Meaning {
                    index: integer,
                    arguments: Vec::new(),
                },
            ]),
        });
        let initial = || {
            Forest(
                shape
                    .parameters
                    .iter()
                    .map(|id| {
                        if *id == c {
                            Type::Tuple(vec![Type::Parameter(a)])
                        } else {
                            Type::Parameter(*id)
                        }
                    })
                    .collect(),
            )
        };
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let work = super::super::resource::Work::bounded(Rc::clone(&meter));
        let mut meanings = initial();
        apply_instantiation(
            body,
            shape,
            &mut meanings,
            &record,
            &tables,
            &work,
        )
        .unwrap();
        for (id, ty) in shape.parameters.iter().zip(&meanings.0) {
            if *id == a {
                assert!(matches!(ty,Type::Parameter(value) if *value==b));
            } else if *id == b {
                assert!(
                    matches!(ty,Type::Meaning {index,arguments} if *index==integer&&arguments.is_empty())
                );
            } else {
                assert_eq!(*id, c);
                assert!(
                    matches!(ty,Type::Tuple(parts) if matches!(parts.as_slice(),[Type::Parameter(value)] if *value==b))
                );
            }
        }
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        let mut meanings = initial();
        apply_instantiation(
            body,
            shape,
            &mut meanings,
            &record,
            &tables,
            &super::super::resource::Work::bounded(Rc::new(RunMeter::new(
                exact,
            ))),
        )
        .unwrap();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                RunBound::Members => unreachable!(),
            }
            let meter = Rc::new(RunMeter::new(limits));
            let mut meanings = initial();
            assert!(apply_instantiation(
                body,
                shape,
                &mut meanings,
                &record,
                &tables,
                &super::super::resource::Work::bounded(Rc::clone(&meter))
            )
            .is_err());
            assert_eq!(meter.exhausted(), Some(bound));
        }
    }
}

#[cfg(test)]
mod generic_guard_context_tests {
    use super::*;
    use crate::{
        admission::RunLimits,
        embed::{Outcome, Reply, Request},
        value::Value,
    };
    use alloc::{vec, vec::Vec};

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn genuine_generic_retained_tests_separate_creator_witnesses_and_local_suffixes(
    ) {
        for name in ["Integer", "String"] {
            let mut declarations = crate::decl::Declarations::new();
            declarations.module("host",&alloc::format!("pub items: () -> Vec<{name}>\npub after: () -> Integer\npub save: a -> ()")).unwrap();
            let source=super::super::resource::tests::CAPTURE_SOURCE
                .replace("type Sorted<T: Ord>: Vec<T> where is_sorted self","type Marker<T> { unit: () }\ntype Sorted<T: Ord>: Vec<T> where { marker: Marker<b> = Marker ()\nis_sorted self }")
                .replace("apply = f x => f x","apply = f x => { host.save f\nf x }");
            let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
            let unit = crate::check::check(
                &module,
                &declarations,
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let compiled = crate::compile::admission::compile(
                &unit,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let mut machine = super::super::Machine::new(None);
            let outcome = evaluate_prepared(
                &mut machine,
                &compiled.program,
                |machine, program, mapping| {
                    install_shapes(
                        machine,
                        program,
                        mapping,
                        &compiled.shapes,
                        &RunMeter::new(RunLimits::default()),
                    )?;
                    install_meter(
                        machine,
                        Rc::new(RunMeter::new(RunLimits::default())),
                    );
                    Ok::<_, crate::admission::PrepareError>(())
                },
            )
            .unwrap();
            let Outcome::Request(Request::Call { declaration, .. }) = outcome
            else {
                panic!("original items request")
            };
            assert_eq!(
                machine.joined().tables.borrow().declarations[declaration]
                    .label,
                "items"
            );
            let values = if name == "Integer" {
                vec![Value::Int(1), Value::Int(2)]
            } else {
                vec![Value::text("a"), Value::text("b")]
            };
            let outcome = machine.reply(
                &compiled.program,
                Reply::Value(Ok(Value::Seq(Rc::new(values)))),
            );
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("original post-Enter save request")
            };
            let program = machine.joined();
            let tables = program.tables.borrow();
            assert_eq!(tables.declarations[declaration].label, "save");
            let [Value::Function(closure)] = arguments.as_slice() else {
                panic!("actual escaped guarded callback")
            };
            assert!(!closure.guards.is_empty());
            let prelude = crate::value::Prelude::new(&tables);
            let expected = if name == "Integer" {
                prelude.integer.unwrap()
            } else {
                prelude.string.unwrap()
            };
            let fuel = machine.charged();
            let mut found = 0;
            for guard in &closure.guards {
                let meter = Rc::new(RunMeter::new(RunLimits::default()));
                let mut projected = None;
                guard_test_contexts(
                    &program,
                    &machine.admission_shapes,
                    guard,
                    TestReach::References,
                    &meter,
                    |body, meanings, _direct| {
                        assert!(projected.is_none());
                        projected = Some((body, meanings));
                        Ok(())
                    },
                )
                .unwrap();
                let Some((body, meanings)) = projected else {
                    continue;
                };
                found += 1;
                let dormant = crate::value::Guard {
                    spot: guard.spot,
                    entry: guard.entry,
                    predicate: ir::Predicate::All(vec![
                        ir::Predicate::Function {
                            parameter: alloc::boxed::Box::new(
                                guard.predicate.clone(),
                            ),
                            result: alloc::boxed::Box::new(ir::Predicate::All(
                                Vec::new(),
                            )),
                        },
                    ]),
                    witnesses: Rc::clone(&guard.witnesses),
                };
                let mut dormant_count = 0;
                guard_test_contexts(
                    &program,
                    &machine.admission_shapes,
                    &dormant,
                    TestReach::Value,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                    |_, _, _| {
                        dormant_count += 1;
                        Ok(())
                    },
                )
                .unwrap();
                assert_eq!(dormant_count,0,"ordinary Function beneath All never executes its Test children");
                let mut invalid = (*program).clone();
                let test = invalid
                    .tests
                    .iter()
                    .position(|known| *known == Some(body))
                    .unwrap();
                invalid.tests[test] = None;
                assert!(matches!(guard_test_contexts(&invalid,&machine.admission_shapes,&dormant,TestReach::Value,&Rc::new(RunMeter::new(RunLimits::default())),|_,_,_|Ok(())),Err(crate::admission::RunError::InvalidInputReference {..})),"dormant Function syntax still validates original Test body mapping");
                let raw = &program.bodies[body];
                let shape = machine.admission_shapes[body].as_ref().unwrap();
                assert_eq!(
                    raw.hidden.len(),
                    1,
                    "one original Sorted owner parameter"
                );
                assert!(
                    !shape.parameters.is_empty(),
                    "fresh annotation-only Marker<b> is in the private suffix"
                );
                assert!(!guard.witnesses.is_empty());
                assert!(
                    raw.hidden.iter().any(|parameter| !guard
                        .witnesses
                        .iter()
                        .any(|(id, _)| id == parameter)),
                    "test formals and creator capture IDs are distinct"
                );
                assert!(
                    matches!(&meanings.0[0],Type::Meaning {index,arguments} if *index==expected&&arguments.is_empty())
                );
                for (parameter, meaning) in
                    shape.parameters.iter().zip(&meanings.0[raw.hidden.len()..])
                {
                    assert!(
                        matches!(meaning,Type::Parameter(actual) if actual==parameter),
                        "local suffix retains its original scope"
                    );
                }
                let call = raw
                    .blocks
                    .iter()
                    .enumerate()
                    .find_map(|(block, body)| {
                        matches!(
                            body.terminator,
                            crate::mir::Terminator::Call {
                                callee: crate::mir::Callee::Body(_),
                                ..
                            }
                        )
                        .then_some(block)
                    })
                    .expect("original is_sorted invocation");
                let actual = call_context(
                    &program,
                    &machine.admission_shapes,
                    (body, call),
                    &meanings.0,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
                assert!(
                    matches!(actual.parameters(),[Type::Meaning {index,arguments}] if Some(*index)==prelude.vec&&matches!(arguments.as_slice(),[Type::Meaning {index,..}] if *index==expected))
                );
                assert!(
                    matches!(actual.result(),Type::Meaning {index,..} if Some(*index)==prelude.bool)
                );
                assert!(
                    matches!(actual.witnesses(),[Type::Meaning {index,..}] if *index==expected)
                );
                let used = meter.charges();
                let exact = RunLimits {
                    nodes: used.nodes,
                    edges: used.edges,
                    members: used.members,
                    work: used.work,
                };
                guard_test_contexts(
                    &program,
                    &machine.admission_shapes,
                    guard,
                    TestReach::References,
                    &Rc::new(RunMeter::new(exact)),
                    |_, _, _| Ok(()),
                )
                .unwrap();
                for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work]
                {
                    let mut limits = exact;
                    match bound {
                        RunBound::Nodes => limits.nodes -= 1,
                        RunBound::Edges => limits.edges -= 1,
                        RunBound::Work => limits.work -= 1,
                        RunBound::Members => unreachable!(),
                    }
                    assert!(
                        matches!(guard_test_contexts(&program,&machine.admission_shapes,guard,TestReach::References,&Rc::new(RunMeter::new(limits)),|_,_,_|Ok(())),Err(crate::admission::RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                    );
                }
            }
            assert!(found > 0);
            assert_eq!(machine.charged(), fuel);
        }
    }
}

#[cfg(test)]
mod prototype_conversion_tests {
    use super::*;
    use crate::{
        admission::{Charges, RunError, RunLimits},
        types::{LengthState, Type as S},
    };
    use alloc::{boxed::Box, vec, vec::Vec};
    fn number(n: u64) -> Type {
        Type::Number(n.into())
    }
    fn tables() -> ir::Tables {
        let mut tables = ir::Tables::default();
        for _ in 0..2 {
            tables.meanings.push(ir::Meaning {
                resource: false,
                parameter_kinds: vec![true, false],
                label: "same display text".into(),
                namespace: 0,
                parameters: vec![0, 1],
                constructors: Vec::new(),
            });
        }
        tables.session_meanings.extend([None, None]);
        tables
    }
    fn root(length: Type) -> Type {
        Type::Tuple(vec![
            Type::Meaning {
                index: 0,
                arguments: vec![Type::Unit, length],
            },
            Type::Packed(vec![Type::Unit, Type::Not(Box::new(Type::Unit))]),
            Type::All(vec![
                Type::Unit,
                Type::Sum(vec![
                    Type::Tuple(vec![]),
                    Type::Tuple(vec![Type::Unit]),
                ]),
            ]),
            Type::Function {
                parameter: Box::new(Type::Unit),
                result: Box::new(Type::Array {
                    element: Box::new(Type::Unit),
                    length: Box::new(Type::Parameter(0)),
                }),
            },
        ])
    }
    fn solve(limits: RunLimits) -> (Result<(), RunError>, Charges) {
        let meter = Rc::new(RunMeter::new(limits));
        let result = (|| {
            let tables = tables();
            let mut proof = Prototype::new(Rc::clone(&meter))?;
            let left = proof.convert(
                &root(Type::Sum(vec![Type::Parameter(0), number(1)])),
                PrototypeNamespace::Image(0),
                false,
                &tables,
            )?;
            let mut actual = root(number(3));
            let Type::Tuple(parts) = &mut actual else {
                unreachable!()
            };
            let Type::Function { result, .. } = &mut parts[3] else {
                unreachable!()
            };
            let Type::Array { length, .. } = &mut **result else {
                unreachable!()
            };
            **length = number(2);
            let actual = Forest(vec![actual]);
            let right = proof.convert(
                &actual.0[0],
                PrototypeNamespace::Image(1),
                false,
                &tables,
            )?;
            assert!(proof.equation(&left.0[0], &right.0[0])?);
            assert_eq!(proof.settle()?, LengthState::Settled);
            let mut charge = |nodes, edges, work| {
                meter
                    .reserve(Charges {
                        nodes,
                        edges,
                        work,
                        ..Default::default()
                    })
                    .map_err(|_| ())
            };
            let solved = proof
                .subst
                .apply_using(
                    &left.0[0],
                    &mut crate::types::TypeWork::bounded(&mut charge),
                )
                .map_err(|_| proof.limit())?;
            let projected = proof.projected(&solved.0[0])?;
            assert!(types_equal(&projected.0[0], &actual.0[0], &meter)?);
            let var = proof
                .variables
                .iter()
                .find(|(scope, formal, id, _, _)| {
                    (*scope, *formal, *id) == (0, false, 0)
                })
                .unwrap()
                .4;
            let mut charge = |nodes, edges, work| {
                meter
                    .reserve(Charges {
                        nodes,
                        edges,
                        work,
                        ..Default::default()
                    })
                    .map_err(|_| ())
            };
            let solved = proof
                .subst
                .apply_using(
                    &S::Var(var),
                    &mut crate::types::TypeWork::bounded(&mut charge),
                )
                .map_err(|_| proof.limit())?;
            assert!(matches!(&solved.0[0],S::Number(n) if n.to_u64()==Some(2)));
            Ok(())
        })();
        (result, meter.charges())
    }
    #[test]
    fn constructors_numeric_roles_and_exact_conversion_limits() {
        let (result, used) = solve(RunLimits::default());
        result.unwrap();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            work: used.work,
            ..RunLimits::default()
        };
        solve(exact).0.unwrap();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            for zero in [false, true] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = if zero { 0 } else { used.nodes - 1 }
                    }
                    RunBound::Edges => {
                        limits.edges = if zero { 0 } else { used.edges - 1 }
                    }
                    RunBound::Work => {
                        limits.work = if zero { 0 } else { used.work - 1 }
                    }
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(solve(limits).0,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
        }
    }
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn image_namespaces_kinds_and_numeric_sessions_are_distinct() {
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut proof = Prototype::new(Rc::clone(&meter)).unwrap();
        let tables = tables();
        let formal = proof
            .convert(
                &Type::Parameter(0),
                PrototypeNamespace::Formal(1),
                false,
                &tables,
            )
            .unwrap();
        let image = proof
            .convert(
                &Type::Parameter(1),
                PrototypeNamespace::Image(1),
                false,
                &tables,
            )
            .unwrap();
        assert!(proof.equation(&formal.0[0], &image.0[0]).unwrap());
        let other_formal = proof
            .convert(
                &Type::Parameter(1),
                PrototypeNamespace::Formal(1),
                false,
                &tables,
            )
            .unwrap();
        assert!(proof.equation(&other_formal.0[0], &S::Unit).unwrap());
        let function = proof
            .convert(
                &Type::Function {
                    parameter: Box::new(Type::Unit),
                    result: Box::new(Type::Unit),
                },
                PrototypeNamespace::Image(2),
                false,
                &tables,
            )
            .unwrap();
        assert!(
            proof.equation(&image.0[0], &function.0[0]).unwrap(),
            "formal1 is not image1; projection is one pass"
        );
        let independent = proof
            .convert(
                &Type::Parameter(1),
                PrototypeNamespace::Image(2),
                false,
                &tables,
            )
            .unwrap();
        assert!(proof.equation(&independent.0[0], &S::Unit).unwrap());
        assert!(
            matches!(
                proof.convert(
                    &Type::Parameter(1),
                    PrototypeNamespace::Image(1),
                    true,
                    &tables
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "one scoped binder has one kind"
        );
        let first = proof
            .convert(
                &Type::Session(0),
                PrototypeNamespace::Image(0),
                true,
                &tables,
            )
            .unwrap();
        let second = proof
            .convert(
                &Type::Session(1),
                PrototypeNamespace::Image(0),
                true,
                &tables,
            )
            .unwrap();
        assert!(
            !proof.equation(&first.0[0], &second.0[0]).unwrap(),
            "distinct numeric Session atoms cannot cancel"
        );
        assert!(
            matches!(
                proof.convert(
                    &Type::Session(0),
                    PrototypeNamespace::Image(0),
                    false,
                    &tables
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "Session roles remain consistent across equations"
        );
        assert!(
            matches!(
                proof.convert(
                    &Type::Unit,
                    PrototypeNamespace::Image(0),
                    true,
                    &tables
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "numeric sums never admit nominal/type terms"
        );
        let left = proof
            .convert(
                &Type::Meaning {
                    index: 0,
                    arguments: vec![Type::Unit, number(2)],
                },
                PrototypeNamespace::Image(0),
                false,
                &tables,
            )
            .unwrap();
        let right = proof
            .convert(
                &Type::Meaning {
                    index: 1,
                    arguments: vec![Type::Unit, number(2)],
                },
                PrototypeNamespace::Image(0),
                false,
                &tables,
            )
            .unwrap();
        assert!(!proof.equation(&left.0[0],&right.0[0]).unwrap(),"same display label never merges distinct physical nominal identities");
        let projected = proof.projected(&left.0[0]).unwrap();
        assert!(
            matches!(&projected.0[0],Type::Meaning {index:0,arguments} if arguments.len()==2)
        );
    }
    #[test]
    fn deep_conversion_projection_and_refusal_cleanup_are_iterative() {
        extern crate std;
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let mut root = Forest(vec![Type::Unit]);
                for _ in 0..20_000 {
                    let parts = core::mem::take(&mut root.0);
                    root.0.push(Type::Tuple(parts));
                }
                let tables = tables();
                for nodes in [300, 30_000] {
                    let limits = RunLimits {
                        nodes,
                        ..RunLimits::default()
                    };
                    let mut refused =
                        Prototype::new(Rc::new(RunMeter::new(limits))).unwrap();
                    assert!(matches!(
                        refused.convert(
                            &root.0[0],
                            PrototypeNamespace::Image(0),
                            false,
                            &tables
                        ),
                        Err(RunError::LimitExceeded {
                            bound: RunBound::Nodes,
                            ..
                        })
                    ));
                    assert_eq!(refused.meter.charges().nodes, nodes);
                    drop(refused);
                }
                let mut proof = Prototype::new(Rc::new(RunMeter::new(
                    RunLimits::default(),
                )))
                .unwrap();
                let source = proof
                    .convert(
                        &root.0[0],
                        PrototypeNamespace::Image(0),
                        false,
                        &tables,
                    )
                    .unwrap();
                let refused =
                    Prototype::new(Rc::new(RunMeter::new(RunLimits {
                        nodes: 30_000,
                        ..RunLimits::default()
                    })))
                    .unwrap();
                assert!(matches!(
                    refused.projected(&source.0[0]),
                    Err(RunError::LimitExceeded {
                        bound: RunBound::Nodes,
                        ..
                    })
                ));
                assert_eq!(refused.meter.charges().nodes, 30_000);
                drop(refused);
                let projected = proof.projected(&source.0[0]).unwrap();
                assert!(types_equal(&root.0[0], &projected.0[0], &proof.meter)
                    .unwrap());
                drop(projected);
                drop(source);
                drop(root);
                drop(proof);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod numeric_projection_tests {
    use super::*;
    use crate::admission::RunLimits;
    use alloc::{boxed::Box, vec, vec::Vec};
    fn sum() -> Type {
        Type::Sum(vec![Type::Number(3.into()), Type::Number(2.into())])
    }
    fn run(
        limits: RunLimits,
    ) -> (
        Result<Forest, crate::value::Reason>,
        crate::admission::Charges,
        Option<RunBound>,
    ) {
        let meter = Rc::new(RunMeter::new(limits));
        let work = super::super::resource::Work::bounded(Rc::clone(&meter));
        let mut tables = ir::Tables::default();
        tables.meanings.push(ir::Meaning {
            resource: false,
            parameter_kinds: vec![true, false],
            label: "Phantom".into(),
            namespace: 0,
            parameters: vec![0, 1],
            constructors: Vec::new(),
        });
        let mut roots = Forest(vec![
            sum(),
            Type::Sum(vec![Type::Tuple(vec![Type::Unit]), Type::Tuple(vec![])]),
            Type::Array {
                element: Box::new(Type::Unit),
                length: Box::new(Type::Sum(vec![
                    Type::Session(usize::MAX),
                    Type::Parameter(usize::MAX),
                    Type::Number(2.into()),
                    Type::Number(3.into()),
                ])),
            },
            Type::Meaning {
                index: 0,
                arguments: vec![
                    Type::Array {
                        element: Box::new(Type::Unit),
                        length: Box::new(sum()),
                    },
                    sum(),
                ],
            },
        ]);
        let result =
            normalize_projected(&mut roots, &tables, &work).map(|()| roots);
        (result, meter.charges(), meter.exhausted())
    }
    #[test]
    fn numeric_roles_preserve_original_ids_and_unclassified_roots_with_exact_quotas(
    ) {
        let (result, used, _) = run(RunLimits::default());
        let roots = result.unwrap();
        assert!(
            matches!(&roots.0[0],Type::Sum(parts) if matches!(parts.as_slice(),[Type::Number(a),Type::Number(b)] if a.to_u64()==Some(3)&&b.to_u64()==Some(2))),
            "standalone witness has no established numeric role"
        );
        assert!(
            matches!(&roots.0[1],Type::Sum(parts) if matches!(parts.as_slice(),[Type::Tuple(a),Type::Tuple(b)] if a.len()==1&&b.is_empty())),
            "contextual alternative order remains intact"
        );
        assert!(matches!(&roots.0[2],Type::Array {length,..} if matches!(&**length,Type::Sum(parts) if matches!(parts.as_slice(),[Type::Parameter(p),Type::Session(s),Type::Number(n)] if *p==usize::MAX&&*s==usize::MAX&&n.to_u64()==Some(5)))),"mechanical open syntax preserves usize identities above u32 without certifying references");
        assert!(
            matches!(&roots.0[3],Type::Meaning {arguments,..} if matches!(arguments.as_slice(),[Type::Array {length,..},Type::Number(n)] if matches!(&**length,Type::Number(m) if m.to_u64()==Some(5))&&n.to_u64()==Some(5))),
            "original nominal numeric roles include phantom parameters"
        );
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            work: used.work,
            ..RunLimits::default()
        };
        run(exact).0.unwrap();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            for zero in [false, true] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = if zero { 0 } else { used.nodes - 1 }
                    }
                    RunBound::Edges => {
                        limits.edges = if zero { 0 } else { used.edges - 1 }
                    }
                    RunBound::Work => {
                        limits.work = if zero { 0 } else { used.work - 1 }
                    }
                    RunBound::Members => unreachable!(),
                }
                let (result, _, failed) = run(limits);
                assert!(result.is_err());
                assert_eq!(failed, Some(bound));
            }
        }
    }
    #[test]
    fn large_numeric_normalization_and_deep_refusal_drop_use_original_kernel() {
        extern crate std;
        std::thread::Builder::new().stack_size(64*1024).spawn(|| {
            let large=crate::token::Magnitude::parse(&"9".repeat(1000),10).unwrap();let expected=crate::token::Magnitude::parse(&alloc::format!("1{}","0".repeat(1000)),10).unwrap();
            let mut roots=Forest(vec![Type::Array {element:Box::new(Type::Unit),length:Box::new(Type::Sum(vec![Type::Number(large),Type::Number(1.into())]))}]);
            for _ in 0..20_000 {let parts=core::mem::take(&mut roots.0);roots.0.push(Type::Tuple(parts));}
            let mut refused=Forest::default();let work=super::super::resource::Work::bounded(Rc::new(RunMeter::new(RunLimits::default())));refused.0.append(&mut super::super::resource::materialize(&roots.0[0],&[],&[],&ir::Tables::default(),&work,&mut Ok).unwrap().0);
            let meter=Rc::new(RunMeter::new(RunLimits {work:20_060,..RunLimits::default()}));assert!(normalize_projected(&mut refused,&ir::Tables::default(),&super::super::resource::Work::bounded(Rc::clone(&meter))).is_err());assert!(meter.exhausted().is_some());drop(refused);
            normalize_projected(&mut roots,&ir::Tables::default(),&work).unwrap();let mut ty=&roots.0[0];for _ in 0..20_000 {let Type::Tuple(parts)=ty else {panic!("original tuple structure")};ty=&parts[0];}
            assert!(matches!(ty,Type::Array {length,..} if matches!(&**length,Type::Number(n) if *n==expected)));drop(roots);
            let mut numeric=Forest(vec![sum()]);for _ in 0..20_000 {let parts=core::mem::take(&mut numeric.0);numeric.0.push(Type::Sum(parts));}let length=numeric.0.pop().unwrap();numeric.0.push(Type::Array {element:Box::new(Type::Unit),length:Box::new(length)});
            let meter=Rc::new(RunMeter::new(RunLimits {work:30_000,..RunLimits::default()}));assert!(normalize_projected(&mut numeric,&ir::Tables::default(),&super::super::resource::Work::bounded(Rc::clone(&meter))).is_err());assert_eq!(meter.exhausted(),Some(RunBound::Work));drop(numeric);
        }).unwrap().join().unwrap();
    }
}

#[cfg(test)]
mod packed_inspection_tests {
    use super::*;
    use crate::{
        admission::{Locator, RunError, RunLimits},
        value::{Closure, Packed, Value},
    };
    use alloc::{boxed::Box, vec, vec::Vec};
    fn callable(length: Type) -> Type {
        Type::Function {
            parameter: Box::new(Type::Unit),
            result: Box::new(Type::Array {
                element: Box::new(Type::Unit),
                length: Box::new(length),
            }),
        }
    }
    #[test]
    fn deferred_domain_inspection_never_omits_strict_membership_or_payload() {
        let source = callable(Type::Number(5.into()));
        let symbolic = Type::Packed(vec![
            callable(Type::Sum(vec![Type::Parameter(0), Type::Parameter(1)])),
            Type::Unit,
        ]);
        // Mechanical walker probe only: body reference certification is separate.
        let payload = Value::Function(Rc::new(Closure {
            body: 0,
            captures: Vec::new(),
            meanings: Vec::new(),
            filled: Vec::new(),
            guards: Vec::new(),
        }));
        let packed = Value::Packed(Rc::new(
            Packed::from_data(source.clone(), symbolic.clone(), &payload)
                .unwrap(),
        ));
        let tables = ir::Tables::default();
        let prelude = crate::value::Prelude::new(&tables);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        assert!(!visit_typed(
            &packed,
            &symbolic,
            &tables,
            &prelude,
            &meter,
            |_, _| Ok(())
        )
        .unwrap());
        for (defer, exact, expected) in [
            (false, false, (false, false)),
            (true, false, (true, true)),
            (true, true, (true, false)),
        ] {
            let ty = if exact {
                Type::Packed(vec![source.clone(), Type::Unit])
            } else {
                symbolic.clone()
            };
            let mut seen = 0;
            let actual=inspect_typed(&packed,&ty,&tables,&prelude,&meter,|value,ty|{if matches!(value,Value::Function(_)) {seen+=1;assert!(matches!(&ty.0[0],Type::Function {result,..} if matches!(&**result,Type::Array {length,..} if matches!(&**length,Type::Number(n) if n.to_u64()==Some(5)))));}Ok(())},|_,_,packed|Ok(Some((copy_type(packed.source_type(),&meter).map_err(RunError::from)?,defer)))).unwrap();
            assert_eq!(actual, expected);
            assert_eq!(seen, usize::from(expected.0));
        }
        let wrong = Value::Packed(Rc::new(
            Packed::from_data(source, symbolic.clone(), &Value::Int(7))
                .unwrap(),
        ));
        assert_eq!(
            inspect_typed(
                &wrong,
                &symbolic,
                &tables,
                &prelude,
                &meter,
                |_, _| Ok(()),
                |_, _, packed| Ok(Some((
                    copy_type(packed.source_type(), &meter)
                        .map_err(RunError::from)?,
                    true
                )))
            )
            .unwrap(),
            (false, true),
            "a descriptive source never certifies a wrong payload"
        );
        let invalid = RunError::InvalidInputReference {
            at: Locator::default(),
        };
        assert!(matches!(
            inspect_typed(
                &packed,
                &symbolic,
                &tables,
                &prelude,
                &meter,
                |_, _| Ok(()),
                |_, _, _| Err(invalid.clone())
            ),
            Err(RunError::InvalidInputReference { .. })
        ));
        assert_eq!(
            meter.exhausted(),
            None,
            "nonquota policy failure is not fabricated budget exhaustion"
        );
    }
}

#[cfg(test)]
mod proof_replay_tests {
    use super::*;
    use crate::{
        admission::{Locator, RunError, RunLimits},
        types::{SourceTypes, Type as S},
        value::{Closure, Value},
    };
    use alloc::{vec, vec::Vec};
    #[test]
    fn numeric_source_alignment_preserves_repeated_symbolic_lengths() {
        // Mechanical equation isolates source alignment; the graph test supplies
        // the genuine source creation and retained layout.
        let tables = ir::Tables::default();
        let prelude = crate::value::Prelude::new(&tables);
        let value = Value::Unit;
        let mut proof =
            Prototype::new(Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
        let array = || Type::Array {
            element: alloc::boxed::Box::new(Type::Unit),
            length: alloc::boxed::Box::new(Type::Sum(vec![
                Type::Parameter(7),
                Type::Parameter(7),
            ])),
        };
        let original = Type::Function {
            parameter: alloc::boxed::Box::new(array()),
            result: alloc::boxed::Box::new(array()),
        };
        assert!(
            proof
                .search(|proof, prefix, position, _| {
                    let left = proof.source_schema(&original, 1, &tables)?;
                    let right = proof.source_schema(&original, 2, &tables)?;
                    assert!(proof.equation(&left.0[0], &right.0[0])?);
                    let schemas = vec![(&value, 1, left), (&value, 2, right)];
                    match proof.freeze_sources(&schemas, prefix)? {
                        ProofStep::Compatible => proof.consistent_values_step(
                            Vec::new(),
                            &tables,
                            &prelude,
                            &schemas,
                            position,
                        ),
                        step => Ok(step),
                    }
                })
                .unwrap(),
            "alpha-equivalent numeric sources admit one shared requirement"
        );
    }
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn numeric_source_alignment_handles_sums_roles_and_quota_replay() {
        use alloc::boxed::Box;
        #[expect(
            clippy::too_many_lines,
            reason = "test scenario: one linear fixture and its assertions"
        )]
        #[expect(
            clippy::excessive_nesting,
            reason = "nesting ratchet: restructure when this function is next changed"
        )]
        fn run(
            case: usize,
            reverse: bool,
            limits: RunLimits,
        ) -> (
            Result<bool, RunError>,
            crate::admission::Charges,
            Option<RunBound>,
        ) {
            let tables = ir::Tables::default();
            let prelude = crate::value::Prelude::new(&tables);
            let value = Value::Unit;
            let meter = Rc::new(RunMeter::new(limits));
            let result = (|| {
                let mut proof = Prototype::new(Rc::clone(&meter))?;
                let result = proof.search(|proof, prefix, position, _| {
                    let array = |length| Type::Array {
                        element: Box::new(Type::Unit),
                        length: Box::new(length),
                    };
                    let sum = |id, other, constant: u64| {
                        Type::Sum(vec![
                            Type::Parameter(id),
                            Type::Parameter(other),
                            Type::Parameter(id),
                            Type::Number(constant.into()),
                        ])
                    };
                    let (left_type, right_type) = if case < 3 {
                        (
                            array(sum(7, 8, 3u64)),
                            array(if reverse {
                                Type::Sum(vec![
                                    Type::Parameter(8),
                                    Type::Parameter(7),
                                    Type::Number(
                                        (if case == 2 { 4u64 } else { 3 })
                                            .into(),
                                    ),
                                    Type::Parameter(7),
                                ])
                            } else {
                                sum(7, 8, if case == 2 { 4 } else { 3 })
                            }),
                        )
                    } else {
                        (array(Type::Parameter(7)), array(Type::Parameter(8)))
                    };
                    let left = proof.source_schema(&left_type, 1, &tables)?;
                    let right = proof.source_schema(
                        &right_type,
                        if case == 1 || case == 5 { 1 } else { 2 },
                        &tables,
                    )?;
                    let n = proof.variable(1, false, 7, true)?;
                    let m = proof.variable(
                        if case == 1 || case == 5 { 1 } else { 2 },
                        false,
                        if case < 3 { 7 } else { 8 },
                        true,
                    )?;
                    if case < 3 {
                        assert!(proof.equation(&left.0[0], &right.0[0])?);
                    } else if case == 3 || case == 4 {
                        let extra = proof.variable(9, false, 99, true)?;
                        assert!(proof.equation(
                            &S::Var(n),
                            &S::Sum(vec![S::Var(m), S::Var(extra)])
                        )?);
                        if case == 4 {
                            assert!(proof.equation(
                                &S::Var(extra),
                                &S::Number(1.into())
                            )?);
                        }
                    } else if case == 6 {
                        assert!(proof.equation(
                            &S::Var(n),
                            &S::Rigid("session0".into())
                        )?);
                    } else {
                        assert!(proof.equation(&S::Var(n), &S::Var(m))?);
                    }
                    let mut schemas = if reverse {
                        vec![(&value, 2, right), (&value, 1, left)]
                    } else {
                        vec![(&value, 1, left), (&value, 2, right)]
                    };
                    if case == 7 {
                        let other = proof.source_schema(
                            &Type::Parameter(77),
                            3,
                            &tables,
                        )?;
                        assert!(proof.equation(&S::Var(n), &other.0[0])?);
                        schemas.push((&value, 3, other));
                    }
                    match proof.freeze_sources(&schemas, prefix)? {
                        ProofStep::Compatible => proof.consistent_values_step(
                            Vec::new(),
                            &tables,
                            &prelude,
                            &schemas,
                            position,
                        ),
                        step => Ok(step),
                    }
                });
                assert!(proof.variables.is_empty());
                assert_eq!(proof.subst, crate::types::Subst::default());
                result
            })();
            (result, meter.charges(), meter.exhausted())
        }
        for case in 0..8 {
            for reverse in [false, true] {
                let (result, used, exhausted) =
                    run(case, reverse, RunLimits::default());
                assert_eq!(
                    result,
                    Ok(matches!(case, 0 | 1 | 3)),
                    "case {case}, reverse {reverse}"
                );
                assert_eq!(exhausted, None);
                if case != 3 {
                    continue;
                }
                for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work]
                {
                    let amount = match bound {
                        RunBound::Nodes => used.nodes as u64,
                        RunBound::Edges => used.edges as u64,
                        RunBound::Work => used.work,
                        RunBound::Members => unreachable!(),
                    };
                    for quota in [0, amount - 1, amount] {
                        let mut limits = RunLimits::default();
                        match bound {
                            RunBound::Nodes => {
                                limits.nodes = usize::try_from(quota).unwrap();
                            }
                            RunBound::Edges => {
                                limits.edges = usize::try_from(quota).unwrap();
                            }
                            RunBound::Work => limits.work = quota,
                            RunBound::Members => unreachable!(),
                        }
                        let (result, _, exhausted) = run(case, reverse, limits);
                        if quota == amount {
                            assert_eq!(result, Ok(true));
                            assert_eq!(exhausted, None);
                        } else {
                            assert!(
                                matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                            );
                            assert_eq!(exhausted, Some(bound));
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn numeric_source_partitions_do_not_starve_later_alignments() {
        use alloc::boxed::Box;
        let tables = ir::Tables::default();
        let prelude = crate::value::Prelude::new(&tables);
        let value = Value::Unit;
        let mut proof =
            Prototype::new(Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
        let mut pending_first = false;
        let mut aligned = false;
        assert!(proof
            .search(|proof, prefix, position, _| {
                let array = |id| Type::Array {
                    element: Box::new(Type::Unit),
                    length: Box::new(Type::Parameter(id)),
                };
                let left = proof.source_schema(&array(7), 1, &tables)?;
                let right = proof.source_schema(&array(8), 2, &tables)?;
                let n = proof.variable(1, false, 7, true)?;
                let m = proof.variable(2, false, 8, true)?;
                let q = proof.variable(3, false, 9, true)?;
                assert!(proof.equation(
                    &S::Sum(vec![S::Var(q), S::Var(q)]),
                    &S::Sum(vec![S::Var(n), S::Var(m)])
                )?);
                let schemas = vec![(&value, 1, left), (&value, 2, right)];
                let step = match proof.freeze_sources(&schemas, prefix)? {
                    ProofStep::Compatible => proof.consistent_values_step(
                        Vec::new(),
                        &tables,
                        &prelude,
                        &schemas,
                        position,
                    )?,
                    step => step,
                };
                pending_first |=
                    prefix == [0] && step == ProofStep::NumericPending;
                aligned |= prefix == [1] && step == ProofStep::Compatible;
                Ok(step)
            })
            .unwrap());
        assert!(pending_first && aligned);
        assert!(proof.variables.is_empty());
        assert_eq!(proof.subst, crate::types::Subst::default());
    }
    #[test]
    fn source_alignment_preserves_scopes_injectivity_and_abstract_structure() {
        let tables = ir::Tables::default();
        let value = Value::Unit;
        for case in 0..5 {
            let mut proof =
                Prototype::new(Rc::new(RunMeter::new(RunLimits::default())))
                    .unwrap();
            proof.meter.edges(3).unwrap();
            proof.images.push((1, 7, 10));
            proof.images.push((2, 7, 10));
            proof.images.push((1, 8, 10));
            let first = proof
                .source_schema(&Type::Parameter(7), 1, &tables)
                .unwrap();
            let shared = proof
                .source_schema(&Type::Parameter(7), 2, &tables)
                .unwrap();
            let other = proof
                .source_schema(&Type::Parameter(7), 3, &tables)
                .unwrap();
            assert_eq!(first.0, shared.0);
            assert_ne!(first.0, other.0);
            if case == 1 {
                assert!(proof.equation(&first.0[0], &other.0[0]).unwrap());
            }
            if case == 2 {
                assert!(proof.equation(&first.0[0], &S::Unit).unwrap());
            }
            if case == 3 {
                assert!(proof
                    .equation(&first.0[0], &S::Tuple(vec![S::Unit]))
                    .unwrap());
            }
            let second = proof
                .source_schema(&Type::Parameter(8), 1, &tables)
                .unwrap();
            if case == 4 {
                assert!(proof.equation(&first.0[0], &second.0[0]).unwrap());
            }
            let schemas = vec![
                (&value, 1, first),
                (&value, 2, shared),
                (&value, 3, other),
                (&value, 1, second),
            ];
            assert_eq!(
                proof.freeze_sources(&schemas, &[]).unwrap()
                    == ProofStep::Compatible,
                case < 2
            );
            assert!(matches!(
                proof.convert(
                    &Type::Parameter(7),
                    PrototypeNamespace::Image(2),
                    true,
                    &tables
                ),
                Err(RunError::InvalidInputReference { .. })
            ));
            assert_eq!(proof.meter.exhausted(), None);
        }
    }
    #[test]
    fn a_late_source_specialization_rejects_only_its_choice() {
        let mut proof =
            Prototype::new(Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
        let tables = ir::Tables::default();
        let value = Value::Unit;
        let mut saw_conflict = false;
        let mut saw_success = false;
        assert!(proof
            .search(|proof, prefix, _, _| {
                if prefix.is_empty() {
                    return Ok(ProofStep::Choice(2));
                }
                let source =
                    proof.source_schema(&Type::Parameter(7), 0, &tables)?;
                if prefix == [0] {
                    assert!(proof.equation(&source.0[0], &S::Unit)?);
                }
                if proof.freeze_sources(&[(&value, 0, source)], &[])?
                    == ProofStep::Compatible
                {
                    saw_success = true;
                    Ok(ProofStep::Compatible)
                } else {
                    saw_conflict = true;
                    Ok(ProofStep::Contradiction)
                }
            })
            .unwrap());
        assert!(saw_conflict && saw_success);
        assert!(proof.variables.is_empty());
        assert_eq!(proof.meter.exhausted(), None);
    }
    #[test]
    fn prefix_rounds_do_not_starve_later_choices_and_restore_at_every_quota() {
        #[expect(
            clippy::excessive_nesting,
            reason = "nesting ratchet: restructure when this function is next changed"
        )]
        fn run(
            limits: RunLimits,
        ) -> (
            Result<bool, RunError>,
            crate::admission::Charges,
            Option<RunBound>,
        ) {
            let meter = Rc::new(RunMeter::new(limits));
            let result = (|| {
                let mut proof = Prototype::new(Rc::clone(&meter))?;
                let base = proof.variable(0, false, 99, false)?;
                assert!(proof.equation(&S::Var(base), &S::Unit)?);
                let original = proof.subst.clone();
                let lengths = (proof.variables.len(), proof.next_scope);
                let mut saw_later = false;
                let mut first_pending = 0;
                let result =
                    proof.search(|proof, prefix, position, allowance| {
                        let var = proof.variable(1, false, 100, false)?;
                        assert!(proof.equation(&S::Var(var), &S::Unit)?);
                        proof.next_scope = 2;
                        match prefix {
                            [0] => {
                                first_pending += 1;
                                Ok(ProofStep::NumericPending)
                            }
                            [1] if allowance < 4 => Ok(ProofStep::Discovering),
                            [] | [1] => Ok(ProofStep::Choice(2)),
                            [1, 0] => Ok(ProofStep::Contradiction),
                            [1, 1] => {
                                saw_later = true;
                                Ok(if position < 2 {
                                    ProofStep::NumericPending
                                } else {
                                    ProofStep::Compatible
                                })
                            }
                            _ => unreachable!("prefix-relative choices"),
                        }
                    });
                assert_eq!(proof.subst, original);
                assert_eq!((proof.variables.len(), proof.next_scope), lengths);
                if result.is_ok() {
                    assert!(saw_later && first_pending >= 3);
                }
                result
            })();
            (result, meter.charges(), meter.exhausted())
        }
        let (result, used, exhausted) = run(RunLimits::default());
        assert_eq!(result, Ok(true));
        assert_eq!(exhausted, None);
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let amount = match bound {
                RunBound::Nodes => used.nodes as u64,
                RunBound::Edges => used.edges as u64,
                RunBound::Work => used.work,
                RunBound::Members => unreachable!(),
            };
            for quota in [0, amount - 1, amount] {
                let mut limits = RunLimits::default();
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(quota).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(quota).unwrap();
                    }
                    RunBound::Work => limits.work = quota,
                    RunBound::Members => unreachable!(),
                }
                let (result, _, exhausted) = run(limits);
                if quota == amount {
                    assert_eq!(result, Ok(true));
                    assert_eq!(exhausted, None);
                } else {
                    assert!(
                        matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                    );
                    assert_eq!(exhausted, Some(bound));
                }
            }
        }
    }
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn every_replay_outcome_restores_the_same_baseline_and_drops_deep_trials() {
        extern crate std;
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let value = Value::Unit;
                let closure = Closure {
                    body: 0,
                    captures: Vec::new(),
                    meanings: Vec::new(),
                    filled: Vec::new(),
                    guards: Vec::new(),
                };
                let mut deep = SourceTypes(vec![S::Unit]);
                for _ in 0..20_000 {
                    let parts = core::mem::take(&mut deep.0);
                    deep.0.push(S::Tuple(parts));
                }
                for outcome in 0..7 {
                    let meter = Rc::new(RunMeter::new(RunLimits::default()));
                    let mut proof = Prototype::new(Rc::clone(&meter)).unwrap();
                    let mut tables = ir::Tables::default();
                    tables.session_meanings.push(None);
                    let base = proof.variable(0, false, 99, false).unwrap();
                    assert!(proof.equation(&S::Var(base), &S::Unit).unwrap());
                    proof.retain(&value, &Type::Unit, &tables).unwrap();
                    let original = proof.subst.clone();
                    let lengths = (
                        proof.variables.len(),
                        proof.sessions.len(),
                        proof.retained.len(),
                        proof.images.len(),
                        proof.obligations.len(),
                        proof.next_scope,
                    );
                    let result = proof.replay(|proof| {
                        let var = proof.variable(7, false, 100, false)?;
                        proof.convert(
                            &Type::Session(0),
                            PrototypeNamespace::Image(7),
                            true,
                            &tables,
                        )?;
                        proof.meter.edges(2)?;
                        proof.retained.push((&raw const closure, 7));
                        proof.images.push((7, 100, 7));
                        proof.retain(&value, &Type::Unit, &tables)?;
                        proof.next_scope = 8;
                        assert!(proof.equation(&S::Var(var), &deep.0[0])?);
                        match outcome {
                            0 => Ok(ProofStep::Choice(2)),
                            1 => Ok(ProofStep::Discovering),
                            2 => Ok(ProofStep::NumericPending),
                            3 => Ok(ProofStep::Compatible),
                            4 => Ok(ProofStep::Contradiction),
                            5 => Err(RunError::InvalidInputReference {
                                at: Locator::default(),
                            }),
                            _ => {
                                proof
                                    .meter
                                    .work(u64::MAX)
                                    .map_err(RunError::from)?;
                                unreachable!()
                            }
                        }
                    });
                    assert_eq!(proof.subst, original);
                    assert_eq!(
                        (
                            proof.variables.len(),
                            proof.sessions.len(),
                            proof.retained.len(),
                            proof.images.len(),
                            proof.obligations.len(),
                            proof.next_scope
                        ),
                        lengths
                    );
                    if outcome == 5 {
                        assert!(matches!(
                            result,
                            Err(RunError::InvalidInputReference { .. })
                        ));
                        assert_eq!(meter.exhausted(), None);
                    } else if outcome == 6 {
                        assert!(matches!(
                            result,
                            Err(RunError::LimitExceeded {
                                bound: RunBound::Work,
                                ..
                            })
                        ));
                    } else {
                        assert!(result.is_ok());
                    }
                    assert!(matches!(
                        proof.subst.apply(&S::Var(base)),
                        S::Unit
                    ));
                    drop(proof);
                }
                drop(deep);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod receiver_opening_tests {
    use super::*;
    use crate::{
        admission::producer::Executable,
        admission::{Limits, ProducerLimits},
        embed::Outcome,
        value::{Prelude, Value},
        vm::Machine,
    };

    #[test]
    fn comparison_false_discards_staged_receiver_openings_without_changing_operands(
    ) {
        let source="type Key: Eq & Show\ntype C: Key { n: Integer }\ntype D: Key { m: Integer }\nk: Key = C 1\nd: Key = D 1\n(k, d, k == d)";
        let executable = Executable::check_source(
            source,
            crate::decl::Declarations::new(),
            alloc::vec::Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let Outcome::Done(Ok(Value::Tuple(values))) =
            machine.run(&executable.0.program)
        else {
            panic!("original packed comparison source")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        assert_eq!(values[2], Prelude::new(&tables).bool(false));
        let (Value::Packed(left), Value::Packed(right)) =
            (&values[0], &values[1])
        else {
            panic!("actual C/D packed values")
        };
        let mut receiver = copy_type(
            left.source_type(),
            &Rc::new(RunMeter::new(crate::admission::RunLimits::default())),
        )
        .unwrap();
        let mut row =
            super::super::calls::receiver_row(receiver.0.pop().unwrap());
        let meter =
            Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
        let work = super::super::resource::Work::bounded(Rc::clone(&meter));
        work.nodes(1).unwrap();
        let mut staged = alloc::vec::Vec::new();
        let result = super::super::dispatch::unpack_borrowed(
            (2, &|index| &values[index]),
            0,
            (&row, &[]),
            (true, false),
            &tables,
            &work,
            |index, value| {
                work.edges(1)?;
                staged.push((index, value));
                Ok(())
            },
        )
        .unwrap();
        assert!(!result);
        assert!(
            matches!(staged.first(),Some((0,value)) if core::ptr::eq(*value,left.value())),
            "receiver opening is staged before paired C/D mismatch"
        );
        let mut operands = alloc::vec![values[0].clone(), values[1].clone()];
        assert!(!super::super::dispatch::unpack(
            &mut operands,
            0,
            &row,
            &[],
            (true, false),
            &tables,
            &super::super::resource::Work::bounded(Rc::new(RunMeter::new(
                crate::admission::RunLimits::default()
            )))
        )
        .unwrap());
        assert!(
            matches!(&operands[0],Value::Packed(value) if Rc::ptr_eq(value,left))
        );
        assert!(
            matches!(&operands[1],Value::Packed(value) if Rc::ptr_eq(value,right))
        );
        receiver
            .0
            .push(core::mem::replace(&mut row.receiver, Type::Unit));
    }
}

#[cfg(test)]
mod pending_proof_tests {
    use super::*;
    use crate::{
        admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
        embed::{Outcome, Reply, Request},
        value::{
            resource::{ResourceDomain, ResourceError, ResourceStep},
            Value,
        },
        vm::Machine,
    };

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn pure_owed_projection_and_fit_preserve_waiting_until_original_reply() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module(
                "host",
                "pub type resource Handle\npub make: () -> (Handle * Integer)",
            )
            .unwrap();
        let code = Executable::check_source(
            "use host\nhost.make ()",
            declarations,
            alloc::vec::Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut ordinary = Machine::new(None);
        assert!(matches!(
            ordinary.run(&code.0.program),
            Outcome::Request(Request::Call { .. })
        ));
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let ready = prepare_program(&machine, &code, &[], None, true, &setup)
            .unwrap()
            .finish(&[], &setup)
            .unwrap();
        let (program, _owners, _lease) = ready.install(&mut machine);
        assert!(matches!(
            run_installed(&mut machine),
            Outcome::Request(Request::Call { .. })
        ));
        let state = |machine: &Machine| {
            let owed = machine.waiting.as_ref().unwrap();
            let shape = owed
                .shape
                .as_ref()
                .expect("checked call retains its original shape");
            (
                machine.charged(),
                core::ptr::from_ref::<super::super::Owed>(owed) as usize,
                &raw const owed.expected as usize,
                (
                    core::ptr::from_ref::<InvocationShape>(shape) as usize,
                    shape.types.0.as_ptr() as usize,
                ),
                owed.refused,
                Rc::as_ptr(machine.program.as_ref().unwrap()) as usize,
                (machine.frames.as_ptr() as usize, machine.frames.len()),
                (machine.globals.as_ptr() as usize, machine.globals.len()),
                (
                    Rc::as_ptr(&machine.natives.as_ref().unwrap().1) as usize,
                    Rc::as_ptr(&machine.prelude.as_ref().unwrap().1) as usize,
                ),
                (machine.stage, machine.stepping, machine.stops.len()),
            )
        };
        let before = state(&machine);
        let path = [ResourceStep::Tuple(0)];
        let projection = Rc::new(RunMeter::new(RunLimits::default()));
        let witness =
            pending_projection(&machine, &path, Rc::clone(&projection))
                .unwrap();
        let value = Value::Tuple(Rc::new(alloc::vec![
            ResourceDomain::new()
                .issue(&witness, Rc::from(&b"actual private handle"[..])),
            Value::Int(7),
        ]));
        let fit = Rc::new(RunMeter::new(RunLimits::default()));
        assert!(pending_result_fits(&machine, &value, &fit).unwrap());
        assert!(!pending_result_fits(
            &machine,
            &Value::Unit,
            &Rc::new(RunMeter::new(RunLimits::default()))
        )
        .unwrap());
        assert!(matches!(
            pending_projection(
                &machine,
                &[ResourceStep::Tuple(99)],
                Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(ResourceError::InvalidPath { .. })
        ));
        assert_eq!(state(&machine), before);
        for (project, used) in
            [(true, projection.charges()), (false, fit.charges())]
        {
            let exact = RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            };
            let meter = Rc::new(RunMeter::new(exact));
            if project {
                assert_eq!(
                    pending_projection(&machine, &path, meter).unwrap(),
                    witness
                );
            } else {
                assert!(pending_result_fits(&machine, &value, &meter).unwrap());
            }
            assert!(used.nodes > 0 && used.edges > 0 && used.work > 0);
            for (bound, count) in [
                (RunBound::Nodes, used.nodes as u64),
                (RunBound::Edges, used.edges as u64),
                (RunBound::Work, used.work),
            ] {
                for limit in [0, count - 1] {
                    let mut limits = RunLimits::default();
                    match bound {
                        RunBound::Nodes => {
                            limits.nodes = usize::try_from(limit).unwrap();
                        }
                        RunBound::Edges => {
                            limits.edges = usize::try_from(limit).unwrap();
                        }
                        RunBound::Work => limits.work = limit,
                        RunBound::Members => unreachable!(),
                    }
                    let meter = Rc::new(RunMeter::new(limits));
                    if project {
                        assert_eq!(
                            pending_projection(
                                &machine,
                                &path,
                                Rc::clone(&meter)
                            ),
                            Err(ResourceError::Budget)
                        );
                    } else {
                        assert!(
                            matches!(pending_result_fits(&machine, &value, &meter),
                            Err(crate::admission::RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
                        );
                    }
                    assert_eq!(meter.exhausted(), Some(bound));
                    assert_eq!(state(&machine), before);
                }
            }
        }
        let expected =
            ordinary.reply(&code.0.program, Reply::Value(Ok(value.clone())));
        let actual = machine.reply(&program, Reply::Value(Ok(value)));
        assert_eq!(actual, expected);
        assert!(matches!(actual, Outcome::Done(Ok(Value::Tuple(_)))));
        assert_eq!(machine.charged(), ordinary.charged());
        assert!(machine.waiting.is_none());
        assert!(matches!(
            pending_result_fits(
                &machine,
                &Value::Unit,
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(crate::admission::RunError::InvalidReply)
        ));
    }
}

#[cfg(test)]
mod prepared_program_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits, RunLimits},
        embed::{Outcome, Reply, Request},
        value::Value,
        vm::Machine,
    };
    use alloc::vec::Vec;

    #[test]
    fn accepted_dynamic_definition_preserves_consumed_generic_witnesses() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub kind: a -> Integer")
            .unwrap();
        let code = crate::admission::producer::Executable::check_source(
            "use host\ntype W<T> { value: T }\nimpl W<a> { op: b -> Self -> Integer = value self => host.kind value }\nget = receiver => receiver.op 7\nget (W \"receiver\")",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        assert!(
            code.0
                .program
                .bodies
                .iter()
                .any(|body| body.blocks.iter().any(|block| matches!(
                    block.terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Dispatch {
                            witness: crate::mir::Witness::Value(_),
                            ..
                        },
                        ..
                    }
                ))),
            "the original inferred caller performs value dispatch"
        );
        let mut ordinary = Machine::new(None);
        let expected = ordinary.run(&code.0.program);
        assert!(
            matches!(expected, Outcome::Request(Request::Call {ref arguments, ..})
            if arguments.as_slice() == [Value::Int(7)])
        );
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared =
            prepare_program(&machine, &code, &[], None, true, &setup).unwrap();
        // Cache installation primitive only; selected source/profile proof is
        // independently exercised by the runtime binding controls.
        let selected = prepared
            .program()
            .tables
            .borrow()
            .declarations
            .iter()
            .enumerate()
            .filter_map(|(index, declaration)| {
                (Some(declaration.namespace)
                    == prepared.program().tables.borrow().prelude_namespace)
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let ready = prepared.finish(&selected, &setup).unwrap();
        let charges = setup.charges();
        let (program, _owners, _lease) = ready.install(&mut machine);
        assert!(machine.admission_meter.is_none());
        assert_eq!(run_installed(&mut machine), expected);
        assert_eq!(machine.charged(), ordinary.charged());
        let (parameters, result, witnesses) = pending_shape(&machine).unwrap();
        let integer = machine.prelude().integer.unwrap();
        let is_integer = |ty: &Type| {
            matches!(ty, Type::Meaning {index, arguments}
            if *index == integer && arguments.is_empty())
        };
        assert!(matches!(parameters, [parameter] if is_integer(parameter)));
        assert!(is_integer(result));
        assert!(witnesses.iter().any(is_integer),
            "the consumed method parameter remains concrete at its actual Host use");
        assert_eq!(setup.charges(), charges);
        let expected =
            ordinary.reply(&code.0.program, Reply::Value(Ok(Value::Int(9))));
        assert_eq!(
            machine.reply(&program, Reply::Value(Ok(Value::Int(9)))),
            expected
        );
        assert!(matches!(expected, Outcome::Done(Ok(Value::Int(9)))));
        assert_eq!(machine.charged(), ordinary.charged());
    }

    #[test]
    fn accepted_sort_keeps_nested_generic_key_and_written_row_shapes() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub compare: a -> a -> Ordering")
            .unwrap();
        let code = crate::admission::producer::Executable::check_source(
            "use host\ntype Key<T: Ord>: Ord { value: T }\nimpl Key<a>: Ord { cmp = self other => host.compare self.value other.value }\ntype Outer<T: Ord>: Ord { key: Key<T> }\n[2, 1] | sort --by (n => Outer (Key n))",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let finish = |machine: &mut Machine,
                      program: &crate::mir::Program,
                      mut outcome: Outcome<Result<Value, crate::vm::Fault>>,
                      checked: bool| {
            let mut calls = 0;
            loop {
                match outcome {
                    Outcome::Request(Request::Call {
                        declaration,
                        arguments,
                        ..
                    }) => {
                        assert_eq!(
                            program.tables.borrow().declarations[declaration]
                                .label,
                            "compare"
                        );
                        let [Value::Int(left), Value::Int(right)] =
                            arguments.as_slice()
                        else {
                            panic!("original written row compares actual Integer fields");
                        };
                        if checked {
                            let (parameters, result, witnesses) =
                                pending_shape(machine).unwrap();
                            let prelude = machine.prelude();
                            assert!(parameters.len() == 2 && parameters.iter().all(|ty|
                                matches!(ty, Type::Meaning {index, arguments}
                                    if Some(*index) == prelude.integer && arguments.is_empty())),
                                "actual parameters={parameters:?}, result={result:?}, witnesses={witnesses:?}");
                            assert!(
                                matches!(result, Type::Meaning {index, arguments}
                                if Some(*index) == prelude.ordering && arguments.is_empty())
                            );
                            assert!(witnesses.iter().any(|ty| matches!(ty,
                                Type::Meaning {index, arguments} if Some(*index) == prelude.integer && arguments.is_empty())),
                                "Sort key and derived outer-field projection preserve the written row's generic witness");
                        }
                        calls += 1;
                        assert!(calls <= 4);
                        let answer = crate::value::Prelude::new(
                            &program.tables.borrow(),
                        )
                        .ordering(left.cmp(right));
                        outcome =
                            machine.reply(program, Reply::Value(Ok(answer)));
                    }
                    Outcome::Done(result) => {
                        assert_ne!(calls, 0);
                        break (result, machine.charged(), calls);
                    }
                    Outcome::Request(_) => panic!(
                        "only the declared original comparison is requested"
                    ),
                }
            }
        };
        let mut ordinary = Machine::new(None);
        let outcome = ordinary.run(&code.0.program);
        let expected = finish(&mut ordinary, &code.0.program, outcome, false);
        assert!(matches!(&expected.0, Ok(Value::Seq(values))
            if values.as_slice() == [Value::Int(1), Value::Int(2)]));
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared =
            prepare_program(&machine, &code, &[], None, true, &setup).unwrap();
        let selected = prepared
            .program()
            .tables
            .borrow()
            .declarations
            .iter()
            .enumerate()
            .filter_map(|(index, declaration)| {
                (Some(declaration.namespace)
                    == prepared.program().tables.borrow().prelude_namespace)
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let ready = prepared.finish(&selected, &setup).unwrap();
        let charges = setup.charges();
        let (program, _owners, _lease) = ready.install(&mut machine);
        assert!(machine.admission_meter.is_none());
        let outcome = run_installed(&mut machine);
        let actual = finish(&mut machine, &program, outcome, true);
        assert_eq!(actual, expected);
        assert_eq!(setup.charges(), charges);
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn accepted_excess_application_specializes_the_returned_callable_own_parameter(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub kind: a -> Integer")
            .unwrap();
        let code = crate::admission::producer::Executable::check_source(
            "use host\ngeneric: b -> Integer = value => host.kind value\nfactory: a -> (b -> Integer) = saved => generic\napply2 = fn x y => fn x y\napply2 factory \"prefix\" 7",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let definition = |name: &str| {
            code.0
                .program
                .tables
                .borrow()
                .definitions
                .iter()
                .position(|definition| definition.label == name)
                .unwrap()
        };
        let factory = definition("factory");
        let generic = definition("generic");
        let drive = |machine: &mut Machine, checked: bool| {
            let mut factory_seen = false;
            let mut returned_seen = false;
            let mut excess_seen = false;
            let mut requests = 0;
            for _ in 0..10_000 {
                let stop = machine.next_stop();
                let program = machine.program().unwrap();
                let factory = program.definitions[factory].unwrap();
                let generic = program.definitions[generic].unwrap();
                assert_ne!(factory, generic);
                assert_eq!(program.bodies[factory].arity, 1);
                assert_eq!(program.bodies[generic].arity, 1);
                let integer = machine.prelude().integer.unwrap();
                let is_integer = |ty: &Type| {
                    matches!(ty, Type::Meaning {index, arguments}
                    if *index == integer && arguments.is_empty())
                };
                for frame in &machine.frames {
                    match frame {
                        super::super::Frame::Body(frame)
                            if frame.body == factory =>
                        {
                            factory_seen = true;
                        }
                        super::super::Frame::Body(frame)
                            if frame.body == generic =>
                        {
                            returned_seen = true;
                            assert_eq!(frame.locals[1], Value::Int(7));
                            let Type::Parameter(parameter) =
                                program.bodies[generic].locals[1].ty
                            else {
                                panic!("returned generic has an actual own formal parameter");
                            };
                            assert!(!program.bodies[generic].hidden.contains(&parameter),
                                "the witness under test is checked suffix, not a captured creator prefix");
                            if checked {
                                let shape = machine.admission_shapes[generic]
                                    .as_ref()
                                    .unwrap();
                                let suffix = shape
                                    .parameters
                                    .iter()
                                    .position(|id| *id == parameter)
                                    .unwrap();
                                let witness = frame.meanings.get(program.bodies[generic].hidden.len() + suffix)
                                    .expect("returned callable retains its own checked projection");
                                assert!(
                                    is_integer(witness),
                                    "returned own parameter={witness:?}"
                                );
                            }
                        }
                        super::super::Frame::Native(frame) => {
                            if matches!(&frame.pending, super::super::pending::Pending::Apply {rest: Some(rest), ..}
                                if rest.as_slice() == [Value::Int(7)])
                            {
                                excess_seen = true;
                                if checked {
                                    let shape = frame.result.as_ref().expect(
                                        "actual excess continuation shape",
                                    );
                                    assert!(
                                        matches!(shape.parameters(), [parameter] if is_integer(parameter))
                                    );
                                    assert!(is_integer(shape.result()));
                                    assert!(shape.instantiation.is_none(),
                                        "factory instantiation must not retarget the independent returned callable");
                                }
                            }
                        }
                        super::super::Frame::Body(_) => (),
                    }
                }
                match stop {
                    super::super::Stop::Request(Request::Call {
                        declaration,
                        arguments,
                        ..
                    }) => {
                        assert_eq!(
                            program.tables.borrow().declarations[declaration]
                                .label,
                            "kind"
                        );
                        assert_eq!(arguments, [Value::Int(7)]);
                        requests += 1;
                        if checked {
                            let (parameters, result, witnesses) =
                                pending_shape(machine).unwrap();
                            assert!(
                                matches!(parameters, [parameter] if is_integer(parameter))
                            );
                            assert!(is_integer(result));
                            assert!(witnesses.iter().any(is_integer));
                        }
                        machine.answer(Reply::Value(Ok(Value::Int(9))));
                    }
                    super::super::Stop::Done(result) => {
                        assert!(factory_seen && returned_seen && excess_seen);
                        assert_eq!(requests, 1);
                        assert!(matches!(result, Ok(Value::Int(9))));
                        return (result, machine.charged());
                    }
                    super::super::Stop::Before(_)
                    | super::super::Stop::After(_, _) => (),
                    super::super::Stop::Request(_) => {
                        panic!("only original kind is requested")
                    }
                }
            }
            panic!("finite original excess execution");
        };
        let mut ordinary = Machine::new(None);
        ordinary.begin(&code.0.program);
        let expected = drive(&mut ordinary, false);
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared =
            prepare_program(&machine, &code, &[], None, true, &setup).unwrap();
        let selected = prepared
            .program()
            .tables
            .borrow()
            .declarations
            .iter()
            .enumerate()
            .filter_map(|(index, declaration)| {
                (Some(declaration.namespace)
                    == prepared.program().tables.borrow().prelude_namespace)
                    .then_some(index)
            })
            .collect::<Vec<_>>();
        let ready = prepared.finish(&selected, &setup).unwrap();
        let charges = setup.charges();
        let (_program, _owners, _lease) = ready.install(&mut machine);
        assert!(machine.admission_meter.is_none());
        // Same post-install step mode as original begin, without joining twice.
        machine.stepping = true;
        assert_eq!(drive(&mut machine, true), expected);
        assert_eq!(setup.charges(), charges);
    }

    fn finish_echoes(
        machine: &mut Machine,
        program: &crate::mir::Program,
        mut outcome: Outcome<Result<Value, crate::vm::Fault>>,
        checked: bool,
    ) -> (Result<Value, crate::vm::Fault>, Vec<u64>) {
        let mut charged = Vec::new();
        loop {
            match outcome {
                Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    assert_eq!(
                        program.tables.borrow().declarations[declaration].label,
                        "echo"
                    );
                    assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
                    if checked {
                        let (parameters, result, _) = pending_shape(machine)
                            .expect(
                            "accepted checked request retains invocation shape",
                        );
                        let prelude = crate::value::Prelude::new(
                            &program.tables.borrow(),
                        );
                        assert!(
                            matches!(parameters, [Type::Meaning {index, arguments}]
                            if *index == prelude.integer.unwrap() && arguments.is_empty())
                        );
                        assert!(
                            matches!(result, Type::Meaning {index, arguments}
                            if *index == prelude.integer.unwrap() && arguments.is_empty())
                        );
                    }
                    charged.push(machine.charged());
                    outcome = machine
                        .reply(program, Reply::Value(Ok(arguments[0].clone())));
                }
                Outcome::Done(result) => {
                    charged.push(machine.charged());
                    return (result, charged);
                }
                Outcome::Request(_) => panic!("only actual echo requests"),
            }
        }
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn exact_program_proof_budget_preserves_repeated_execution_fuel_and_owed_shapes(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: a -> a").unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let text = "use host\ntype Inputs { items: [Maybe<Integer>; 512] }\ninputs: Inputs = Inputs\ncallback: Maybe<Integer> -> Integer = _ => host.echo 7\ninputs.items | map callback";
        let report = match source.line(text) {
            Outcome::Done(report) => {
                report.expect("original repeated callback preparation")
            }
            Outcome::Request(Request::File { stem }) => {
                panic!("unexpected source file: {stem}")
            }
            Outcome::Request(Request::Call { declaration, .. }) => {
                panic!("unexpected compile Host call: {declaration}")
            }
        };
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        let machine = Machine::new(None);
        let measure = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared =
            prepare_program(&machine, &code, &[], None, true, &measure)
                .unwrap();
        let mut selected = Vec::new();
        // This fixture uses only canonical intrinsics; runtime selection is a
        // separate graph gate, not this cache/installation primitive control.
        for body in &prepared.program().bodies {
            for block in &body.blocks {
                for statement in &block.statements {
                    if let crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Native { op, .. },
                    ) = statement
                    {
                        if !selected.contains(op) {
                            selected.push(*op);
                        }
                    }
                }
                if let crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Native(op),
                    ..
                } = &block.terminator
                {
                    if !selected.contains(op) {
                        selected.push(*op);
                    }
                }
            }
        }
        drop(prepared.finish(&selected, &measure).unwrap());
        let used = measure.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        let mut ordinary = Machine::new(None);
        let outcome = ordinary.run(&code.0.program);
        let expected =
            finish_echoes(&mut ordinary, &code.0.program, outcome, false);
        assert_eq!(expected.1.len(), 513);
        assert!(
            matches!(&expected.0, Ok(Value::Seq(values)) if values.len() == 512
            && values.iter().all(|value| matches!(value, Value::Int(7))))
        );
        let total = ordinary.charged();
        for budget in [None, Some(total), Some(total - 1)] {
            let mut ordinary = Machine::new(budget);
            let outcome = ordinary.run(&code.0.program);
            let expected =
                finish_echoes(&mut ordinary, &code.0.program, outcome, false);
            let mut checked = Machine::new(budget);
            let proof = Rc::new(RunMeter::new(exact));
            let ready =
                prepare_program(&checked, &code, &[], None, true, &proof)
                    .unwrap()
                    .finish(&selected, &proof)
                    .unwrap();
            assert_eq!(proof.charges(), used);
            let planned_main = ready.prepared.program().main;
            let planned_count = ready.prepared.program().bodies.len();
            let (program, owners, lease) = ready.install(&mut checked);
            assert!(checked.admission_meter.is_none());
            assert!(!checked.admission_shapes.is_empty());
            assert!(Rc::ptr_eq(checked.program.as_ref().unwrap(), &program));
            assert_eq!(program.main, planned_main);
            assert_eq!(program.bodies.len(), planned_count);
            assert_eq!(owners.len(), planned_count);
            assert!(Rc::ptr_eq(&lease.0, &code.0));
            let outcome = checked.advance(&program);
            let actual = finish_echoes(&mut checked, &program, outcome, true);
            assert_eq!(actual, expected);
            assert_eq!(checked.charged(), ordinary.charged());
            assert_eq!(
                proof.charges(),
                used,
                "accepted repeated work does not spend event proof quota"
            );
        }
    }
}

#[cfg(test)]
mod generation_reference_tests {
    use super::*;
    use crate::admission::producer::{CheckedReport, CheckedSession};
    use crate::admission::{Limits, ProducerLimits, RunError, RunLimits};
    use crate::embed::Outcome;
    use alloc::vec::Vec;

    fn checked(source: &mut CheckedSession, text: &str) -> CheckedReport {
        let Outcome::Done(report) = source.line(text) else {
            panic!("original source publication");
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        report
    }
    fn new_source() -> CheckedSession {
        CheckedSession::new(
            crate::decl::Declarations::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn original_weak_slot_completion_uses_latest_type_origin_and_reuse_refuses()
    {
        let mut source = new_source();
        let original = checked(&mut source, "[empty] = [[]]\nempty");
        let code = original.executable().unwrap();
        let slot = code
            .0
            .catalog
            .tables
            .borrow()
            .session_meanings
            .iter()
            .position(Option::is_none)
            .expect("actual weak Session slot");
        let mut pending = alloc::vec![
            &code.0.program.bodies[code.0.program.main].locals[0].ty
        ];
        let setup = super::super::resource::Work::bounded(Rc::new(
            RunMeter::new(RunLimits::default()),
        ));
        let mut observed = false;
        while let Some(ty) = pending.pop() {
            if matches!(ty, Type::Session(index) if *index == slot) {
                observed = true;
            }
            super::super::resource::children(ty, &mut pending, &setup).unwrap();
        }
        assert!(
            observed,
            "actual old main result contains the unresolved witness"
        );
        let fixed = checked(&mut source, "type Token: Default {}\nimpl Token: Default { default = Self {} }\ntype Holder: Default { item: Token }\nfixed: [Token; 0] = empty\nliteral: Token = Token {}\nHolder.default");
        let target = &fixed.executable().unwrap().0.catalog;
        let token = target
            .tables
            .borrow()
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Token")
            .unwrap();
        assert!(code
            .0
            .catalog
            .generations
            .get(Space::Meaning, token)
            .is_none());
        assert_eq!(
            code.0.catalog.generations.get(Space::Session, slot),
            target.generations.get(Space::Session, slot)
        );
        assert!(matches!(&target.tables.borrow().session_meanings[slot],
            Some(Type::Meaning {index, arguments}) if *index == token && arguments.is_empty()));
        let shapes = code
            .0
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let references = program_generation_references(
            &code.0.program,
            &shapes,
            &[code.0.program.main],
            ReferenceOrigins::Uniform(&code.0.catalog),
            target,
            &meter,
        )
        .unwrap();
        assert!(references.contains(&(code.0.program.main, 0)));
        let used = meter.charges();
        let origins = code
            .0
            .program
            .bodies
            .iter()
            .map(|_| Rc::clone(&code.0.catalog))
            .collect::<Vec<_>>();
        program_generation_references(
            &code.0.program,
            &shapes,
            &[code.0.program.main],
            ReferenceOrigins::Bodies(&origins),
            target,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let refreshed = code
            .in_latest(&Rc::new(RunMeter::new(RunLimits::default())))
            .unwrap();
        assert!(Rc::ptr_eq(&refreshed.0.catalog, target));
        assert!(Rc::ptr_eq(&refreshed.0.owner, &code.0.owner));
        assert_eq!(refreshed.0.roots, code.0.roots);
        assert!(
            code.0.catalog.tables.borrow().session_meanings[slot].is_none(),
            "old accepted catalog remains frozen"
        );
        let mut ordinary = crate::vm::Machine::new(None);
        assert!(
            matches!(ordinary.run(&refreshed.0.program), Outcome::Done(Ok(crate::value::Value::Seq(values)))
            if values.is_empty())
        );
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        program_generation_references(
            &code.0.program,
            &shapes,
            &[code.0.program.main],
            ReferenceOrigins::Uniform(&code.0.catalog),
            target,
            &Rc::new(RunMeter::new(exact)),
        )
        .unwrap();
        for (bound, amount) in [
            (RunBound::Nodes, used.nodes as u64),
            (RunBound::Edges, used.edges as u64),
            (RunBound::Work, used.work),
        ] {
            assert!(amount > 0);
            for remaining in [0, amount - 1] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Work => limits.work = remaining,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(program_generation_references(&code.0.program, &shapes,
                    &[code.0.program.main], ReferenceOrigins::Uniform(&code.0.catalog), target,
                    &Rc::new(RunMeter::new(limits))),
                    Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
                );
            }
        }
        // The type/route classifier is not call-owned evidence. Project the
        // surviving old body's actual Session result, then select in the target.
        let mut installed = crate::vm::Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let ready = prepare_program(&installed, code, &[], None, true, &setup)
            .unwrap()
            .finish(&[], &setup)
            .unwrap();
        let (old_program, owners, _lease) = ready.install(&mut installed);
        assert!(
            matches!(run_installed(&mut installed), Outcome::Done(Ok(crate::value::Value::Seq(values))) if values.is_empty())
        );
        let kept_body = old_program.main;
        let selected_from = |prepared: &PreparedProgram| {
            let program = prepared.program();
            let body = &program.bodies[kept_body];
            let shape = prepared.shapes()[kept_body].as_ref().unwrap();
            assert!(body.hidden.is_empty() && shape.parameters.is_empty());
            let proof = Rc::new(RunMeter::new(RunLimits::default()));
            let actual = project_context(
                &body.locals[0].ty,
                body,
                shape,
                &[],
                &program.tables.borrow(),
                &super::super::resource::Work::bounded(Rc::clone(&proof)),
            )
            .unwrap();
            let Type::Array { element, .. } = &actual.0[0] else {
                panic!("actual weak-result array");
            };
            assert!(matches!(&**element, Type::Meaning {index, arguments} if *index == token && arguments.is_empty()),
                "actual projected element must be the new target Meaning: {element:?}");
            assert!(
                classify_default_leaf(
                    program,
                    prepared.shapes(),
                    (kept_body, 0),
                    element,
                    prepared.prelude(),
                    &proof,
                    Some(prepared)
                )
                .unwrap()
                .is_none(),
                "the actual newly selected written route remains nonintrinsic"
            );
            let work = super::super::resource::Work::bounded(proof);
            let tables = program.tables.borrow();
            let member =
                super::super::natives::default_member(&tables, &work).unwrap();
            let (member, selected) = super::super::defaults::selection(
                &tables,
                prepared.prelude(),
                member,
                element,
                &work,
            )
            .unwrap()
            .expect("actual written Default selection");
            assert!(matches!(
                tables.dispatch[member].rows[selected.row].target,
                ir::Implementation::Definition { .. }
            ));
            (member, selected.row)
        };
        let prepared = prepare_program(
            &installed,
            fixed.executable().unwrap(),
            &owners,
            Some(&code.0.catalog),
            false,
            &setup,
        )
        .unwrap();
        assert!(Rc::ptr_eq(&prepared.owners()[kept_body], &code.0.catalog));
        program_generation_references(
            prepared.program(),
            prepared.shapes(),
            &[kept_body],
            ReferenceOrigins::Bodies(prepared.owners()),
            target,
            &setup,
        )
        .unwrap();
        {
            let mut control = crate::vm::Machine::new(None);
            let ready =
                prepare_program(&control, code, &[], None, true, &setup)
                    .unwrap()
                    .finish(&[], &setup)
                    .unwrap();
            let (_old, control_owners, _lease) = ready.install(&mut control);
            assert!(
                matches!(run_installed(&mut control), Outcome::Done(Ok(crate::value::Value::Seq(values))) if values.is_empty())
            );
            let plan = prepare_program(
                &control,
                fixed.executable().unwrap(),
                &control_owners,
                Some(&code.0.catalog),
                false,
                &setup,
            )
            .unwrap();
            let mut natives = Vec::new();
            for body in &plan.program().bodies {
                for block in &body.blocks {
                    for statement in &block.statements {
                        if let crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Native { op, .. },
                        ) = statement
                        {
                            if !natives.contains(op) {
                                natives.push(*op);
                            }
                        }
                    }
                    if let crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Native(op),
                        ..
                    } = &block.terminator
                    {
                        if !natives.contains(op) {
                            natives.push(*op);
                        }
                    }
                }
            }
            let (_program, _owners, _lease) =
                plan.finish(&natives, &setup).unwrap().install(&mut control);
            assert!(matches!(run_installed(&mut control), Outcome::Done(Ok(crate::value::Value::Record(holder)))
                if matches!(holder.fields.as_slice(), [crate::value::Value::Record(value)] if value.meaning == token && value.fields.is_empty())),
                "the actual demanded written default is used by the composite default");
        }
        let selected = selected_from(&prepared);
        let (member, row) = selected;
        assert!(code.0.catalog.generations.row(member, row).is_none());
        let first_row = target
            .generations
            .row(member, row)
            .expect("new target owns its selected row");
        source.withdraw(fixed.accepted().unwrap()).unwrap().unwrap();
        let replacement = checked(&mut source, "type Replacement: Default {}\nimpl Replacement: Default { default = Self {} }\ntype Holder: Default { item: Replacement }\nfixed: [Replacement; 0] = empty\nliteral: Replacement = Replacement {}\nHolder.default");
        let current = &replacement.executable().unwrap().0.catalog;
        let replacement_type = current
            .tables
            .borrow()
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Replacement")
            .unwrap();
        assert_eq!(
            replacement_type, token,
            "actual withdrawn Meaning index is reused"
        );
        let next = prepare_program(
            &installed,
            replacement.executable().unwrap(),
            &owners,
            Some(&code.0.catalog),
            false,
            &setup,
        )
        .unwrap();
        program_generation_references(
            next.program(),
            next.shapes(),
            &[kept_body],
            ReferenceOrigins::Bodies(next.owners()),
            current,
            &setup,
        )
        .unwrap();
        let fresh_selected = selected_from(&next);
        assert_eq!(
            fresh_selected,
            (member, row),
            "actual selected row index is reused"
        );
        assert_ne!(current.generations.row(member, row), Some(first_row));
        assert_ne!(
            target.generations.get(Space::Meaning, token),
            current.generations.get(Space::Meaning, token)
        );
        assert_eq!(
            selected_from(&prepared),
            selected,
            "held proof snapshot keeps its original row/type authority"
        );
        assert!(!Rc::ptr_eq(
            &prepared.program().tables,
            &next.program().tables
        ));
        assert_eq!(
            prepared.program().tables.borrow().meanings[token].label,
            "Token"
        );
        assert_eq!(
            next.program().tables.borrow().meanings[token].label,
            "Replacement"
        );
        assert!(matches!(fixed.executable().unwrap().in_latest(&setup), Err(RunError::StaleContext {..})),
            "withdrawn literal source cannot be rebased onto reused numeric indices");
        assert!(core::ptr::eq(
            installed.program().unwrap(),
            old_program.as_ref()
        ));
        let mut other = new_source();
        let old = checked(&mut other, "[empty] = [[]]\nempty");
        let old_code = old.executable().unwrap();
        let slot = old_code
            .0
            .catalog
            .tables
            .borrow()
            .session_meanings
            .iter()
            .position(Option::is_none)
            .unwrap();
        other.withdraw(old.accepted().unwrap()).unwrap().unwrap();
        let replacement = checked(&mut other, "[other] = [[]]\nother");
        let current = &replacement.executable().unwrap().0.catalog;
        assert!(matches!(
            old_code.in_latest(&Rc::new(RunMeter::new(RunLimits::default()))),
            Err(RunError::StaleContext { .. })
        ));
        assert!(current.tables.borrow().session_meanings.get(slot).is_some());
        assert_ne!(
            old_code.0.catalog.generations.get(Space::Session, slot),
            current.generations.get(Space::Session, slot)
        );
        let shapes = old_code
            .0
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        assert!(matches!(
            program_generation_references(
                &old_code.0.program,
                &shapes,
                &[old_code.0.program.main],
                ReferenceOrigins::Uniform(&old_code.0.catalog),
                current,
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::StaleContext { .. })
        ));
    }
}

#[cfg(test)]
mod default_leaf_authority_tests {
    use super::*;
    use crate::{
        admission::{Limits, ProducerLimits, RunLimits},
        embed::{Outcome, Reply, Request},
        value::{Record, Value},
        vm::Machine,
    };
    use alloc::vec::Vec;

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    fn actual_external_default_override_and_resource_schema_cannot_issue_intrinsic_leaf(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Token<T>: Default { Only }\nimpl Token<a>: Default { default: Self }").unwrap();
        let code = crate::admission::producer::Executable::check_source(
            "use host\ntype Holder: Default { xs: [host.Token<Integer>; 0] }\ntype Plain: Default {}\n(Holder.default, Plain.default)",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let mut ordinary = Machine::new(None);
        let outcome = ordinary.run(&code.0.program);
        assert!(
            matches!(outcome, Outcome::Request(Request::Call {arguments, ..}) if arguments.is_empty())
        );
        let mut checked = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let ready = prepare_program(&checked, &code, &[], None, true, &setup)
            .unwrap()
            .finish(&[], &setup)
            .unwrap();
        let (installed, _owners, _lease) = ready.install(&mut checked);
        let outcome = run_installed(&mut checked);
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original selected external default executes before zero array result");
        };
        assert!(arguments.is_empty());
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            "default"
        );
        let (parameters, result, witnesses) = pending_shape(&checked).unwrap();
        assert!(parameters.is_empty());
        assert_eq!(witnesses.len(), 1);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let actual = copy_type(result, &meter).unwrap();
        let Type::Meaning {
            index: token,
            arguments,
        } = &actual.0[0]
        else {
            panic!("actual Token result");
        };
        assert!(matches!(arguments.as_slice(), [Type::Meaning {index, ..}]
            if Some(*index) == crate::value::Prelude::new(&code.0.program.tables.borrow()).integer));
        let token = *token;
        let fresh = Machine::new(None);
        let prepared =
            prepare_program(&fresh, &code, &[], None, true, &meter).unwrap();
        let program = prepared.program();
        assert!(matches!(crate::value::structural::default_leaf(&actual.0[0],
            &program.tables.borrow(), prepared.prelude()), Some(DefaultLeaf::Record {meaning, constructor: 0}) if meaning == token),
            "the nominal leaf alone would incorrectly bypass this actual written override");
        let site = program
            .bodies
            .iter()
            .enumerate()
            .find_map(|(body, value)| {
                value.blocks.iter().enumerate().find_map(|(block, value)| {
                    let crate::mir::Terminator::Call { callee, .. } =
                        &value.terminator
                    else {
                        return None;
                    };
                    let actual = match callee {
                        crate::mir::Callee::Host(index) => {
                            *index == declaration
                        }
                        crate::mir::Callee::Native(index) => matches!(
                            checked_native(program, *index, &meter),
                            Ok(super::super::natives::Native::Default(_))
                        ),
                        crate::mir::Callee::Derived {
                            kind: ir::Derived::Default,
                            ..
                        } => true,
                        _ => false,
                    };
                    actual.then_some((body, block))
                })
            })
            .expect(
                "actual source Host/Native/Derived default operation locator",
            );
        assert!(classify_default_leaf(program, prepared.shapes(), site, &actual.0[0],
            prepared.prelude(), &meter, Some(&prepared)).unwrap().is_none(),
            "the actual nonnative Declared route cannot yield intrinsic leaf evidence");
        let plain = program
            .tables
            .borrow()
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Plain")
            .unwrap();
        let plain_type = Type::Meaning {
            index: plain,
            arguments: Vec::new(),
        };
        let accepted = classify_default_leaf(
            program,
            prepared.shapes(),
            site,
            &plain_type,
            prepared.prelude(),
            &meter,
            Some(&prepared),
        )
        .unwrap()
        .unwrap();
        assert!(
            matches!(accepted.leaf, DefaultLeaf::Record {meaning, constructor: 0} if meaning == plain)
        );
        assert!(accepted.selected.is_some() && accepted.intrinsic.is_none());
        // Mechanical resource-schema corruption isolates the VM's resource
        // prerequisite; it is not a source-valid resource-default Executable.
        program.tables.borrow_mut().meanings[plain].resource = true;
        let refused = classify_default_leaf(
            program,
            prepared.shapes(),
            site,
            &plain_type,
            prepared.prelude(),
            &meter,
            Some(&prepared),
        );
        program.tables.borrow_mut().meanings[plain].resource = false;
        assert!(refused.unwrap().is_none());
        let reply = Value::Record(Rc::new(Record {
            meaning: token,
            constructor: 0,
            fields: Vec::new(),
        }));
        for (machine, program) in [
            (&mut ordinary, &code.0.program),
            (&mut checked, installed.as_ref()),
        ] {
            let Outcome::Done(Ok(Value::Tuple(values))) =
                machine.reply(program, Reply::Value(Ok(reply.clone())))
            else {
                panic!("one external default then original completion");
            };
            assert!(
                matches!(&values[0], Value::Record(holder) if matches!(holder.fields.as_slice(),
                [Value::Seq(values)] if values.is_empty()))
            );
            assert!(
                matches!(&values[1], Value::Record(value) if value.meaning == plain && value.fields.is_empty())
            );
        }
        assert_eq!(ordinary.charged(), checked.charged());
        assert!(fresh.program().is_none());
        assert_eq!(fresh.charged(), 0);
    }
}

/// A hidden length must be a `Number` meaning that fits `u64` and `usize`.
/// No checked source reaches a wrong one: an `Executable` cannot be forged,
/// and a length-generic default fails to compile before admission (see the
/// freeze report), so the boundary is exercised here directly.
#[cfg(test)]
mod hidden_length_tests {
    use super::*;
    use crate::admission::{Locator, RunError, RunLimits};
    use crate::mir::Length;

    fn length(
        length: &Length,
        meanings: &[Type],
    ) -> Result<Option<u64>, RunError> {
        repeat_length(length, meanings, &RunMeter::new(RunLimits::default()))
    }

    const INVALID: Result<Option<u64>, RunError> =
        Err(RunError::InvalidInputReference {
            at: Locator {
                body: None,
                block: None,
                node: None,
                source: None,
                member: None,
                span: crate::token::Span { start: 0, end: 0 },
            },
        });

    #[test]
    fn number_lengths_that_fit_are_read() {
        assert_eq!(length(&Length::Fixed(4), &[]), Ok(Some(4)));
        let meanings = [Type::Unit, Type::Number(3.into())];
        assert_eq!(length(&Length::Hidden(1), &meanings), Ok(Some(3)));
        let max = [Type::Number(u64::MAX.into())];
        assert_eq!(length(&Length::Hidden(0), &max), Ok(Some(u64::MAX)));
    }

    #[test]
    fn unresolved_lengths_are_unknown_not_refused() {
        for meaning in [
            Type::Parameter(0),
            Type::Session(0),
            Type::Sum(alloc::vec![Type::Number(1.into())]),
        ] {
            assert_eq!(length(&Length::Hidden(0), &[meaning]), Ok(None));
        }
    }

    #[test]
    fn wrong_kind_hidden_length_is_refused() {
        for meaning in [
            Type::Unit,
            Type::Tuple(alloc::vec![]),
            Type::Meaning {
                index: 0,
                arguments: alloc::vec![],
            },
            Type::Function {
                parameter: alloc::boxed::Box::new(Type::Unit),
                result: alloc::boxed::Box::new(Type::Unit),
            },
        ] {
            assert_eq!(length(&Length::Hidden(0), &[meaning]), INVALID);
        }
    }

    #[test]
    fn out_of_range_hidden_length_is_refused() {
        // Past the meanings, and a Number that does not fit u64.
        assert_eq!(
            length(&Length::Hidden(1), &[Type::Number(1.into())]),
            INVALID
        );
        assert_eq!(length(&Length::Hidden(0), &[]), INVALID);
        let wide =
            crate::token::Magnitude::parse("18446744073709551616", 10).unwrap();
        assert_eq!(length(&Length::Hidden(0), &[Type::Number(wide)]), INVALID);
    }
}

/// The receiver and protocol-result callable roles (C4) beside the length
/// role: the one check refuses a wrong role record, a wrong position, an
/// out-of-range index and a wrong witness kind. As with lengths, an
/// `Executable` cannot be forged, so the private boundary is tested here.
#[cfg(test)]
mod hidden_role_tests {
    use super::*;
    use crate::{
        admission::{Locator, RunError, RunLimits},
        compile::admission::HiddenRole,
    };
    use alloc::{boxed::Box, vec, vec::Vec};

    const RECEIVER: HiddenRole = HiddenRole {
        length: false,
        receiver: true,
        callable: false,
    };
    const CALLABLE: HiddenRole = HiddenRole {
        length: false,
        receiver: false,
        callable: true,
    };
    const LENGTH: HiddenRole = HiddenRole {
        length: true,
        receiver: false,
        callable: false,
    };
    const PLAIN: HiddenRole = HiddenRole {
        length: false,
        receiver: false,
        callable: false,
    };
    const INVALID: Result<Option<u64>, RunError> =
        Err(RunError::InvalidInputReference {
            at: Locator {
                body: None,
                block: None,
                node: None,
                source: None,
                member: None,
                span: crate::token::Span { start: 0, end: 0 },
            },
        });

    fn check(
        roles: Option<&[HiddenRole]>,
        position: usize,
        used: HiddenUse,
        actual: Option<&[Type]>,
    ) -> Result<Option<u64>, RunError> {
        let meter = RunMeter::new(RunLimits::default());
        hidden_witness(roles, position, used, actual, &|units| {
            meter.work(units).map_err(Into::into)
        })
    }

    fn arrow(parameter: Type, result: Type) -> Type {
        Type::Function {
            parameter: Box::new(parameter),
            result: Box::new(result),
        }
    }

    fn meaning() -> Type {
        Type::Meaning {
            index: 0,
            arguments: vec![],
        }
    }

    /// The adapter layout the compiler emits: receiver, an operation
    /// witness, then the caller callable.
    const ROLES: [HiddenRole; 3] = [RECEIVER, PLAIN, CALLABLE];
    const CALLABLE_2: HiddenUse = HiddenUse::Callable { arity: 2 };

    #[test]
    fn receiver_and_callable_roles_are_read() {
        let actual = [
            meaning(),
            Type::Unit,
            arrow(Type::Unit, arrow(meaning(), Type::Unit)),
        ];
        assert_eq!(
            check(Some(&ROLES), 0, HiddenUse::Receiver, Some(&actual)),
            Ok(None)
        );
        assert_eq!(check(Some(&ROLES), 2, CALLABLE_2, Some(&actual)), Ok(None));
        // An unresolved receiver is unknown; the callable's tail may be.
        let open = [
            Type::Parameter(4),
            Type::Unit,
            arrow(Type::Unit, arrow(Type::Unit, Type::Parameter(1))),
        ];
        assert_eq!(check(None, 0, HiddenUse::Receiver, Some(&open)), Ok(None));
        assert_eq!(check(None, 2, CALLABLE_2, Some(&open)), Ok(None));
        // The length role keeps its own reading through the same check.
        let lengths = [LENGTH];
        let three = [Type::Number(3.into())];
        assert_eq!(
            check(Some(&lengths), 0, HiddenUse::Length, Some(&three)),
            Ok(Some(3))
        );
    }

    #[test]
    fn wrong_kind_receiver_witness_is_refused() {
        for receiver in [
            Type::Number(3.into()),
            Type::Sum(vec![Type::Number(1.into()), Type::Parameter(0)]),
        ] {
            let actual = [receiver, Type::Unit, Type::Unit];
            assert_eq!(
                check(Some(&ROLES), 0, HiddenUse::Receiver, Some(&actual)),
                INVALID
            );
        }
    }

    #[test]
    fn out_of_range_receiver_witness_is_refused() {
        // Past the actual witnesses, and past the body's recorded roles.
        assert_eq!(
            check(Some(&ROLES), 0, HiddenUse::Receiver, Some(&[])),
            INVALID
        );
        assert_eq!(check(Some(&[]), 0, HiddenUse::Receiver, None), INVALID);
        assert_eq!(
            check(None, 1, HiddenUse::Receiver, Some(&[meaning()])),
            INVALID
        );
    }

    #[test]
    fn misplaced_receiver_role_is_refused() {
        // Not at position 0, where `adapter_prefix` writes it; or the record
        // there is another role, or two roles at once.
        assert_eq!(
            check(Some(&[PLAIN, RECEIVER]), 1, HiddenUse::Receiver, None),
            INVALID
        );
        for role in [
            PLAIN,
            LENGTH,
            CALLABLE,
            HiddenRole {
                receiver: true,
                callable: true,
                length: false,
            },
        ] {
            assert_eq!(
                check(Some(&[role, CALLABLE]), 0, HiddenUse::Receiver, None),
                INVALID
            );
        }
    }

    #[test]
    fn wrong_kind_callable_witness_is_refused() {
        for callable in [
            Type::Unit,
            meaning(),
            Type::Number(2.into()),
            // An unknown head is not a callable the VM can peel.
            Type::Parameter(0),
            Type::Session(0),
            // One arrow short of the protocol arity.
            arrow(Type::Unit, Type::Unit),
            arrow(Type::Unit, Type::Parameter(0)),
        ] {
            let actual = [meaning(), Type::Unit, callable];
            assert_eq!(
                check(Some(&ROLES), 2, CALLABLE_2, Some(&actual)),
                INVALID
            );
        }
    }

    #[test]
    fn out_of_range_callable_witness_is_refused() {
        let callable = arrow(Type::Unit, arrow(Type::Unit, Type::Unit));
        assert_eq!(
            check(Some(&ROLES), 2, CALLABLE_2, Some(&[meaning(), callable])),
            INVALID
        );
        assert_eq!(check(Some(&ROLES), 3, CALLABLE_2, None), INVALID);
        assert_eq!(check(None, 5, CALLABLE_2, Some(&[])), INVALID);
    }

    #[test]
    fn misplaced_callable_role_is_refused() {
        // Not last, where `adapter_meanings` writes it; at 0, the receiver's
        // place; or the record there is another role.
        assert_eq!(
            check(Some(&[RECEIVER, CALLABLE, PLAIN]), 1, CALLABLE_2, None),
            INVALID
        );
        assert_eq!(check(Some(&[CALLABLE]), 0, CALLABLE_2, None), INVALID);
        for role in [PLAIN, LENGTH, RECEIVER] {
            assert_eq!(
                check(Some(&[RECEIVER, role]), 1, CALLABLE_2, None),
                INVALID
            );
        }
    }

    /// One compiled receiver-first adapter with a protocol result.
    fn adapter() -> (crate::compile::admission::Compiled, usize) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module(
                "host",
                "pub type M { pub n: Integer }\nimpl M { op: Integer -> (self: Self) -> Integer }",
            )
            .unwrap();
        let module = crate::parse::parse(crate::lex::lex(
            "use host\napply = m x => m.op x\napply (host.M 7) 3",
        ))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let body = compiled
            .program
            .receiver_adapters
            .iter()
            .map(|adapter| adapter.body)
            .find(|body| {
                compiled.program.receiver_contexts[*body]
                    .as_ref()
                    .is_some_and(|context| context.protocol_result.is_some())
            })
            .expect("a receiver-first adapter with a protocol result");
        (compiled, body)
    }

    fn scan(
        compiled: &crate::compile::admission::Compiled,
        body: usize,
    ) -> Result<(), RunError> {
        let shapes = compiled
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        program_references(
            &compiled.program,
            &shapes,
            &[body],
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .map(drop)
    }

    #[test]
    fn compiled_adapter_roles_pass_the_code_scan() {
        let (compiled, body) = adapter();
        let context = compiled.program.receiver_contexts[body].clone().unwrap();
        let result = context.protocol_result.as_ref().unwrap();
        let roles = &compiled.shapes[body].roles;
        assert_eq!(context.receiver_meaning, 0);
        assert_eq!(result.meaning + 1, roles.len());
        assert_eq!(result.arity, compiled.program.bodies[body].arity);
        assert_eq!((roles[0], roles[result.meaning]), (RECEIVER, CALLABLE));
        assert_eq!(scan(&compiled, body), Ok(()));
    }

    #[test]
    fn actual_adapter_closures_check_their_witness_kinds() {
        let (compiled, body) = adapter();
        let shapes = compiled
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect::<Vec<_>>();
        let hidden = compiled.program.bodies[body].hidden.len();
        let callable = arrow(Type::Unit, arrow(Type::Unit, Type::Unit));
        let context = |receiver: Type, callable: Type| {
            let mut meanings = vec![Type::Unit; hidden];
            meanings[0] = receiver;
            meanings[hidden - 1] = callable;
            let closure = crate::value::Closure {
                body,
                captures: Vec::new(),
                meanings,
                filled: Vec::new(),
                guards: Vec::new(),
            };
            closure_context(
                &compiled.program,
                &shapes,
                &closure,
                None,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .map(drop)
        };
        assert_eq!(context(Type::Unit, callable.clone()), Ok(()));
        let refused = Err(RunError::InvalidInputReference {
            at: Locator {
                body: Some(body),
                ..Locator::default()
            },
        });
        // An unresolved receiver: the VM's call-context projection could not
        // resolve it either, so it is refused here, before any effect.
        for receiver in
            [Type::Number(1.into()), Type::Parameter(9), Type::Session(0)]
        {
            assert_eq!(context(receiver, callable.clone()), refused);
        }
        assert_eq!(context(Type::Unit, arrow(Type::Unit, Type::Unit)), refused);
    }

    #[test]
    fn code_scan_refuses_receiver_contexts_that_disagree_with_roles() {
        let invalid = |result: Result<(), RunError>| {
            assert!(
                matches!(result, Err(RunError::InvalidReference { .. })),
                "{result:?}"
            );
        };
        let (base, body) = adapter();
        let last = base.shapes[body].roles.len() - 1;
        let edits: [&dyn Fn(&mut crate::mir::ReceiverContext); 5] = [
            // Receiver at the callable, or out of range.
            &|context| context.receiver_meaning = last,
            &|context| context.receiver_meaning = last + 1,
            // Callable at the receiver, out of range, or a wrong arity.
            &|context| context.protocol_result.as_mut().unwrap().meaning = 0,
            &|context| {
                context.protocol_result.as_mut().unwrap().meaning = last + 1;
            },
            &|context| context.protocol_result.as_mut().unwrap().arity += 1,
        ];
        for edit in edits {
            let (mut compiled, _) = adapter();
            edit(compiled.program.receiver_contexts[body].as_mut().unwrap());
            invalid(scan(&compiled, body));
        }
        // A callable role the context no longer names.
        let (mut compiled, _) = adapter();
        compiled.program.receiver_contexts[body]
            .as_mut()
            .unwrap()
            .protocol_result = None;
        invalid(scan(&compiled, body));
        // A role record that no longer matches its context.
        for (position, role) in
            [(0, PLAIN), (0, CALLABLE), (last, PLAIN), (last, LENGTH)]
        {
            let (mut compiled, _) = adapter();
            Rc::get_mut(&mut compiled.shapes[body]).unwrap().roles[position] =
                role;
            invalid(scan(&compiled, body));
        }
    }
}

#[cfg(test)]
mod outcome_field_tests {
    use super::*;

    #[test]
    fn ordinary_constructors_cannot_change_an_unused_type_argument() {
        let ast = crate::parse::parse(crate::lex::lex(
            "r: Result<Integer, String> = Err \"e\"\nr",
        ))
        .unwrap();
        let unit = crate::check::check(
            &ast,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(crate::admission::RunLimits::default())),
        )
        .unwrap();
        let program = &compiled.program;
        let shapes: alloc::vec::Vec<_> = compiled
            .shapes
            .iter()
            .map(|shape| Some(Rc::clone(shape)))
            .collect();
        let meter =
            Rc::new(RunMeter::new(crate::admission::RunLimits::default()));
        let body = &program.bodies[program.main];
        let (block, statement, local) = body
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, value)| {
                value.statements.iter().enumerate().find_map(
                    |(statement, value)| match value {
                        crate::mir::Statement::Assign(
                            local,
                            crate::mir::Rvalue::Construct { .. },
                        ) => Some((block, statement, *local)),
                        _ => None,
                    },
                )
            })
            .unwrap();
        let mut expected =
            local_context(program, &shapes, program.main, local, &[], &meter)
                .unwrap();
        let Type::Meaning { arguments, .. } = &mut expected.0[0] else {
            panic!("Result");
        };
        arguments[0] = Type::Unit;
        assert!(matches!(
            constructed_fields(
                program,
                &shapes,
                (program.main, block, statement),
                &[],
                &expected.0[0],
                &meter
            ),
            Err(crate::admission::RunError::InvalidInputReference { .. })
        ));
        assert!(outcome_passthrough(
            program,
            (program.main, block, statement),
            &meter
        )
        .unwrap()
        .is_none());
    }
}
