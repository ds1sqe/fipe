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
    shape: &crate::mir::shape::BodyShape,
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
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    index: usize,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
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

pub fn emitted_body_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    site: (usize, usize),
    creation: Option<usize>,
    caller_meanings: &[Type],
    invocation: Option<&InvocationShape>,
    meter: &Rc<RunMeter>,
) -> Result<(usize, Forest), crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let work = typework::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let caller = program.bodies.get(site.0).ok_or_else(invalid_context)?;
        let caller_shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid_context)?;
        let block = caller.blocks.get(site.1).ok_or_else(invalid_context)?;
        let (index, meanings, captures) =
            emitted_target(program, block, creation)?;
        let body = program.bodies.get(index).ok_or_else(invalid_context)?;
        let shape = shapes
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(invalid_context)?;
        if body.captures != captures
            || body.hidden.len() != meanings.len()
            || shape.source_node != body.node
        {
            return Err(invalid_context());
        }
        let tables = program.tables.borrow();
        let frame = CallerFrame {
            body: caller,
            shape: caller_shape,
            meanings: caller_meanings,
            tables: &tables,
            work: &work,
        };
        let mut projected =
            frame.target_context(meanings, shape, creation.is_some())?;
        let explicit = match creation {
            Some(statement) => {
                frame.created_instantiation(site.1, statement)?
            }
            None => None,
        };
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
            peel_receiver_result(program, index, &mut projected, &work)?;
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

fn invalid_context() -> SpecializationError {
    SpecializationError::from(crate::value::Reason::Defect(
        "invalid emitted body context".into(),
    ))
}

/// The body a site emits, with the meanings the site supplies and the
/// captures it gives: the body of the closure created by `creation`, or
/// else the body the block's terminator calls with its full arity.
fn emitted_target<'a>(
    program: &crate::mir::Program,
    block: &'a crate::mir::Block,
    creation: Option<usize>,
) -> Result<(usize, &'a [Type], usize), SpecializationError> {
    if let Some(statement) = creation {
        let Some(crate::mir::Statement::Assign(
            _,
            crate::mir::Rvalue::Closure {
                body,
                meanings,
                captures,
            },
        )) = block.statements.get(statement)
        else {
            return Err(invalid_context());
        };
        return Ok((*body, meanings.as_slice(), captures.len()));
    }
    let crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Body(index),
        args,
        meanings,
        ..
    } = &block.terminator
    else {
        return Err(invalid_context());
    };
    if program
        .bodies
        .get(*index)
        .is_none_or(|body| body.arity != args.len())
    {
        return Err(invalid_context());
    }
    Ok((*index, meanings.as_slice(), 0))
}

/// The caller's body, shape and meanings set the context for projecting
/// the emitted body's types. The projection reads the program's `tables`
/// and charges the type-work budget through `work`.
struct CallerFrame<'a> {
    body: &'a crate::mir::Body,
    shape: &'a crate::mir::shape::BodyShape,
    meanings: &'a [Type],
    tables: &'a crate::hir::Tables,
    work: &'a typework::Work,
}

impl CallerFrame<'_> {
    fn project(&self, ty: &Type) -> Result<Forest, crate::value::Reason> {
        project_context(
            ty,
            self.body,
            self.shape,
            self.meanings,
            self.tables,
            self.work,
        )
    }

    /// The emitted body's context: the site's meanings projected here,
    /// then the body's parameters (a closure's creator suffix projected,
    /// the rest symbolic).
    fn target_context(
        &self,
        meanings: &[Type],
        shape: &crate::mir::shape::BodyShape,
        capture_creator: bool,
    ) -> Result<Forest, crate::value::Reason> {
        let mut projected = Forest::default();
        self.work.edges(meanings.len())?;
        for ty in meanings {
            let mut ty = self.project(ty)?;
            projected.0.append(&mut ty.0);
        }
        extend_parameters(
            &mut projected,
            shape,
            capture_creator,
            self.work,
            |ty| self.project(ty),
        )?;
        Ok(projected)
    }

    /// The explicit instantiation the caller's shape records for the closure
    /// created at `statement` of `block`, projected here.
    fn created_instantiation(
        &self,
        block: usize,
        statement: usize,
    ) -> Result<Option<crate::hir::Instantiation>, crate::value::Reason> {
        let next = statement
            .checked_add(1)
            .ok_or_else(|| self.work.overflow())?;
        self.work.proof(
            u64::try_from(self.shape.creations.len())
                .map_err(|_| self.work.overflow())?
                .saturating_add(1),
        )?;
        let Some((_, record)) = self
            .shape
            .creations
            .iter()
            .find(|(position, _)| *position == (block, next))
        else {
            return Ok(None);
        };
        project_record(record, self.tables, self.work, &mut |ty| {
            self.project(ty)
        })
        .map(Some)
    }
}

/// An invoked receiver adapter's context holds the caller's full callable
/// at its protocol result's meaning; that meaning becomes the peeled result.
fn peel_receiver_result(
    program: &crate::mir::Program,
    index: usize,
    projected: &mut Forest,
    work: &typework::Work,
) -> Result<(), SpecializationError> {
    if let Some(result) = program
        .receiver_contexts
        .get(index)
        .and_then(Option::as_ref)
        .and_then(|context| context.protocol_result.as_ref())
    {
        let mut peeled =
            super::calls::peel_protocol_result(projected, result, work)?;
        projected.0[result.meaning] =
            peeled.0.pop().ok_or_else(invalid_context)?;
    }
    Ok(())
}
