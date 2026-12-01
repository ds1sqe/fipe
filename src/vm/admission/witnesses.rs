use super::{ir, Forest, Rc, RunBound, RunMeter, Type};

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

pub(super) fn type_references(
    root: &Type,
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<(), crate::value::Reason> {
    type_references_using(root, tables, tables, work, &mut |_, _, _| Ok(()))
}
pub(super) fn type_references_using(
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

pub(super) fn predicate_references(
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
pub(super) fn visit_predicate_tests_using(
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

pub(super) fn value_reference(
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
