use super::{
    checked_native, ir, native_default, project_context, record_field_types,
    supplied_context, DefaultLeaf, Forest, GenerationReferences,
    InvocationShape, PreparedProgram, Rc, ReferenceOrigins, References,
    RunMeter, Space, Type,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultLeafEvidence {
    pub(crate) leaf: DefaultLeaf,
    pub(crate) selected: Option<(usize, usize)>,
    pub(crate) intrinsic: Option<usize>,
}

pub(super) fn selected_row_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    selected: (usize, usize),
    target: Option<&crate::admission::producer::Catalog>,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::value::Reason> {
    let work = super::resource::Work::bounded(Rc::clone(meter));
    work.nodes(3)?;
    let scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admission::Locator {
            body: Some(site.0),
            block: Some(site.1),
            member: Some(selected.0),
            ..crate::admission::Locator::default()
        },
        pending: alloc::vec::Vec::new(),
        seen: alloc::vec::Vec::new(),
        constants: alloc::vec::Vec::new(),
        generations: target.map(|target| GenerationReferences {
            origins: ReferenceOrigins::Uniform(target),
            target,
        }),
        stale: core::cell::Cell::new(false),
    };
    let tables = program.tables.borrow();
    scan.check(site.0, Space::Dispatch, selected.0)?;
    scan.row(site.0, selected.0, selected.1)?;
    let row = tables
        .dispatch
        .get(selected.0)
        .and_then(|member| member.rows.get(selected.1))
        .ok_or_else(References::invalid)?;
    scan.ty(site.0, &row.receiver, &tables)?;
    scan.ty(site.0, &row.ty, &tables)?;
    if let Some(argument) = &row.argument {
        scan.ty(site.0, argument, &tables)?;
    }
    if let Some(entry) = row.input_contract {
        scan.check(site.0, Space::Entry, entry)?;
        let entry =
            tables.entries.get(entry).ok_or_else(References::invalid)?;
        scan.predicate(site.0, &entry.predicate, &tables)?;
    }
    match &row.target {
        ir::Implementation::Definition { index, meanings } => {
            scan.check(site.0, Space::Definition, *index)?;
            if tables.definitions.get(*index).is_none() {
                return Err(References::invalid());
            }
            for ty in meanings {
                work.proof(1)?;
                scan.ty(site.0, ty, &tables)?;
            }
        }
        ir::Implementation::Declared(index) => {
            scan.check(site.0, Space::Declaration, *index)?;
            if tables.declarations.get(*index).is_none() {
                return Err(References::invalid());
            }
        }
        ir::Implementation::Derived { ty, .. } => {
            scan.ty(site.0, ty, &tables)?;
        }
        ir::Implementation::Field(_) => (),
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultPartKind {
    Leaf(DefaultLeaf),
    Tuple,
    Array(usize),
    Record { meaning: usize, constructor: usize },
    Written,
    Pending,
}

pub struct DefaultPartPlan {
    pub(crate) kind: DefaultPartKind,
    pub(crate) selected: Option<(usize, crate::compile::dispatch::Selected)>,
    pub(crate) intrinsic: Option<usize>,
    pub(crate) parts: Forest,
}

#[expect(
    clippy::too_many_lines,
    reason = "one selection: the written-row route and the structural fallback share the selected row and intrinsic, and each early return reports both"
)]
pub fn default_part_plan(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    ty: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultPartPlan>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    if let Some(prepared) = prepared {
        if !core::ptr::eq(program, prepared.program())
            || !Rc::ptr_eq(&program.tables, &prepared.code.0.catalog.tables)
        {
            return Err(RunError::InvalidReference { at });
        }
    }
    let target = prepared.map(|prepared| prepared.code.0.catalog.as_ref());
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let mut native_failure = None;
    let result = (|| {
        let invalid =
            || crate::value::Reason::Host("invalid default leaf source".into());
        let tables = program.tables.borrow();
        let mut selected = None;
        let mut intrinsic = None;
        if let Type::Meaning { index, .. } = ty {
            let meaning = tables.meanings.get(*index).ok_or_else(invalid)?;
            let member = super::natives::default_member(&tables, &work)?;
            if let Some((member, selection)) =
                super::defaults::selection(&tables, prelude, member, ty, &work)?
            {
                let row = tables
                    .dispatch
                    .get(member)
                    .and_then(|member| member.rows.get(selection.row))
                    .ok_or_else(invalid)?;
                selected_row_references(
                    program,
                    shapes,
                    site,
                    (member, selection.row),
                    target,
                    meter,
                )?;
                let projected = super::resource::materialize(
                    &row.ty,
                    &[],
                    &[],
                    &tables,
                    &work,
                    &mut Ok,
                )?;
                work.allocation(
                    1,
                    selection.bindings.len(),
                    selection.bindings.len(),
                )?;
                let mut bindings = selection
                    .bindings
                    .iter()
                    .map(|(parameter, ty)| (*parameter, ty))
                    .collect();
                if !super::resource::matches(
                    &projected.0[0],
                    ty,
                    &mut bindings,
                    &work,
                )? {
                    return Err(invalid());
                }
                let route =
                    super::pending::supplied_route(&row.target, |op| {
                        let declaration =
                            tables.declarations.get(op).ok_or_else(invalid)?;
                        if Some(declaration.namespace)
                            != tables.prelude_namespace
                        {
                            return Ok(false);
                        }
                        match checked_native(program, op, meter) {
                            Ok(_) => {
                                intrinsic = Some(op);
                                Ok(true)
                            }
                            Err(error) => {
                                native_failure = Some(error);
                                Err(invalid())
                            }
                        }
                    })?;
                selected = Some((member, selection));
                if route != super::pending::SuppliedRoute::Structural {
                    return Ok(Some(DefaultPartPlan {
                        kind: DefaultPartKind::Written,
                        selected,
                        intrinsic,
                        parts: Forest::default(),
                    }));
                }
            }
            // The VM rejects intrinsic single-constructor resource defaults;
            // structural::default alone is not that admission prerequisite.
            if meaning.resource {
                return Ok(Some(DefaultPartPlan {
                    kind: DefaultPartKind::Pending,
                    selected,
                    intrinsic,
                    parts: Forest::default(),
                }));
            }
        }
        let (kind, parts) = if let Some(leaf) =
            crate::value::structural::default_leaf(ty, &tables, prelude)
        {
            if let DefaultLeaf::Record {
                meaning,
                constructor,
            } = leaf
            {
                let Type::Meaning { index, arguments } = ty else {
                    return Err(invalid());
                };
                if *index != meaning {
                    return Err(invalid());
                }
                let _fields = record_field_types(
                    &tables,
                    meaning,
                    arguments,
                    constructor,
                    0,
                    &work,
                )?;
            }
            (DefaultPartKind::Leaf(leaf), Forest::default())
        } else {
            work.nodes(1)?;
            match ty {
                Type::Tuple(parts) => (
                    DefaultPartKind::Tuple,
                    super::defaults::parts(
                        parts.iter(),
                        &[],
                        &[],
                        &tables,
                        &work,
                    )?,
                ),
                Type::Array { element, length } => {
                    let Type::Number(number) = &**length else {
                        return Ok(Some(DefaultPartPlan {
                            kind: DefaultPartKind::Pending,
                            selected,
                            intrinsic,
                            parts: Forest::default(),
                        }));
                    };
                    work.proof(
                        u64::try_from(number.bit_length().div_ceil(64))
                            .map_err(|_| work.overflow())?,
                    )?;
                    let length = super::defaults::array_length(length)
                        .ok_or_else(invalid)?;
                    (
                        DefaultPartKind::Array(length),
                        super::defaults::parts(
                            core::iter::once(element.as_ref()),
                            &[],
                            &[],
                            &tables,
                            &work,
                        )?,
                    )
                }
                Type::Meaning { index, arguments } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    let [constructor] = meaning.constructors.as_slice() else {
                        return Ok(Some(DefaultPartPlan {
                            kind: DefaultPartKind::Pending,
                            selected,
                            intrinsic,
                            parts: Forest::default(),
                        }));
                    };
                    (
                        DefaultPartKind::Record {
                            meaning: *index,
                            constructor: 0,
                        },
                        super::defaults::parts(
                            constructor.fields.iter().map(|field| &field.ty),
                            &meaning.parameters,
                            arguments,
                            &tables,
                            &work,
                        )?,
                    )
                }
                _ => return Ok(None),
            }
        };
        Ok(Some(DefaultPartPlan {
            kind,
            selected,
            intrinsic,
            parts,
        }))
    })();
    let plan = result.map_err(|_: crate::value::Reason| {
        native_failure.unwrap_or_else(|| {
            meter
                .exhausted()
                .map_or(RunError::InvalidInputReference { at }, |bound| {
                    RunError::LimitExceeded { bound, at }
                })
        })
    })?;
    if let (Some(plan), Some(prepared)) = (&plan, prepared) {
        if let Some(declaration) = plan.intrinsic {
            prepared.target_catalog().prove_intrinsic(
                declaration,
                prepared.intrinsics(),
                meter,
                at,
            )?;
        }
    }
    Ok(plan)
}

#[cfg(test)]
pub(super) fn classify_default_leaf(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    ty: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultLeafEvidence>, crate::admission::RunError> {
    let Some(plan) =
        default_part_plan(program, shapes, site, ty, prelude, meter, prepared)?
    else {
        return Ok(None);
    };
    Ok(if let DefaultPartKind::Leaf(leaf) = plan.kind {
        Some(DefaultLeafEvidence {
            leaf,
            selected: plan
                .selected
                .as_ref()
                .map(|(member, row)| (*member, row.row)),
            intrinsic: plan.intrinsic,
        })
    } else {
        None
    })
}

pub fn default_output_type(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    site: (usize, usize),
    meanings: &[Type],
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Forest, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    if prepared
        .is_some_and(|prepared| !core::ptr::eq(program, prepared.program()))
    {
        return Err(RunError::InvalidReference { at });
    }
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let actual = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid derived default source".into())
        };
        let body = program.bodies.get(site.0).ok_or_else(invalid)?;
        let metadata = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let Some(crate::mir::Terminator::Call {
            callee:
                crate::mir::Callee::Derived {
                    kind: ir::Derived::Default,
                    ty,
                },
            args,
            ..
        }) = body.blocks.get(site.1).map(|block| &block.terminator)
        else {
            return Err(invalid());
        };
        if !args.is_empty() || !shape.parameters().is_empty() {
            return Err(invalid());
        }
        let tables = program.tables.borrow();
        let actual =
            project_context(ty, body, metadata, meanings, &tables, &work)?;
        if !super::resource::equal_current(&actual.0[0], shape.result(), &work)?
        {
            return Err(invalid());
        }
        Ok(actual)
    })()
    .map_err(|_: crate::value::Reason| {
        meter
            .exhausted()
            .map_or(RunError::InvalidInputReference { at }, |bound| {
                RunError::LimitExceeded { bound, at }
            })
    })?;
    Ok(actual)
}

#[cfg(test)]
pub fn default_leaf_output(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    caller: ((usize, usize), &[Type]),
    shape: &InvocationShape,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultLeafEvidence>, crate::admission::RunError> {
    let (site, meanings) = caller;
    let actual = default_output_type(
        program, shapes, site, meanings, shape, meter, prepared,
    )?;
    classify_default_leaf(
        program,
        shapes,
        site,
        &actual.0[0],
        prelude,
        meter,
        prepared,
    )
}

pub enum DefaultTarget {
    Definition {
        body: usize,
        meanings: Forest,
        invocation: InvocationShape,
    },
    Declared {
        declaration: usize,
        invocation: InvocationShape,
    },
    Global {
        definition: usize,
        context: Option<(usize, Forest)>,
        invocation: InvocationShape,
    },
    Function {
        body: usize,
        meanings: Forest,
        invocation: InvocationShape,
    },
}

pub fn default_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    selected: &(usize, crate::compile::dispatch::Selected),
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultTarget>, crate::admission::RunError> {
    row_target(program, shapes, selected, 0, result, meter)
}

/// The target a selected written row runs with `arity` supplied arguments,
/// as `supplied_target` invokes it.
#[expect(
    clippy::too_many_lines,
    reason = "one match over the selected row's implementation kinds"
)]
pub(super) fn row_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    selected: &(usize, crate::compile::dispatch::Selected),
    arity: usize,
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultTarget>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = super::resource::Work::bounded(Rc::clone(meter));
    let target = (|| {
        let invalid = || {
            crate::value::Reason::Host("invalid selected default target".into())
        };
        let tables = program.tables.borrow();
        let (member, selection) = selected;
        let row = tables
            .dispatch
            .get(*member)
            .and_then(|member| member.rows.get(selection.row))
            .ok_or_else(invalid)?;
        match &row.target {
            ir::Implementation::Definition { index, meanings } => {
                let definition_index = *index;
                let invocation = InvocationShape::row(
                    (*member, selection.row),
                    (row, &selection.bindings),
                    arity,
                    Some(result),
                    true,
                    &tables,
                    &work,
                )?
                .ok_or_else(invalid)?;
                let direct = program.definitions.get(*index).copied().flatten();
                let Some(body) = direct
                    .or_else(|| program.globals.get(*index).copied().flatten())
                else {
                    return Ok(Some(DefaultTarget::Global {
                        definition: definition_index,
                        context: None,
                        invocation,
                    }));
                };
                let definition =
                    program.bodies.get(body).ok_or_else(invalid)?;
                let metadata = shapes
                    .get(body)
                    .and_then(Option::as_ref)
                    .ok_or_else(invalid)?;
                if definition.captures != 0
                    || meanings.len() != definition.hidden.len()
                {
                    return Err(invalid());
                }
                work.allocation(
                    1,
                    work.sum(meanings.len(), metadata.parameters.len())?,
                    meanings.len(),
                )?;
                let mut projected = Forest::default();
                for ty in meanings {
                    projected.0.push(super::resource::substitute_bindings(
                        ty,
                        &selection.bindings,
                        &tables,
                        &work,
                    )?);
                }
                for parameter in &metadata.parameters {
                    work.nodes(1)?;
                    projected.0.push(Type::Parameter(*parameter));
                }
                drop(tables);
                let projected = supplied_context(
                    program,
                    shapes,
                    body,
                    &projected.0,
                    0,
                    &invocation,
                    meter,
                )
                .map_err(|_| invalid())?;
                Ok(Some(if direct.is_none() {
                    DefaultTarget::Global {
                        definition: definition_index,
                        context: Some((body, projected)),
                        invocation,
                    }
                } else if definition.arity == 0 {
                    DefaultTarget::Definition {
                        body,
                        meanings: projected,
                        invocation,
                    }
                } else if arity != 0 && definition.arity != arity {
                    return Ok(None);
                } else {
                    DefaultTarget::Function {
                        body,
                        meanings: projected,
                        invocation,
                    }
                }))
            }
            ir::Implementation::Declared(declaration) => {
                let mut actual = super::resource::materialize(
                    result,
                    &[],
                    &[],
                    &tables,
                    &work,
                    &mut Ok,
                )?;
                let invocation = InvocationShape::selected(
                    row,
                    &selection.bindings,
                    0,
                    actual.0.pop().ok_or_else(invalid)?,
                    &tables,
                    &work,
                )?;
                Ok(Some(DefaultTarget::Declared {
                    declaration: *declaration,
                    invocation,
                }))
            }
            _ => Ok(None),
        }
    })();
    target.map_err(|_: crate::value::Reason| {
        meter.exhausted().map_or_else(
            || RunError::InvalidInputReference {
                at: Locator::default(),
            },
            Into::into,
        )
    })
}

pub fn native_default_output(
    program: &crate::mir::Program,
    site: (usize, usize),
    shape: &InvocationShape,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultLeafEvidence>, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    meter.work(1)?;
    let Some(crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Native(declaration),
        args,
        ..
    }) = program
        .bodies
        .get(site.0)
        .and_then(|body| body.blocks.get(site.1))
        .map(|block| &block.terminator)
    else {
        return Err(RunError::InvalidReference { at });
    };
    if !native_default(program, *declaration, meter)? {
        return Ok(None);
    }
    if !args.is_empty()
        || !shape.parameters().is_empty()
        || !matches!(shape.result(), Type::Meaning {index, arguments}
            if [prelude.vec, prelude.deque].contains(&Some(*index)) && arguments.len() == 1)
    {
        return Err(RunError::IncompatibleIntrinsic {
            declaration: *declaration,
            at,
        });
    }
    // Literal Native calls retain their original catalog correspondence obligation.
    Ok(Some(DefaultLeafEvidence {
        leaf: DefaultLeaf::Sequence,
        selected: None,
        intrinsic: None,
    }))
}
