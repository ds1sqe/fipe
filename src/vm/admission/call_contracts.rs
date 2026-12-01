use super::{
    project_context, project_record, Forest, InvocationShape, NativeCallback,
    Rc, RunMeter, Type,
};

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

pub(super) fn invocation_context(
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
