//! Pure bounded access to the existing VM type operations.
mod call_contracts;
mod default_plans;
mod invocation_shape;
mod machine_hooks;
mod native_members;
mod native_tables;
mod pending_sites;
mod prepared_programs;
mod prototype;
mod retained_call;
mod transfer_state;
mod type_utilities;
mod witnesses;

use super::{
    borrowed_input_spot, defaults, fits, globals, merge, natives, pending,
    release_program, resource, BodyFrame, Fault, Frame, Input, Machine,
    Natives, Return, Stop,
};
pub use call_contracts::{
    call_context, call_contract, native_callback, native_default,
};
use call_contracts::{checked_native, invocation_context};
#[cfg(test)]
use default_plans::classify_default_leaf;
#[cfg(test)]
pub use default_plans::default_leaf_output;
pub use default_plans::{
    default_output_type, default_part_plan, default_target,
    native_default_output, DefaultLeafEvidence, DefaultPartKind, DefaultTarget,
};
use default_plans::{row_target, selected_row_references};
pub use invocation_shape::InvocationShape;
pub(super) use machine_hooks::project_frame;
#[cfg(test)]
pub use machine_hooks::visit_environment;
pub use machine_hooks::{
    evaluate_prepared, install_meter, install_shapes, visit_values,
};
pub use native_members::{
    native_callback_shape, native_members, statement_code, terminator_code,
    NativeMembers, SiteCode,
};
pub use native_tables::{
    checked_native_table, checked_natives, checked_prelude, has_checked_native,
    install_native_table, install_natives, install_prelude, prelude_indices,
    routed_members, walked_labels, withdraw_installed,
};
#[cfg(test)]
pub use pending_sites::replace_pending_result;
pub use pending_sites::{
    external_projection, external_site_result, pending_projection,
    pending_result_fits, pending_scalar, pending_shape, pending_site,
    scalar_transport, stop_ready, waiting,
};
#[cfg(test)]
pub use prepared_programs::{begin_installed, run_installed};
pub use prepared_programs::{
    begin_installed_with_input, begin_retained_call, input_spot,
    prepare_program, prepare_root, queue_retained_data, take_retained_data,
    PreparedProgram,
};
pub(super) use retained_call::RetainedCall;
pub use transfer_state::{
    idle, transfer_check_coverage, transfer_dependencies, transfer_global,
    transfer_idle, transfer_install, transfer_pending_initializers,
    transfer_shapes, transfer_state, transfer_value_generations,
};
pub use type_utilities::{
    bound_type, copy_predicate, copy_type, predicates_equal, project_type,
    types_equal,
};
pub use witnesses::{
    concrete_type, entry_witnesses, guard_test_contexts, inspect_typed,
    predicate_test_contexts, site_witnesses, test_contexts, value_references,
    visit_typed, TestReach,
};
use witnesses::{
    predicate_references, type_references, type_references_using,
    value_reference, visit_predicate_tests_using,
};

use crate::{
    admission::producer::Space,
    ir::{self, Type},
    meter::{transfer::TransferMeter, RunBound, RunMeter},
    value::resource::Forest,
};
use alloc::rc::Rc;
pub use prototype::Prototype;
use prototype::{ProofStep, PrototypeNamespace};

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use super::natives::CheckedNativeError;

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "admission_environment_tests.rs"]
mod environment_tests;

#[cfg(test)]
#[path = "admission_dag_tests.rs"]
mod dag_tests;

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use super::natives::Callback as NativeCallback;

#[expect(
    clippy::redundant_pub_crate,
    reason = "the re-exported item is pub(crate), so `pub use` is E0365"
)]
pub(crate) use crate::value::structural::DefaultLeaf;

#[cfg(test)]
#[path = "admission_transfer_initializer_tests.rs"]
mod transfer_initializer_tests;

/// Canonicalize only positions whose original type establishes number kind.
/// Standalone witnesses and contextual alternatives keep their original role.
fn normalize_projected(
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

fn project_context(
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

fn apply_instantiation(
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
fn extend_parameters(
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
fn initial_body_context(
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

/// The row a Dispatch call selects for one receiver, as the VM's `row` runs it.
pub enum DispatchedRow {
    /// The receiver-first adapter body, its member and row, and its witnesses.
    Adapter(usize, usize, usize, Forest),
    /// A field row reads this field of the receiver (`field_call`).
    Field(usize),
    /// A receiverless declared row selected by its witness meaning.
    Declared(usize),
}

/// Select through the original dispatcher and retain the selected adapter's
/// genuine row/site, never an invented MIR closure-creation position.
/// `receiver_type` replaces the operand's projected type when the receiver was
/// opened from a pack built at the call; it is the pack's actual source type.
#[expect(
    clippy::too_many_lines,
    reason = "one ordered validation of the adapter call site, its receiver and the selected row"
)]
pub fn dispatched_adapter_context(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    caller: ((usize, usize), &[Type]),
    invocation: &InvocationShape,
    receiver: (Option<&crate::value::Value>, Option<&Type>),
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<DispatchedRow>, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        mir::{Callee, Terminator, Witness},
        value::Reason,
    };
    let (site, caller_meanings) = caller;
    let (receiver, receiver_type) = receiver;
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let invalid =
            || Reason::Host("invalid dispatched receiver context".into());
        let caller = program.bodies.get(site.0).ok_or_else(invalid)?;
        let caller_shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let block = caller.blocks.get(site.1).ok_or_else(invalid)?;
        let Terminator::Call {
            callee: Callee::Dispatch { member, witness },
            args,
            meanings,
            ..
        } = &block.terminator
        else {
            return Ok(None);
        };
        work.proof(u64::try_from(args.len()).map_err(|_| work.overflow())?)?;
        let tables = program.tables.borrow();
        let operand = match witness {
            Witness::Value(operand) => operand,
            Witness::Meaning(ty) => {
                // `Self.x`: the projected witness alone decides the row; only a
                // receiverless declared row runs without an adapter or a body.
                let ty = project_context(
                    ty,
                    caller,
                    caller_shape,
                    caller_meanings,
                    &tables,
                    &work,
                )?;
                if !super::resource::concrete(&ty.0[0], &work)? {
                    return Ok(None);
                }
                let Some(selected) = super::dispatch::select_for(
                    &tables,
                    prelude,
                    *member,
                    Some(&ty.0[0]),
                    None,
                    &work,
                )?
                else {
                    return Ok(None);
                };
                let row = tables
                    .dispatch
                    .get(*member)
                    .and_then(|member| member.rows.get(selected.row))
                    .ok_or_else(invalid)?;
                return Ok(match row.target {
                    ir::Implementation::Declared(declaration)
                        if row.receiver_spot.is_none() =>
                    {
                        Some(DispatchedRow::Declared(declaration))
                    }
                    _ => None,
                });
            }
        };
        let mut spots = args
            .iter()
            .enumerate()
            .filter_map(|(index, value)| (value == operand).then_some(index));
        let from = spots.next().ok_or_else(invalid)?;
        if spots.next().is_some() {
            return Err(invalid());
        }
        if from != 0 {
            return Ok(None);
        }
        let ty = if let Some(ty) = receiver_type {
            Some(super::resource::materialize(
                ty,
                &[],
                &[],
                &tables,
                &work,
                &mut Ok,
            )?)
        } else if let crate::mir::Operand::Local(local) = operand {
            Some(project_context(
                &caller.locals.get(*local).ok_or_else(invalid)?.ty,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )?)
        } else {
            None
        };
        if receiver.is_none() {
            // Without an actual value the concrete type must decide the head:
            // a constructed meaning, a primitive scalar or a structural tuple or array.
            let Some(ty) = &ty else {
                return Ok(None);
            };
            if !super::resource::concrete(&ty.0[0], &work)? {
                return Ok(None);
            }
            let decided = match &ty.0[0] {
                Type::Meaning { index, .. } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    !meaning.resource
                        && (!meaning.constructors.is_empty()
                            || [
                                prelude.integer,
                                prelude.f32,
                                prelude.f64,
                                prelude.string,
                            ]
                            .contains(&Some(*index)))
                }
                Type::Tuple(_) | Type::Array { .. } => true,
                _ => false,
            };
            if !decided {
                return Ok(None);
            }
        }
        let Some(selected) = super::dispatch::select_for(
            &tables,
            prelude,
            *member,
            ty.as_ref().map(|ty| &ty.0[0]),
            receiver,
            &work,
        )?
        else {
            return Ok(None);
        };
        let row = tables
            .dispatch
            .get(*member)
            .and_then(|member| member.rows.get(selected.row))
            .ok_or_else(invalid)?;
        if let ir::Implementation::Field(index) = row.target {
            // A packed field receiver opens first; that opening stays unmodeled.
            return Ok((!matches!(
                receiver,
                Some(crate::value::Value::Packed(_))
            ))
            .then_some(DispatchedRow::Field(index)));
        }
        let mut adapter = None;
        for candidate in &program.receiver_adapters {
            work.proof(1)?;
            if candidate.member == *member && candidate.row == selected.row {
                adapter = Some(candidate);
                break;
            }
        }
        let Some(adapter) = adapter else {
            return Ok(None);
        };
        let body = program.bodies.get(adapter.body).ok_or_else(invalid)?;
        let shape = shapes
            .get(adapter.body)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if body.captures != 0 || shape.source_node != body.node {
            return Err(invalid());
        }
        let mut projected = super::calls::adapter_prefix(
            program,
            adapter,
            row,
            &selected.bindings,
            &work,
        )?;
        if program
            .receiver_contexts
            .get(adapter.body)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?
            .protocol_result
            .is_some()
        {
            if meanings.len() != 1 {
                return Err(invalid());
            }
            let mut callable = project_context(
                meanings.last().ok_or_else(invalid)?,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )?;
            work.pay(1)?;
            work.edges(1)?;
            projected.0.push(callable.0.pop().ok_or_else(invalid)?);
        }
        if projected.0.len() != body.hidden.len() {
            return Err(invalid());
        }
        extend_parameters(&mut projected, shape, true, &work, |ty| {
            project_context(
                ty,
                caller,
                caller_shape,
                caller_meanings,
                &tables,
                &work,
            )
        })?;
        if let Some(explicit) = invocation
            .instantiation
            .as_ref()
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
        Ok(Some(DispatchedRow::Adapter(
            *member,
            selected.row,
            adapter.body,
            projected,
        )))
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })
}

/// How a sort's comparison walk orders two keys of `key` type at its root.
pub enum WalkedComparison {
    /// No written row: the walk orders the keys structurally.
    Structural,
    /// A written row the graph does not model, such as a declared one.
    Unmodeled,
    /// The written row's function body, its witnesses, and the receiver's spot.
    Definition(usize, Forest, usize),
}

/// Select the `cmp` row `Walk::cmp` enters for a receiver key, by its actual
/// value when there is one, else by the key type, and its target as
/// `member_invoke` calls it with the receiver and one other key.
pub fn walked_comparison(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    key: &Type,
    receiver: Option<&crate::value::Value>,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<WalkedComparison, crate::admission::RunError> {
    let ordering = Type::Meaning {
        index: prelude.ordering.ok_or_else(|| {
            crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            }
        })?,
        arguments: alloc::vec::Vec::new(),
    };
    walked_row(
        program,
        shapes,
        (WalkedMember::Cmp, &ordering),
        key,
        receiver,
        prelude,
        meter,
    )
}

/// A member a native calls on a value with a written row: a structural walk
/// (`walk.rs`) calls `show` with the receiver alone, `eq` and `cmp` with one
/// other value; the free `read` (`written_read`) calls `read` with the text;
/// `len` and `concat` (`member_call`) call theirs on the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkedMember {
    Eq,
    Cmp,
    Show,
    Read,
    Add,
    Len,
    Concat,
}

impl WalkedMember {
    /// The member of a walk native's or derived walk's member label.
    pub fn of(label: &str) -> Option<Self> {
        match label {
            "eq" => Some(Self::Eq),
            "cmp" => Some(Self::Cmp),
            "show" => Some(Self::Show),
            _ => None,
        }
    }
    /// The row's parameters; the native's receiver is the last.
    pub(crate) const fn arity(self) -> usize {
        match self {
            Self::Show | Self::Read | Self::Len => 1,
            Self::Eq | Self::Cmp | Self::Add | Self::Concat => 2,
        }
    }
    /// The member's label, alone.
    pub const fn labels(self) -> &'static [&'static str] {
        match self {
            Self::Eq => &["eq"],
            Self::Cmp => &["cmp"],
            Self::Show => &["show"],
            Self::Read => &["read"],
            Self::Add => &["add"],
            Self::Len => &["len"],
            Self::Concat => &["concat"],
        }
    }
    const fn label(self) -> &'static str {
        self.labels()[0]
    }
    /// Whether the ordinary machine selects this member's row by the
    /// value's tag (a walk, `len`, `concat`), not by a type: the sum's
    /// `add` goes by its result type and `read` by its target.
    const fn by_tag(self) -> bool {
        !matches!(self, Self::Add | Self::Read)
    }
    /// The fixed result meaning `member_invoke` gives a walk's row; `read`
    /// has the call's own result.
    pub fn result(self, prelude: &crate::value::Prelude) -> Option<Type> {
        let index = match self {
            Self::Eq => prelude.bool,
            Self::Cmp => prelude.ordering,
            Self::Show => prelude.string,
            Self::Read | Self::Add | Self::Len | Self::Concat => None,
        }?;
        Some(Type::Meaning {
            index,
            arguments: alloc::vec::Vec::new(),
        })
    }
}

/// Whether `ty` is a meaning without constructors: its values are the
/// Host's, tagged as the Host built them, not by this type.
pub fn opaque_meaning(program: &crate::mir::Program, ty: &Type) -> bool {
    matches!(ty, Type::Meaning { index, .. }
        if program.tables.borrow().meanings.get(*index)
            .is_some_and(|meaning| meaning.constructors.is_empty()))
}

/// Select the row of `member` a native enters for a value of type `key`
/// (by the actual value when there is one, else by the type), as
/// `member_invoke` and `written_read` select it, and its target as they
/// call it with the `result` type. A written row the ordinary machine
/// selects by tag is unmodelled at an [`opaque_meaning`] key.
pub fn walked_row(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    (member, result): (WalkedMember, &Type),
    key: &Type,
    receiver: Option<&crate::value::Value>,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<WalkedComparison, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let selected = (|| {
        let invalid = || Reason::Host("invalid walked comparison".into());
        let tables = program.tables.borrow();
        let index = match member {
            WalkedMember::Cmp => super::natives::cmp_member(&tables, &work)?,
            // The member `Natives::members` finds by the same label.
            member => {
                let label = member.label();
                work.proof(
                    u64::try_from(tables.dispatch.len())
                        .map_err(|_| work.overflow())?
                        .checked_mul(8)
                        .ok_or_else(|| work.overflow())?,
                )?;
                tables
                    .dispatch
                    .iter()
                    .position(|member| member.label == label)
            }
        };
        let Some(index) = index else {
            return Ok(None);
        };
        let Some(selected) = super::dispatch::select_for(
            &tables,
            prelude,
            index,
            Some(key),
            receiver,
            &work,
        )?
        else {
            return Ok(None);
        };
        let row = tables
            .dispatch
            .get(index)
            .and_then(|member| member.rows.get(selected.row))
            .ok_or_else(invalid)?;
        let spot = row.receiver_spot.unwrap_or(0);
        // A prelude declaration is an intrinsic the walk keeps structural;
        // any other declared row is a host's written row.
        let written = match row.target {
            ir::Implementation::Definition { .. } => Some(true),
            ir::Implementation::Declared(declaration) => (Some(
                tables
                    .declarations
                    .get(declaration)
                    .ok_or_else(invalid)?
                    .namespace,
            ) != tables
                .prelude_namespace)
                .then_some(false),
            _ => None,
        };
        Ok(Some((index, selected, written, spot)))
    })()
    .map_err(|_: Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidReference {
                at: Locator::default(),
            },
            |bound| RunError::LimitExceeded {
                bound,
                at: Locator::default(),
            },
        )
    })?;
    let Some((index, selection, written, spot)) = selected else {
        return Ok(WalkedComparison::Structural);
    };
    match written {
        Some(true) => (),
        Some(false) => return Ok(WalkedComparison::Unmodeled),
        None => return Ok(WalkedComparison::Structural),
    }
    // A Host-built value's tag, not its opaque type, selects its row.
    if member.by_tag() && receiver.is_none() && opaque_meaning(program, key) {
        return Ok(WalkedComparison::Unmodeled);
    }
    let arity = member.arity();
    Ok(
        match row_target(
            program,
            shapes,
            &(index, selection),
            arity,
            result,
            meter,
        )? {
            Some(DefaultTarget::Function { body, meanings, .. })
                if spot < arity =>
            {
                WalkedComparison::Definition(body, meanings, spot)
            }
            _ => WalkedComparison::Unmodeled,
        },
    )
}

/// The value or initializer selected by an empty sum's `zero_of`.
/// Function-valued and declared rows remain outside this data-only path.
pub fn sum_zero_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    result: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultTarget>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let selected = (|| {
        let tables = program.tables.borrow();
        work.proof(
            u64::try_from(tables.dispatch.len())
                .map_err(|_| work.overflow())?,
        )?;
        let Some(member) = tables
            .dispatch
            .iter()
            .position(|member| member.label == "zero")
        else {
            return Ok(None);
        };
        let Some(selected) = super::dispatch::select_for(
            &tables,
            prelude,
            member,
            Some(result),
            None,
            &work,
        )?
        else {
            return Ok(None);
        };
        let row = &tables.dispatch[member].rows[selected.row];
        if row.input_contract.is_some()
            || !matches!(row.target, ir::Implementation::Definition { .. })
        {
            return Ok(None);
        }
        selected_row_references(
            program,
            shapes,
            site,
            (member, selected.row),
            prepared.map(PreparedProgram::target_catalog),
            meter,
        )?;
        Ok(Some((member, selected)))
    })()
    .map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidReference {
                at: Locator {
                    body: Some(site.0),
                    block: Some(site.1),
                    ..Locator::default()
                },
            },
            Into::into,
        )
    })?;
    selected
        .map(|selected| {
            default_target(program, shapes, &selected, result, meter)
        })
        .transpose()
        .map(Option::flatten)
}

/// A written `cmp` row the comparison walk reaches below a structural key
/// root: the field path to it, innermost first as `SourceWork` reads it, and
/// the row's function body, witnesses and receiver spot.
pub struct NestedComparison {
    pub(crate) fields: alloc::vec::Vec<usize>,
    pub(crate) body: usize,
    pub(crate) meanings: Forest,
    pub(crate) spot: usize,
}

/// A key position: its type, forward field path (when every step to it is
/// a known field), the meaning types above it, and whether it is the root.
type KeyPosition = (
    Type,
    Option<alloc::vec::Vec<usize>>,
    alloc::vec::Vec<Type>,
    bool,
);

/// The written `cmp` rows `Walk::cmp` can reach by recursing structurally
/// into a key of `key` type whose root has no written row: record fields,
/// tuple parts, sequence elements and packed payloads, as `ordered_children`
/// and `child` project them. `None` when a reachable position may select a
/// row the graph cannot enter at a known field: a declared row, a packed or
/// open type, a written row at an opaque type (see [`walked_row`]), or a
/// written row under a sequence or multi-constructor record.
#[expect(
    clippy::too_many_lines,
    reason = "one explicit-stack walk over the key's positions"
)]
pub fn nested_comparisons(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    key: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<alloc::vec::Vec<NestedComparison>>, crate::admission::RunError>
{
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    use alloc::vec::Vec;
    let at = Locator::default();
    let refuse = |_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut found = Vec::new();
    let mut unplaced: Vec<Type> = Vec::new();
    let mut pending: Vec<KeyPosition> =
        alloc::vec![(key.clone(), Some(Vec::new()), Vec::new(), true)];
    while let Some((ty, path, above, root)) = pending.pop() {
        work.allocation(
            1,
            above.len().saturating_add(1),
            above.len().saturating_add(1),
        )
        .map_err(refuse)?;
        if !root {
            match walked_comparison(program, shapes, &ty, None, prelude, meter)?
            {
                WalkedComparison::Structural => (),
                WalkedComparison::Unmodeled => return Ok(None),
                WalkedComparison::Definition(body, meanings, spot) => {
                    let Some(mut fields) = path else {
                        return Ok(None);
                    };
                    fields.reverse();
                    found.push(NestedComparison {
                        fields,
                        body,
                        meanings,
                        spot,
                    });
                    // A written row orders the pair itself: no recursion below it.
                    continue;
                }
            }
        }
        let tables = program.tables.borrow();
        let child = |path: &Option<Vec<usize>>, field: Option<usize>| {
            path.as_ref().zip(field).map(|(path, field)| {
                let mut path = path.clone();
                path.push(field);
                path
            })
        };
        let mut children: Vec<(Type, Option<Vec<usize>>)> = Vec::new();
        match &ty {
            Type::Unit | Type::Number(_) | Type::Function { .. } => (),
            Type::Tuple(parts) => {
                for (index, part) in parts.iter().enumerate() {
                    children.push((part.clone(), child(&path, Some(index))));
                }
            }
            // The element count is not a type-level field path here.
            Type::Array { element, .. } => {
                children.push(((**element).clone(), None));
            }
            Type::Meaning { index, arguments }
                if Some(*index) == prelude.vec
                    || Some(*index) == prelude.deque =>
            {
                if let Some(element) = arguments.first() {
                    children.push((element.clone(), None));
                }
            }
            Type::Meaning { index, arguments } => {
                let meaning = tables
                    .meanings
                    .get(*index)
                    .ok_or(RunError::InvalidReference { at })?;
                let single = meaning.constructors.len() == 1;
                for constructor in &meaning.constructors {
                    for (field, original) in
                        constructor.fields.iter().enumerate()
                    {
                        let mut projected = super::resource::materialize(
                            &original.ty,
                            &meaning.parameters,
                            arguments,
                            &tables,
                            &work,
                            &mut Ok,
                        )
                        .map_err(refuse)?;
                        let projected = projected
                            .0
                            .pop()
                            .ok_or(RunError::InvalidReference { at })?;
                        children.push((
                            projected,
                            child(&path, single.then_some(field)),
                        ));
                    }
                }
            }
            Type::Packed(_)
            | Type::Parameter(_)
            | Type::Session(_)
            | Type::All(_)
            | Type::Not(_)
            | Type::Sum(_) => return Ok(None),
        }
        drop(tables);
        for (child, mut path) in children.into_iter().rev() {
            work.pay(
                u64::try_from(above.len().saturating_add(unplaced.len()))
                    .unwrap_or(u64::MAX),
            )
            .map_err(refuse)?;
            // A recursive position has no finite field path. Positions
            // without one reach the same rows wherever they occur, so each
            // such type is walked once.
            if child == ty || above.contains(&child) {
                path = None;
            }
            if path.is_none() {
                if unplaced.contains(&child) {
                    continue;
                }
                unplaced.push(child.clone());
            }
            let mut next = above.clone();
            if matches!(ty, Type::Meaning { .. }) {
                next.push(ty.clone());
            }
            pending.push((child, path, next, false));
        }
    }
    Ok(Some(found))
}

pub fn protocol_body_context(
    program: &crate::mir::Program,
    body: usize,
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        value::Reason,
    };
    let at = Locator {
        body: Some(body),
        ..Locator::default()
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let tables = program.tables.borrow();
        work.nodes(1)?;
        work.edges(meanings.len())?;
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
        let context =
            program.receiver_contexts.get(body).and_then(Option::as_ref);
        if let Some(context) = context {
            context_witnesses(None, context, &copied.0, &|units| {
                work.proof(units)
                    .map_err(|_| RunError::from(RunBound::Work))
            })
            .map_err(|_| Reason::Host("invalid adapter witness".into()))?;
        }
        if let Some(result) =
            context.and_then(|context| context.protocol_result.as_ref())
        {
            let mut ty =
                super::calls::peel_protocol_result(&mut copied, result, &work)?;
            copied.0[result.meaning] = ty.0.pop().expect("one protocol result");
        }
        Ok(copied)
    })();
    result.map_err(|_: Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidReference { at }, Into::into)
    })
}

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
        &super::resource::Work::bounded(Rc::clone(meter)),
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
    tables: &'t ir::Tables,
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
    let work = super::resource::Work::bounded(Rc::clone(meter));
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
    let work = super::resource::Work::bounded(Rc::clone(meter));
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

fn record_parts(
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
        let work = super::resource::Work::bounded(Rc::clone(meter));
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        if shape.source_node != body.node || meanings.len() < body.hidden.len()
        {
            return Err(invalid());
        }
        let source = super::resource::materialize(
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

/// Which VM read a hidden witness feeds (contract C4); a position has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HiddenUse {
    /// `assign::repeat`: a `Number` that fits `u64` and `usize`.
    Length,
    /// `calls::admit_receiver_only` opens spot 0 against it, and
    /// `calls::adapter_prefix` writes it first: a value type at position 0.
    Receiver,
    /// `calls::peel_protocol_result` strips `arity` arrows from it, and
    /// `calls::adapter_meanings` writes it last: a callable at the last position.
    Callable { arity: usize },
}

/// The one hidden-witness role check, for all three uses.
///
/// `roles` is the compiler record of the body: when given, `position` must be
/// in it and carry exactly `used` at the place the VM writes that witness.
/// `actual` is the witnesses when known: the one at `position` must then be
/// the kind that VM read expects. Unresolved witnesses stay unknown.
/// `Ok(Some(n))` is only a known length.
pub fn hidden_witness(
    roles: Option<&[crate::compile::admission::HiddenRole]>,
    position: usize,
    used: HiddenUse,
    actual: Option<&[Type]>,
    pay: &dyn Fn(u64) -> Result<(), crate::admission::RunError>,
) -> Result<Option<u64>, crate::admission::RunError> {
    use crate::{
        admission::{Locator, RunError},
        compile::admission::HiddenRole,
    };
    let invalid = || RunError::InvalidInputReference {
        at: Locator::default(),
    };
    pay(1)?;
    if let Some(roles) = roles {
        let (expected, place) = match used {
            HiddenUse::Length => (
                HiddenRole {
                    length: true,
                    ..HiddenRole::default()
                },
                true,
            ),
            HiddenUse::Receiver => (
                HiddenRole {
                    receiver: true,
                    ..HiddenRole::default()
                },
                position == 0,
            ),
            HiddenUse::Callable { .. } => (
                HiddenRole {
                    callable: true,
                    ..HiddenRole::default()
                },
                position != 0 && position + 1 == roles.len(),
            ),
        };
        if !place || roles.get(position) != Some(&expected) {
            return Err(invalid());
        }
    }
    let Some(actual) = actual else {
        return Ok(None);
    };
    let ty = actual.get(position).ok_or_else(invalid)?;
    match (used, ty) {
        (_, Type::Parameter(_) | Type::Session(_))
            if !matches!(used, HiddenUse::Callable { .. }) =>
        {
            Ok(None)
        }
        (HiddenUse::Length, Type::Sum(_)) => Ok(None),
        (HiddenUse::Length, Type::Number(number)) => {
            pay(u64::try_from(number.bit_length().div_ceil(64))
                .map_err(|_| invalid())?)?;
            number
                .to_u64()
                .filter(|length| usize::try_from(*length).is_ok())
                .map(Some)
                .ok_or_else(invalid)
        }
        (HiddenUse::Receiver, Type::Number(_) | Type::Sum(_))
        | (HiddenUse::Length, _) => Err(invalid()),
        (HiddenUse::Receiver, _) => Ok(None),
        (HiddenUse::Callable { arity }, mut ty) => {
            // The VM peels exactly this spine; an unknown head is not callable.
            for _ in 0..arity {
                pay(1)?;
                let Type::Function { result, .. } = ty else {
                    return Err(invalid());
                };
                ty = result;
            }
            Ok(None)
        }
    }
}

pub fn repeat_length(
    length: &crate::mir::Length,
    meanings: &[Type],
    meter: &RunMeter,
) -> Result<Option<u64>, crate::admission::RunError> {
    meter.work(1)?;
    match length {
        crate::mir::Length::Fixed(length) => Ok(Some(*length)),
        crate::mir::Length::Hidden(index) => hidden_witness(
            None,
            *index,
            HiddenUse::Length,
            Some(meanings),
            &|units| meter.work(units).map_err(Into::into),
        ),
    }
}

/// The receiver and callable witnesses of one actual adapter context, before
/// the protocol result is peeled from them.
fn context_witnesses(
    roles: Option<&[crate::compile::admission::HiddenRole]>,
    context: &crate::mir::ReceiverContext,
    meanings: &[Type],
    pay: &dyn Fn(u64) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    hidden_witness(
        roles,
        context.receiver_meaning,
        HiddenUse::Receiver,
        Some(meanings),
        pay,
    )?;
    if let Some(result) = &context.protocol_result {
        hidden_witness(
            roles,
            result.meaning,
            HiddenUse::Callable {
                arity: result.arity,
            },
            Some(meanings),
            pay,
        )?;
    }
    Ok(())
}

pub fn aggregate_operands<'a>(
    value: &'a crate::mir::Rvalue,
    meanings: &[Type],
    meter: &RunMeter,
) -> Result<(&'a [crate::mir::Operand], bool), crate::admission::RunError> {
    meter.work(1)?;
    Ok(match value {
        crate::mir::Rvalue::Construct { fields, .. }
        | crate::mir::Rvalue::Tuple(fields)
        | crate::mir::Rvalue::Array(fields) => (fields, true),
        crate::mir::Rvalue::Wrap { value, .. }
        | crate::mir::Rvalue::Pack { value, .. } => {
            (core::slice::from_ref(value), true)
        }
        crate::mir::Rvalue::Repeat { value, length } => {
            match repeat_length(length, meanings, meter)? {
                Some(0) => (&[], true),
                Some(_) => (core::slice::from_ref(value), true),
                None => (core::slice::from_ref(value), false),
            }
        }
        _ => {
            return Err(crate::admission::RunError::InvalidReference {
                at: crate::admission::Locator::default(),
            })
        }
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "one ordered validation of the aggregate's source site and schema"
)]
pub fn aggregate_schema<'a>(
    program: &'a crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    creator_meanings: &[Type],
    expected: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<
    (Forest, &'a [crate::mir::Operand], bool, bool),
    crate::admission::RunError,
> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let invalid =
        || crate::value::Reason::Host("invalid aggregate source schema".into());
    let body = program
        .bodies
        .get(site.0)
        .ok_or(RunError::InvalidReference { at })?;
    let shape = shapes
        .get(site.0)
        .and_then(Option::as_ref)
        .ok_or(RunError::InvalidReference { at })?;
    let Some(crate::mir::Statement::Assign(local, value)) = body
        .blocks
        .get(site.1)
        .and_then(|block| block.statements.get(site.2))
    else {
        return Err(RunError::InvalidReference { at });
    };
    let (operands, ready) = aggregate_operands(value, creator_meanings, meter)?;
    if record_parts(value).is_some() {
        return constructed_fields(
            program,
            shapes,
            site,
            creator_meanings,
            expected,
            meter,
        )
        .map(|fields| (fields, operands, ready, false));
    }
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let tables = program.tables.borrow();
        let actual = project_context(
            &body.locals.get(*local).ok_or_else(invalid)?.ty,
            body,
            shape,
            creator_meanings,
            &tables,
            &work,
        )?;
        if !super::resource::equal_current(&actual.0[0], expected, &work)? {
            return Err(invalid());
        }
        work.nodes(1)?;
        work.edges(operands.len())?;
        let mut types = Forest::default();
        let mut identity_layer = false;
        match value {
            crate::mir::Rvalue::Tuple(parts) => {
                let Type::Tuple(fields) = &actual.0[0] else {
                    return Err(invalid());
                };
                if fields.len() != parts.len() {
                    return Err(invalid());
                }
                for field in fields {
                    let mut ty = super::resource::materialize(
                        field,
                        &[],
                        &[],
                        &tables,
                        &work,
                        &mut Ok,
                    )?;
                    types.0.append(&mut ty.0);
                }
            }
            crate::mir::Rvalue::Array(_)
            | crate::mir::Rvalue::Repeat { .. } => {
                let element = match &actual.0[0] {
                    Type::Array { element, .. } => &**element,
                    Type::Meaning { index, arguments }
                        if [prelude.vec, prelude.deque]
                            .contains(&Some(*index))
                            && arguments.len() == 1 =>
                    {
                        &arguments[0]
                    }
                    _ => return Err(invalid()),
                };
                for _ in operands {
                    let mut ty = super::resource::materialize(
                        element,
                        &[],
                        &[],
                        &tables,
                        &work,
                        &mut Ok,
                    )?;
                    types.0.append(&mut ty.0);
                }
            }
            crate::mir::Rvalue::Pack { tag, .. } => {
                let mut source = project_context(
                    tag,
                    body,
                    shape,
                    creator_meanings,
                    &tables,
                    &work,
                )?;
                if let Type::Packed(parts) = &actual.0[0] {
                    let mut found = false;
                    for part in parts {
                        work.proof(1)?;
                        if super::resource::equal_current(
                            part,
                            &source.0[0],
                            &work,
                        )? {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        if !super::resource::equal_current(
                            &source.0[0],
                            &actual.0[0],
                            &work,
                        )? {
                            return Err(invalid());
                        }
                        identity_layer = true;
                    }
                }
                types.0.append(&mut source.0);
            }
            _ => return Err(invalid()),
        }
        Ok::<_, crate::value::Reason>((types, identity_layer))
    })();
    result
        .map(|(types, identity_layer)| (types, operands, ready, identity_layer))
        .map_err(|_| {
            meter
                .exhausted()
                .map_or(RunError::InvalidInputReference { at }, Into::into)
        })
}

pub fn packed_source_link(
    program: &crate::mir::Program,
    source: &Type,
    inner: &crate::value::Packed,
    meter: &Rc<RunMeter>,
) -> Result<bool, crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let tables = program.tables.borrow();
    let result = (|| {
        let bindings =
            super::resource::capture_bindings(&[source], &tables, &work)?;
        super::resource::source_link(source, &bindings, inner, &work)
    })();
    result.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || crate::admission::RunError::InvalidInputReference {
                at: crate::admission::Locator::default(),
            },
            Into::into,
        )
    })
}

/// Materialize only the actual constructor fields. Callers separately retain
/// the authority for the schema being projected (source or native result).
fn record_field_types(
    tables: &ir::Tables,
    meaning: usize,
    arguments: &[Type],
    constructor: usize,
    count: usize,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    let invalid =
        || crate::value::Reason::Host("invalid selected record fields".into());
    let meaning = tables.meanings.get(meaning).ok_or_else(invalid)?;
    let variant = meaning.constructors.get(constructor).ok_or_else(invalid)?;
    if meaning.resource || variant.fields.len() != count {
        return Err(invalid());
    }
    work.edges(count)?;
    let mut result = Forest::default();
    for field in &variant.fields {
        work.proof(1)?;
        let mut ty = super::resource::materialize(
            &field.ty,
            &meaning.parameters,
            arguments,
            tables,
            work,
            &mut Ok,
        )?;
        result.0.append(&mut ty.0);
    }
    normalize_projected(&mut result, tables, work)?;
    Ok(result)
}

pub fn constructed_fields(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    creator_meanings: &[Type],
    expected: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let invalid = || {
        crate::value::Reason::Host("invalid constructed field source".into())
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        work.nodes(1)?;
        work.proof(1)?;
        let body = program.bodies.get(site.0).ok_or_else(invalid)?;
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let Some(crate::mir::Statement::Assign(local, value)) = body
            .blocks
            .get(site.1)
            .and_then(|block| block.statements.get(site.2))
        else {
            return Err(invalid());
        };
        let (meaning, constructor, fields) =
            record_parts(value).ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        let actual = project_context(
            &body.locals.get(*local).ok_or_else(invalid)?.ty,
            body,
            shape,
            creator_meanings,
            &tables,
            &work,
        )?;
        let Type::Meaning { index, arguments } = &actual.0[0] else {
            return Err(invalid());
        };
        if *index != meaning
            || !super::resource::equal_current(&actual.0[0], expected, &work)?
        {
            return Err(invalid());
        }
        record_field_types(
            &tables,
            *index,
            arguments,
            constructor,
            fields.len(),
            &work,
        )
    })();
    result.map_err(|_| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, Into::into)
    })
}

/// Recognize only the compiler's unchanged inactive Lift/Marked copy.
pub fn outcome_passthrough(
    program: &crate::mir::Program,
    site: (usize, usize, usize),
    meter: &Rc<RunMeter>,
) -> Result<Option<(usize, usize, usize)>, crate::admission::RunError> {
    use crate::mir::{Rvalue, Statement, Terminator};
    let invalid = || crate::admission::RunError::InvalidReference {
        at: crate::admission::Locator::default(),
    };
    let body = program.bodies.get(site.0).ok_or_else(invalid)?;
    let block = body.blocks.get(site.1).ok_or_else(invalid)?;
    let Some(Statement::Assign(local, Rvalue::Use(value))) =
        block.statements.get(site.2)
    else {
        return Ok(None);
    };
    let node = *block.nodes.get(site.2).ok_or_else(invalid)?;
    let tables = program.tables.borrow();
    let source = match tables.nodes.get(node).map(|node| &node.kind) {
        Some(ir::Kind::Lift { value, .. }) => *value,
        Some(ir::Kind::Marked { left, .. }) => *left,
        _ => return Ok(None),
    };
    if types_equal(&tables.nodes[source].ty, &body.locals[*local].ty, meter)? {
        return Ok(None);
    }
    for (index, predecessor) in body.blocks.iter().enumerate() {
        meter.work(1)?;
        if predecessor.nodes.last() != Some(&node) {
            continue;
        }
        let Terminator::Switch {
            value: switched,
            cases,
            otherwise,
        } = &predecessor.terminator
        else {
            continue;
        };
        if switched != value {
            continue;
        }
        meter
            .work(u64::try_from(cases.len()).map_err(|_| {
                meter.refuse(crate::admission::RunBound::Work)
            })?)?;
        let inactive = match tables.nodes[node].kind {
            ir::Kind::Lift { .. } => *otherwise == Some(site.1),
            ir::Kind::Marked { .. } => {
                cases.get(1).is_some_and(|case| case.1 == site.1)
            }
            _ => false,
        };
        if inactive {
            return Ok(Some((source, *local, index)));
        }
    }
    Ok(None)
}

/// Validate every inactive constructor of an authentic compiler copy once.
/// Return the original and copied schemas; projected sources retain their identity.
pub fn outcome_copy_schema(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize, usize),
    meanings: &[Type],
    meter: &Rc<RunMeter>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidInputReference {
        at: Locator {
            body: Some(site.0),
            block: Some(site.1),
            ..Locator::default()
        },
    };
    let (node, local, predecessor) =
        outcome_passthrough(program, site, meter)?.ok_or_else(invalid)?;
    let body = &program.bodies[site.0];
    let crate::mir::Terminator::Switch {
        cases, otherwise, ..
    } = &body.blocks[predecessor].terminator
    else {
        return Err(invalid());
    };
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let result = (|| {
        let tables = program.tables.borrow();
        let reason =
            || crate::value::Reason::Host("invalid outcome copy".into());
        let shape = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(reason)?;
        let mut source = project_context(
            &tables.nodes[node].ty,
            body,
            shape,
            meanings,
            &tables,
            &work,
        )?;
        let mut target = project_context(
            &body.locals[local].ty,
            body,
            shape,
            meanings,
            &tables,
            &work,
        )?;
        let Type::Meaning { index, arguments } = &source.0[0] else {
            return Err(reason());
        };
        let mut selected = false;
        for (key, constructor) in tables
            .meanings
            .get(*index)
            .ok_or_else(reason)?
            .constructors
            .iter()
            .enumerate()
        {
            work.proof(
                u64::try_from(cases.len())
                    .map_err(|_| work.overflow())?
                    .saturating_add(1),
            )?;
            if cases
                .iter()
                .find_map(|(case, target)| (*case == key).then_some(*target))
                .or(*otherwise)
                != Some(site.1)
            {
                continue;
            }
            selected = true;
            let fields = record_field_types(
                &tables,
                *index,
                arguments,
                key,
                constructor.fields.len(),
                &work,
            )?;
            let _target = unchanged_record_fields(
                &tables,
                &fields,
                &target.0[0],
                *index,
                key,
                constructor.fields.len(),
                &work,
            )?;
        }
        if !selected {
            return Err(reason());
        }
        source.0.append(&mut target.0);
        Ok(source)
    })();
    result.map_err(|_| meter.exhausted().map_or_else(invalid, Into::into))
}

fn unchanged_record_fields(
    tables: &ir::Tables,
    source: &Forest,
    result: &Type,
    meaning: usize,
    constructor: usize,
    count: usize,
    work: &super::resource::Work,
) -> Result<Forest, crate::value::Reason> {
    let invalid =
        || crate::value::Reason::Host("invalid native record output".into());
    let Type::Meaning { index, arguments } = result else {
        return Err(invalid());
    };
    if *index != meaning {
        return Err(invalid());
    }
    let fields = record_field_types(
        tables,
        *index,
        arguments,
        constructor,
        count,
        work,
    )?;
    if fields.0.len() != source.0.len() {
        return Err(invalid());
    }
    for (source, result) in source.0.iter().zip(&fields.0) {
        work.proof(1)?;
        if !super::resource::equal_current(source, result, work)? {
            return Err(invalid());
        }
    }
    Ok(fields)
}

fn sequence_element<'a>(
    ty: &'a Type,
    length: u64,
    prelude: &crate::value::Prelude,
    work: &super::resource::Work,
) -> Result<Option<&'a Type>, crate::value::Reason> {
    work.proof(1)?;
    match ty {
        Type::Array {
            element,
            length: expected,
        } => match &**expected {
            Type::Number(number) => {
                work.proof(
                    u64::try_from(number.bit_length().div_ceil(64))
                        .map_err(|_| work.overflow())?,
                )?;
                if number.to_u64() != Some(length) {
                    return Err(crate::value::Reason::Host(
                        "invalid mapped array extent".into(),
                    ));
                }
                Ok(Some(element))
            }
            Type::Parameter(_) | Type::Session(_) | Type::Sum(_) => Ok(None),
            _ => Err(crate::value::Reason::Host(
                "invalid mapped array length".into(),
            )),
        },
        Type::Meaning { index, arguments }
            if [prelude.vec, prelude.deque].contains(&Some(*index))
                && arguments.len() == 1 =>
        {
            Ok(Some(&arguments[0]))
        }
        _ => Err(crate::value::Reason::Host(
            "invalid mapped sequence schema".into(),
        )),
    }
}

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

enum SpecializationError {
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

fn specialize_meanings(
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

fn closure_meanings(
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

fn instantiation_parameters<'a>(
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

fn project_record(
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

#[cfg(test)]
#[path = "admission_closure_context_tests.rs"]
mod closure_context_tests;

/// Trusted-code reference inventory, before input shape or installed membership.
/// The returned sites belong only to this borrowed prospective physical program.
#[derive(Clone, Copy)]
pub enum ReferenceOrigins<'a> {
    Uniform(&'a crate::admission::producer::Catalog),
    Bodies(&'a [Rc<crate::admission::producer::Catalog>]),
}
#[derive(Clone, Copy)]
struct GenerationReferences<'a> {
    origins: ReferenceOrigins<'a>,
    target: &'a crate::admission::producer::Catalog,
}

pub fn program_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    roots: &[usize],
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::RunError> {
    references_using(program, shapes, roots, None, meter)
}
pub fn program_generation_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    roots: &[usize],
    origins: ReferenceOrigins<'_>,
    target: &crate::admission::producer::Catalog,
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::RunError> {
    references_using(
        program,
        shapes,
        roots,
        Some(GenerationReferences { origins, target }),
        meter,
    )
}
fn references_using(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    roots: &[usize],
    generations: Option<GenerationReferences<'_>>,
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::RunError> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admission::Locator::default(),
        pending: alloc::vec::Vec::new(),
        seen: alloc::vec::Vec::new(),
        constants: alloc::vec::Vec::new(),
        generations,
        stale: core::cell::Cell::new(false),
    };
    let result = (|| {
        work.edges(roots.len())?;
        work.proof(u64::try_from(roots.len()).map_err(|_| work.overflow())?)?;
        scan.pending.extend(roots.iter().map(|body| (*body, 0)));
        scan.run()
    })();
    result.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || {
                if scan.stale.get() {
                    crate::admission::RunError::StaleContext { at: scan.at }
                } else {
                    crate::admission::RunError::InvalidReference { at: scan.at }
                }
            },
            |bound| crate::admission::RunError::LimitExceeded {
                bound,
                at: scan.at,
            },
        )
    })?;
    Ok(scan.seen)
}

struct References<'a> {
    program: &'a crate::mir::Program,
    shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
    work: &'a super::resource::Work,
    at: crate::admission::Locator,
    pending: alloc::vec::Vec<(usize, usize)>,
    seen: alloc::vec::Vec<(usize, usize)>,
    constants: alloc::vec::Vec<(usize, usize)>,
    generations: Option<GenerationReferences<'a>>,
    stale: core::cell::Cell<bool>,
}
impl References<'_> {
    /// A program of declaration-only lines has no node yet: the compiler
    /// lowers its main and each module init, which only yield `Unit`, at
    /// the placeholder node 0. Their statements and terminators are still
    /// scanned, and each must be a [`Self::unit_placeholder`].
    fn empty_unit_body(
        &self,
        body: usize,
        tables: &ir::Tables,
    ) -> Result<bool, crate::value::Reason> {
        if !tables.nodes.is_empty() {
            return Ok(false);
        }
        if body == self.program.main {
            return Ok(true);
        }
        let inits = &self.program.inits;
        self.work
            .proof(u64::try_from(inits.len()).unwrap_or(u64::MAX))?;
        Ok(inits.iter().any(|(_, init)| *init == body))
    }
    /// Whether the part at `index` of an exempt body's `block` is one the
    /// compiler's unit body holds: a constant copy, an empty charge or a
    /// `Return`. None of them can fault, so no node is needed to locate a
    /// fault there.
    fn unit_placeholder(block: &crate::mir::Block, index: usize) -> bool {
        use crate::mir::{Operand, Rvalue, Statement, Terminator};
        match block.statements.get(index) {
            None => matches!(block.terminator, Terminator::Return),
            Some(Statement::Assign(_, Rvalue::Use(Operand::Const(_)))) => true,
            Some(Statement::Charge(nodes)) => nodes.is_empty(),
            Some(_) => false,
        }
    }
    fn check(
        &self,
        body: usize,
        space: crate::admission::producer::Space,
        index: usize,
    ) -> Result<(), crate::value::Reason> {
        let Some(generations) = self.generations else {
            return Ok(());
        };
        self.work.proof(1)?;
        let origin = match generations.origins {
            ReferenceOrigins::Uniform(origin) => origin,
            ReferenceOrigins::Bodies(origins) => {
                origins.get(body).ok_or_else(Self::invalid)?.as_ref()
            }
        };
        let original = origin.generations.get(space, index);
        if original.is_none()
            || original != generations.target.generations.get(space, index)
        {
            self.stale.set(true);
            return Err(crate::value::Reason::Host(
                "stale code reference".into(),
            ));
        }
        Ok(())
    }
    fn resolved_check(
        &self,
        body: usize,
        space: Space,
        index: usize,
        current: bool,
    ) -> Result<(), crate::value::Reason> {
        if !current {
            return self.check(body, space, index);
        }
        let Some(generations) = self.generations else {
            return Ok(());
        };
        self.work.proof(1)?;
        if generations.target.generations.get(space, index).is_none() {
            return Err(Self::invalid());
        }
        Ok(())
    }
    fn ty(
        &self,
        body: usize,
        ty: &Type,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        let target = self
            .generations
            .map(|generations| generations.target.tables.borrow());
        type_references_using(
            ty,
            tables,
            target.as_deref().unwrap_or(tables),
            self.work,
            &mut |space, index, current| {
                self.resolved_check(body, space, index, current)
            },
        )
    }
    fn predicate(
        &self,
        body: usize,
        predicate: &ir::Predicate,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        let target = self
            .generations
            .map(|generations| generations.target.tables.borrow());
        visit_predicate_tests_using(
            predicate,
            tables,
            target.as_deref().unwrap_or(tables),
            self.work,
            &mut |_, _, _| Ok(()),
            &mut |space, index, current| {
                self.resolved_check(body, space, index, current)
            },
        )
    }
    fn origin(
        &self,
        body: usize,
    ) -> Result<
        Option<&crate::admission::producer::Catalog>,
        crate::value::Reason,
    > {
        let Some(generations) = self.generations else {
            return Ok(None);
        };
        Ok(Some(match generations.origins {
            ReferenceOrigins::Uniform(origin) => origin,
            ReferenceOrigins::Bodies(origins) => {
                origins.get(body).ok_or_else(Self::invalid)?.as_ref()
            }
        }))
    }
    fn row(
        &self,
        body: usize,
        dispatch: usize,
        row: usize,
    ) -> Result<(), crate::value::Reason> {
        let Some(origin) = self.origin(body)? else {
            return Ok(());
        };
        self.work.proof(1)?;
        let original = origin.generations.row(dispatch, row);
        if original.is_none()
            || original
                != self
                    .generations
                    .expect("generation origin")
                    .target
                    .generations
                    .row(dispatch, row)
        {
            self.stale.set(true);
            return Err(crate::value::Reason::Host(
                "stale row reference".into(),
            ));
        }
        Ok(())
    }
    fn instantiation(
        &self,
        body: usize,
        record: &ir::Instantiation,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        self.check(body, Space::Node, record.node)?;
        match record.target {
            ir::InstantiationTarget::Definition(index) => {
                self.check(body, Space::Definition, index)?;
            }
            ir::InstantiationTarget::Slot(index) => {
                self.check(body, Space::Slot, index)?;
            }
        }
        if let Some((dispatch, row)) = record.row {
            self.check(body, Space::Dispatch, dispatch)?;
            self.row(body, dispatch, row)?;
        }
        self.work.proof(
            u64::try_from(record.bindings.arguments.0.len())
                .map_err(|_| self.work.overflow())?,
        )?;
        for ty in &record.bindings.arguments.0 {
            self.ty(body, ty, tables)?;
        }
        Ok(())
    }
    fn constant(
        &self,
        body: usize,
        value: &crate::value::Value,
        tables: &ir::Tables,
    ) -> Result<(), crate::value::Reason> {
        if self.generations.is_none() {
            return Ok(());
        }
        match value {
            crate::value::Value::Record(record) => {
                self.check(body, Space::Meaning, record.meaning)?;
            }
            crate::value::Value::Meaning(meaning) => {
                self.ty(body, meaning.as_type(), tables)?;
            }
            crate::value::Value::Packed(packed) => {
                self.ty(body, packed.source_type(), tables)?;
                self.ty(body, packed.target_type(), tables)?;
            }
            _ => (),
        }
        Ok(())
    }
    fn invalid() -> crate::value::Reason {
        crate::value::Reason::Host("invalid code reference".into())
    }
    /// A receiver context's roles, and no receiver or callable role without it.
    fn context_roles(
        &self,
        index: usize,
        roles: &[crate::compile::admission::HiddenRole],
    ) -> Result<(), crate::value::Reason> {
        let context = self
            .program
            .receiver_contexts
            .get(index)
            .and_then(Option::as_ref);
        if let Some(context) = context {
            self.role(roles, context.receiver_meaning, HiddenUse::Receiver)?;
            if let Some(result) = &context.protocol_result {
                if result.arity != self.program.bodies[index].arity {
                    return Err(Self::invalid());
                }
                let arity = result.arity;
                self.role(
                    roles,
                    result.meaning,
                    HiddenUse::Callable { arity },
                )?;
            }
        }
        self.work.proof(
            u64::try_from(roles.len()).map_err(|_| self.work.overflow())?,
        )?;
        let receivers = roles.iter().filter(|role| role.receiver).count();
        let callables = roles.iter().filter(|role| role.callable).count();
        let protocol = context.is_some_and(|c| c.protocol_result.is_some());
        if receivers != usize::from(context.is_some())
            || callables != usize::from(protocol)
        {
            return Err(Self::invalid());
        }
        Ok(())
    }
    fn role(
        &self,
        roles: &[crate::compile::admission::HiddenRole],
        position: usize,
        used: HiddenUse,
    ) -> Result<(), crate::value::Reason> {
        let work = self.work;
        hidden_witness(Some(roles), position, used, None, &|units| {
            work.proof(units).map_err(|_| {
                crate::admission::RunError::from(
                    crate::admission::RunBound::Work,
                )
            })
        })
        .map(drop)
        .map_err(|_| Self::invalid())
    }
    fn queue(
        &mut self,
        body: usize,
        block: usize,
    ) -> Result<(), crate::value::Reason> {
        if self
            .program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .is_none()
        {
            return Err(Self::invalid());
        }
        self.work.edges(1)?;
        self.pending.push((body, block));
        Ok(())
    }
    fn operand(
        &mut self,
        body: usize,
        operand: &crate::mir::Operand,
    ) -> Result<Option<usize>, crate::value::Reason> {
        use crate::mir::Operand;
        self.work.proof(1)?;
        let current = &self.program.bodies[body];
        match operand {
            Operand::Local(index) if *index < current.locals.len() => (),
            Operand::Capture(index) if *index < current.captures => (),
            Operand::Hidden(index) if *index < current.hidden.len() => (),
            Operand::Const(index) => {
                let program = self.program;
                let value =
                    program.constants.get(*index).ok_or_else(Self::invalid)?;
                self.work.proof(
                    u64::try_from(self.constants.len())
                        .map_err(|_| self.work.overflow())?,
                )?;
                let scope = match self
                    .generations
                    .map(|generations| generations.origins)
                {
                    Some(ReferenceOrigins::Bodies(_)) => body,
                    _ => 0,
                };
                let key = (*index, scope);
                if !self.constants.contains(&key) {
                    self.work.edges(1)?;
                    self.constants.push(key);
                    let work = self.work;
                    let shapes = self.shapes;
                    crate::value::resource::bounded_values(
                        value,
                        &mut |kind, amount| {
                            super::resource::data_charge(kind, amount, work)
                        },
                        &mut |value| {
                            self.constant(
                                body,
                                value,
                                &program.tables.borrow(),
                            )?;
                            value_reference(
                                value,
                                &program.tables.borrow(),
                                work,
                            )?;
                            if let crate::value::Value::Function(closure) =
                                value
                            {
                                drop(closure_meanings(
                                    program, shapes, closure, None, work,
                                )?);
                                self.queue(closure.body, 0)?;
                            }
                            Ok(())
                        },
                    )?;
                }
            }
            Operand::Global(index) => {
                self.check(body, Space::Definition, *index)?;
                if self
                    .program
                    .tables
                    .borrow()
                    .definitions
                    .get(*index)
                    .is_none()
                {
                    return Err(Self::invalid());
                }
                if let Some(Some(body)) = self.program.globals.get(*index) {
                    self.queue(*body, 0)?;
                }
            }
            _ => return Err(Self::invalid()),
        }
        Ok(None)
    }
    fn body(&self, index: usize) -> Result<(), crate::value::Reason> {
        let body = &self.program.bodies[index];
        let shape = self
            .shapes
            .get(index)
            .and_then(Option::as_ref)
            .ok_or_else(Self::invalid)?;
        if shape.source_node != body.node
            || shape.captures.0.len() != body.captures
            || shape.roles.len() != body.hidden.len()
            || body.locals.len() < self.work.sum(body.arity, 1)?
            || shape.callable.0.len() != 1
        {
            return Err(Self::invalid());
        }
        let tables = self.program.tables.borrow();
        if !self.empty_unit_body(index, &tables)? {
            self.check(index, Space::Node, body.node)?;
            if tables.nodes.get(body.node).is_none() {
                return Err(Self::invalid());
            }
        }
        if let Some(owner) = shape.owner {
            match owner {
                ir::InstantiationTarget::Definition(definition) => {
                    self.check(index, Space::Definition, definition)?;
                }
                ir::InstantiationTarget::Slot(slot) => {
                    self.check(index, Space::Slot, slot)?;
                }
            }
        }
        if let Some(binding) = &body.binding {
            if binding.callee_capture >= body.captures
                || binding.open.len() != body.arity
            {
                return Err(Self::invalid());
            }
        }
        if let Some(Some(context)) = self.program.receiver_contexts.get(index) {
            if let Some(entry) = context.input_contract {
                self.check(index, Space::Entry, entry)?;
            }
            if context
                .input_contract
                .is_some_and(|entry| tables.entries.get(entry).is_none())
            {
                return Err(Self::invalid());
            }
        }
        self.context_roles(index, &shape.roles)?;
        for local in &body.locals {
            self.work.nodes(1)?;
            if let Some(slot) = local.slot {
                self.check(index, Space::Slot, slot)?;
            }
            if local
                .slot
                .is_some_and(|slot| tables.slots.get(slot).is_none())
            {
                return Err(Self::invalid());
            }
            self.ty(index, &local.ty, &tables)?;
        }
        for ty in shape.captures.0.iter().chain(&shape.callable.0) {
            self.ty(index, ty, &tables)?;
        }
        if self.generations.is_some() {
            self.work.proof(
                u64::try_from(shape.calls.len())
                    .map_err(|_| self.work.overflow())?,
            )?;
            for call in &shape.calls {
                for ty in &call.parameters.0 {
                    self.ty(index, ty, &tables)?;
                }
                if let Some(record) = &call.instantiation {
                    self.instantiation(index, record, &tables)?;
                }
            }
            self.work.proof(
                u64::try_from(shape.creations.len())
                    .map_err(|_| self.work.overflow())?,
            )?;
            for (_, record) in &shape.creations {
                self.instantiation(index, record, &tables)?;
            }
        }
        Ok(())
    }
    fn rvalue(
        &mut self,
        current: usize,
        value: &crate::mir::Rvalue,
    ) -> Result<(), crate::value::Reason> {
        use crate::mir::{Length, Rvalue};
        let program = self.program;
        let tables = program.tables.borrow();
        match value {
            Rvalue::Construct {
                meaning,
                constructor,
                fields,
            } => {
                self.check(current, Space::Meaning, *meaning)?;
                let fields_count = tables
                    .meanings
                    .get(*meaning)
                    .and_then(|meaning| meaning.constructors.get(*constructor))
                    .ok_or_else(Self::invalid)?
                    .fields
                    .len();
                if fields_count != fields.len() {
                    return Err(Self::invalid());
                }
            }
            Rvalue::Wrap {
                meaning,
                constructor,
                ..
            } => {
                self.check(current, Space::Meaning, *meaning)?;
                if tables
                    .meanings
                    .get(*meaning)
                    .and_then(|meaning| meaning.constructors.get(*constructor))
                    .is_none_or(|constructor| constructor.fields.len() != 1)
                {
                    return Err(Self::invalid());
                }
            }
            Rvalue::Closure {
                body,
                captures,
                meanings,
            } => {
                let target =
                    program.bodies.get(*body).ok_or_else(Self::invalid)?;
                if captures.len() != target.captures
                    || meanings.len() != target.hidden.len()
                {
                    return Err(Self::invalid());
                }
                for ty in meanings {
                    self.ty(current, ty, &tables)?;
                }
                self.queue(*body, 0)?;
            }
            Rvalue::Repeat {
                length: Length::Hidden(position),
                ..
            } => {
                let shape =
                    self.shapes[current].as_ref().ok_or_else(Self::invalid)?;
                self.role(&shape.roles, *position, HiddenUse::Length)?;
            }
            Rvalue::Cast { from, to, .. } => {
                self.ty(current, from, &tables)?;
                self.ty(current, to, &tables)?;
            }
            Rvalue::Convert { predicate, .. } => {
                self.predicate(current, predicate, &tables)?;
            }
            Rvalue::Pack { tag, .. } => self.ty(current, tag, &tables)?,
            Rvalue::Native { op, .. } => {
                self.check(current, Space::Declaration, *op)?;
                if tables.declarations.get(*op).is_none() {
                    return Err(Self::invalid());
                }
            }
            Rvalue::Use(_)
            | Rvalue::Admit { .. }
            | Rvalue::Tuple(_)
            | Rvalue::Array(_)
            | Rvalue::Repeat {
                length: Length::Fixed(_),
                ..
            }
            | Rvalue::Field(_, _)
            | Rvalue::Length(_) => (),
        }
        Ok(())
    }
    #[expect(
        clippy::too_many_lines,
        reason = "test scenario: one linear fixture and its assertions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn run(&mut self) -> Result<(), crate::value::Reason> {
        use crate::mir::{Callee, Statement, Terminator, Witness};
        while let Some((body_index, block_index)) = self.pending.pop() {
            self.at = crate::admission::Locator {
                body: Some(body_index),
                block: Some(block_index),
                ..crate::admission::Locator::default()
            };
            self.work.nodes(1)?;
            let mut known_body = false;
            let mut known = false;
            for prior in &self.seen {
                self.work.proof(1)?;
                known_body |= prior.0 == body_index;
                if *prior == (body_index, block_index) {
                    known = true;
                    break;
                }
            }
            if known {
                continue;
            }
            let program = self.program;
            let body =
                program.bodies.get(body_index).ok_or_else(Self::invalid)?;
            let block =
                body.blocks.get(block_index).ok_or_else(Self::invalid)?;
            if !known_body {
                self.body(body_index)?;
            }
            if block.nodes.len() != self.work.sum(block.statements.len(), 1)? {
                return Err(Self::invalid());
            }
            self.work.edges(1)?;
            self.seen.push((body_index, block_index));
            for (index, node) in block.nodes.iter().enumerate() {
                self.work.nodes(1)?;
                let tables = program.tables.borrow();
                if !self.empty_unit_body(body_index, &tables)? {
                    self.check(body_index, Space::Node, *node)?;
                    let original =
                        tables.nodes.get(*node).ok_or_else(Self::invalid)?;
                    self.check(
                        body_index,
                        Space::Namespace,
                        original.namespace,
                    )?;
                    self.at.node = Some(*node);
                    self.at.span = original.span;
                } else if !Self::unit_placeholder(block, index) {
                    return Err(Self::invalid());
                }
                let Some(statement) = block.statements.get(index) else {
                    break;
                };
                super::globals::in_statement(statement, &mut |operand| {
                    self.operand(body_index, operand)
                })?;
                match statement {
                    Statement::Assign(dest, value) => {
                        if *dest >= body.locals.len() {
                            return Err(Self::invalid());
                        }
                        self.rvalue(body_index, value)?;
                    }
                    Statement::Charge(nodes) => {
                        self.work.proof(
                            u64::try_from(nodes.len())
                                .map_err(|_| self.work.overflow())?,
                        )?;
                        for node in nodes {
                            self.check(body_index, Space::Node, *node)?;
                            if tables.nodes.get(*node).is_none() {
                                return Err(Self::invalid());
                            }
                        }
                    }
                    Statement::Store { definition, .. } => {
                        self.check(body_index, Space::Definition, *definition)?;
                        if tables.definitions.get(*definition).is_none() {
                            return Err(Self::invalid());
                        }
                    }
                    Statement::Enter { entry, .. } => {
                        self.check(body_index, Space::Entry, *entry)?;
                        let entry = tables
                            .entries
                            .get(*entry)
                            .ok_or_else(Self::invalid)?;
                        self.predicate(body_index, &entry.predicate, &tables)?;
                    }
                    Statement::Push { key, .. } => {
                        self.check(body_index, Space::Key, *key)?;
                        if tables.keys.get(*key).is_none() {
                            return Err(Self::invalid());
                        }
                    }
                    Statement::Pop | Statement::Line(_) => (),
                }
            }
            super::globals::in_terminator(&block.terminator, &mut |operand| {
                self.operand(body_index, operand)
            })?;
            match &block.terminator {
                Terminator::Goto(target) => self.queue(body_index, *target)?,
                Terminator::Switch {
                    cases, otherwise, ..
                } => {
                    for (_, target) in cases {
                        self.work.proof(1)?;
                        self.queue(body_index, *target)?;
                    }
                    if let Some(target) = otherwise {
                        self.queue(body_index, *target)?;
                    }
                }
                Terminator::Test {
                    predicate,
                    pass,
                    fail,
                    ..
                } => {
                    self.predicate(
                        body_index,
                        predicate,
                        &program.tables.borrow(),
                    )?;
                    self.queue(body_index, *pass)?;
                    self.queue(body_index, *fail)?;
                }
                Terminator::Call {
                    callee,
                    meanings,
                    dest,
                    target,
                    ..
                } => {
                    let tables = program.tables.borrow();
                    if *dest >= body.locals.len() {
                        return Err(Self::invalid());
                    }
                    for ty in meanings {
                        self.ty(body_index, ty, &tables)?;
                    }
                    match callee {
                        Callee::Body(body) => self.queue(*body, 0)?,
                        Callee::Host(index) | Callee::Native(index) => {
                            self.check(body_index, Space::Declaration, *index)?;
                            if tables.declarations.get(*index).is_none() {
                                return Err(Self::invalid());
                            }
                        }
                        Callee::Derived { ty, .. } => {
                            self.ty(body_index, ty, &tables)?;
                        }
                        Callee::Dispatch { member, witness } => {
                            self.check(body_index, Space::Dispatch, *member)?;
                            if tables.dispatch.get(*member).is_none() {
                                return Err(Self::invalid());
                            }
                            match witness {
                                Witness::Meaning(ty) => {
                                    self.ty(body_index, ty, &tables)?;
                                }
                                Witness::Value(_) => (),
                            }
                        }
                        Callee::Value(_) => (),
                    }
                    self.queue(body_index, *target)?;
                }
                Terminator::Return | Terminator::Unreachable => (),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "admission_code_reference_tests.rs"]
mod code_reference_tests;

#[cfg(test)]
#[path = "admission_call_context_tests.rs"]
mod call_context_tests;

#[cfg(test)]
#[path = "admission_instantiation_scope_tests.rs"]
mod instantiation_scope_tests;

#[cfg(test)]
#[path = "admission_generic_guard_context_tests.rs"]
mod generic_guard_context_tests;

#[cfg(test)]
#[path = "admission_prototype_conversion_tests.rs"]
mod prototype_conversion_tests;

#[cfg(test)]
#[path = "admission_numeric_projection_tests.rs"]
mod numeric_projection_tests;

#[cfg(test)]
#[path = "admission_packed_inspection_tests.rs"]
mod packed_inspection_tests;

#[cfg(test)]
#[path = "admission_proof_replay_tests.rs"]
mod proof_replay_tests;

#[cfg(test)]
#[path = "admission_receiver_opening_tests.rs"]
mod receiver_opening_tests;

#[cfg(test)]
#[path = "admission_pending_proof_tests.rs"]
mod pending_proof_tests;

#[cfg(test)]
#[path = "admission_prepared_program_tests.rs"]
mod prepared_program_tests;

#[cfg(test)]
#[path = "admission_generation_reference_tests.rs"]
mod generation_reference_tests;

#[cfg(test)]
#[path = "admission_default_leaf_authority_tests.rs"]
mod default_leaf_authority_tests;

/// A hidden length must be a `Number` meaning that fits `u64` and `usize`.
/// No checked source reaches a wrong one: an `Executable` cannot be forged,
/// and a length-generic default fails to compile before admission (see the
/// freeze report), so the boundary is exercised here directly.
#[cfg(test)]
#[path = "admission_hidden_length_tests.rs"]
mod hidden_length_tests;

/// The receiver and protocol-result callable roles (C4) beside the length
/// role: the one check refuses a wrong role record, a wrong position, an
/// out-of-range index and a wrong witness kind. As with lengths, an
/// `Executable` cannot be forged, so the private boundary is tested here.
#[cfg(test)]
#[path = "admission_hidden_role_tests.rs"]
mod hidden_role_tests;

#[cfg(test)]
#[path = "admission_outcome_field_tests.rs"]
mod outcome_field_tests;
