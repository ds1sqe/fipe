use super::{
    callable_expectation, context_witnesses, input_application, ir,
    normalize_projected, predicate_references, project_context,
    type_references, Forest, InvocationShape, Rc, RunMeter, Type,
};

pub(super) enum SpecializationError {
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

pub(super) fn specialize_meanings(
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

pub(super) fn closure_meanings(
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
