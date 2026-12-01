use super::{
    ir, specialize_meanings, Forest, InvocationShape, Rc, RunMeter,
    SpecializationError, Type,
};

/// Canonicalize only positions whose original type establishes number kind.
/// Standalone witnesses and contextual alternatives keep their original role.
pub(super) fn normalize_projected(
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

pub(super) fn project_context(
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

pub(super) fn apply_instantiation(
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
pub(super) fn extend_parameters(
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

pub(super) fn instantiation_parameters<'a>(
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

pub(super) fn project_record(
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
