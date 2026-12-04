use super::{Rc, RunMeter, Type};
use crate::value::typework;
use crate::vm::natives::Callback;
use crate::vm::shape::{
    invocation_context, project_context, selected_call_use, InvocationShape,
};

pub fn call_contract<'a>(
    program: &'a crate::mir::Program,
    site: (usize, usize),
    meter: &Rc<RunMeter>,
) -> Result<
    Option<(
        &'a crate::capture::Use,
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
    let Some(requirements) = program.host_contracts.as_deref() else {
        return Ok(None);
    };
    let work = typework::Work::bounded(Rc::clone(meter));
    let selected = selected_call_use(requirements, site, &work)
        .map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))?;
    let Some((index, _, _)) = selected else {
        return Ok(None);
    };
    let requirements = (requirements as &dyn core::any::Any)
        .downcast_ref::<crate::capture::Requirements>()
        .ok_or_else(invalid)?;
    let usage = requirements.uses().get(index).ok_or_else(invalid)?;
    let source = requirements
        .sources()
        .get(usage.source)
        .ok_or_else(invalid)?;
    Ok(Some((usage, source)))
}

/// Project the original call terminator with the same machinery as the VM's
/// pending request; the supplied witnesses describe an entered body context.
pub fn call_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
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
    let work = typework::Work::bounded(Rc::clone(meter));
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

pub(super) fn checked_native(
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
        &typework::Work::bounded(Rc::clone(meter)),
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
) -> Result<Option<Callback>, crate::admission::RunError> {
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
