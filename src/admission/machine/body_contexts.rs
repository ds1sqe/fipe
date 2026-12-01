use super::{Forest, Rc, RunMeter, Type};
use crate::value::typework;
use crate::vm::shape::{project_context, project_record, InvocationShape};
use crate::vm::stepping::{
    apply_instantiation, specialize_meanings, SpecializationError,
};

/// Project an original direct call or closure creation into its target body.
/// Creator suffixes use the actual source context; unbound syntax stays symbolic.
pub(super) fn extend_parameters(
    projected: &mut Forest,
    shape: &crate::compile::admission::BodyShape,
    capture_creator: bool,
    work: &typework::Work,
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
pub(super) fn initial_body_context(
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
    let work = typework::Work::bounded(Rc::clone(meter));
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
    let work = typework::Work::bounded(Rc::clone(meter));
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
