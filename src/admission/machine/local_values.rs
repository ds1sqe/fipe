use super::{hir, Forest, Rc, RunMeter, Type};
use crate::value::typework::{self, copy_type};
use crate::vm::shape::{project_context, InvocationShape};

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
        &typework::Work::bounded(Rc::clone(meter)),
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
    tables: &'t hir::Tables,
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
    let work = typework::Work::bounded(Rc::clone(meter));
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
    let work = typework::Work::bounded(Rc::clone(meter));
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

pub(super) fn record_parts(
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
        let work = typework::Work::bounded(Rc::clone(meter));
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if shape.source_node != body.node || meanings.len() < body.hidden.len()
        {
            return Err(invalid());
        }
        let source = typework::materialize(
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
