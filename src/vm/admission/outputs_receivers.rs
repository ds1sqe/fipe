use super::{
    apply_instantiation, constructed_fields, ir, normalize_projected,
    project_context, record_field_types, record_parts, sequence_element,
    specialize_meanings, unchanged_record_fields, DefaultLeaf, Forest,
    InvocationShape, NativeCallback, Rc, RunMeter, Type,
};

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
