use super::{
    ir, normalize_projected, project_context, record_parts, types_equal,
    Forest, Rc, RunMeter, Type,
};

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
pub(super) fn context_witnesses(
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
pub(super) fn record_field_types(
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

pub(super) fn unchanged_record_fields(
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

pub(super) fn sequence_element<'a>(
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
