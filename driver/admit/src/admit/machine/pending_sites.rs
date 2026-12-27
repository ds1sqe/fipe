use super::{Rc, RunMeter, Type};
use crate::value::typework;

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
    let owed = machine.waiting.as_mut().unwrap();
    let shape = Rc::get_mut(owed.shape.as_mut().unwrap()).unwrap();
    core::mem::replace(&mut shape.types.0[shape.arity], result)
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
    let work = typework::Work::bounded(Rc::clone(meter));
    let mut copied = typework::materialize(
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
    let work = typework::Work::bounded(Rc::clone(meter))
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
    owed.expected.project(path, &typework::Work::bounded(meter))
}

/// Borrow the sole frozen result domain before any reply consumes waiting.
/// A false domain match remains distinct from invalid physical references.
pub fn pending_result_fits(
    machine: &super::Machine,
    value: &crate::value::Value,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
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
        &typework::Work::bounded(Rc::clone(meter)),
    );
    result.map_err(|_| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}
