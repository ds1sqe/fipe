use super::{
    checked_native, hir, native_default, record_field_types, supplied_context,
    Forest, GenerationReferences, PreparedProgram, Rc, ReferenceOrigins,
    References, RunMeter, Space, Type,
};
use crate::value::{structural::DefaultLeaf, typework};
use crate::vm::shape::{project_context, InvocationShape};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DefaultLeafEvidence {
    pub(crate) leaf: DefaultLeaf,
    pub(crate) selected: Option<(usize, usize)>,
    pub(crate) intrinsic: Option<usize>,
}

pub(super) fn selected_row_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    site: (usize, usize),
    selected: (usize, usize),
    target: Option<&crate::admit::producer::Catalog>,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::value::Reason> {
    let work = typework::Work::bounded(Rc::clone(meter));
    work.nodes(3)?;
    let scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admit::Locator {
            body: Some(site.0),
            block: Some(site.1),
            member: Some(selected.0),
            ..crate::admit::Locator::default()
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
        hir::Implementation::Definition { index, meanings } => {
            scan.check(site.0, Space::Definition, *index)?;
            if tables.definitions.get(*index).is_none() {
                return Err(References::invalid());
            }
            for ty in meanings {
                work.proof(1)?;
                scan.ty(site.0, ty, &tables)?;
            }
        }
        hir::Implementation::Declared(index) => {
            scan.check(site.0, Space::Declaration, *index)?;
            if tables.declarations.get(*index).is_none() {
                return Err(References::invalid());
            }
        }
        hir::Implementation::Derived { ty, .. } => {
            scan.ty(site.0, ty, &tables)?;
        }
        hir::Implementation::Field(_) => (),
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
    pub(crate) selected: Option<(usize, crate::mir::dispatch::Selected)>,
    pub(crate) intrinsic: Option<usize>,
    pub(crate) parts: Forest,
}

pub fn default_part_plan(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    site: (usize, usize),
    ty: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultPartPlan>, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
    let at = Locator {
        body: Some(site.0),
        block: Some(site.1),
        ..Locator::default()
    };
    let target = prepared_target(program, prepared, at)?;
    let work = typework::Work::bounded(Rc::clone(meter));
    let mut native_failure = None;
    let result = (|| {
        let tables = program.tables.borrow();
        let mut selected = None;
        let mut intrinsic = None;
        if let Type::Meaning { index, .. } = ty {
            let meaning =
                tables.meanings.get(*index).ok_or_else(invalid_leaf)?;
            let member = super::natives::default_member(&tables, &work)?;
            if let Some((member, selection)) =
                super::defaults::selection(&tables, prelude, member, ty, &work)?
            {
                let row = tables
                    .dispatch
                    .get(member)
                    .and_then(|member| member.rows.get(selection.row))
                    .ok_or_else(invalid_leaf)?;
                selected_row_references(
                    program,
                    shapes,
                    site,
                    (member, selection.row),
                    target,
                    meter,
                )?;
                if !row_type_matches(
                    &row.ty,
                    &selection.bindings,
                    ty,
                    &tables,
                    &work,
                )? {
                    return Err(invalid_leaf());
                }
                let route =
                    super::pending::supplied_route(&row.target, |op| {
                        prelude_intrinsic(
                            program,
                            &tables,
                            op,
                            meter,
                            &mut intrinsic,
                            &mut native_failure,
                        )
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
        let Some((kind, parts)) = structural_part(ty, &tables, prelude, &work)?
        else {
            return Ok(None);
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
    prove_plan_intrinsic(plan.as_ref(), prepared, meter, at)?;
    Ok(plan)
}

/// The catalog a prepared program targets, refused unless the prepared
/// program is `program` with its tables.
fn prepared_target<'a>(
    program: &crate::mir::Program,
    prepared: Option<&'a PreparedProgram>,
    at: crate::admit::Locator,
) -> Result<Option<&'a crate::admit::producer::Catalog>, crate::admit::RunError>
{
    if let Some(prepared) = prepared {
        if !core::ptr::eq(program, prepared.program())
            || !Rc::ptr_eq(&program.tables, &prepared.code.0.catalog.tables)
        {
            return Err(crate::admit::RunError::InvalidReference { at });
        }
    }
    Ok(prepared.map(|prepared| prepared.code.0.catalog.as_ref()))
}

/// A plan's prelude intrinsic is proved against the prepared program's
/// target catalog and intrinsics.
fn prove_plan_intrinsic(
    plan: Option<&DefaultPartPlan>,
    prepared: Option<&PreparedProgram>,
    meter: &Rc<RunMeter>,
    at: crate::admit::Locator,
) -> Result<(), crate::admit::RunError> {
    if let (Some(plan), Some(prepared)) = (plan, prepared) {
        if let Some(declaration) = plan.intrinsic {
            prepared.target_catalog().prove_intrinsic(
                declaration,
                prepared.intrinsics(),
                meter,
                at,
            )?;
        }
    }
    Ok(())
}

fn invalid_leaf() -> crate::value::Reason {
    crate::value::Reason::Host("invalid default leaf source".into())
}

/// Whether a selected written row's declared type, under the selection's
/// bindings, matches the default's type.
fn row_type_matches(
    declared: &Type,
    bindings: &[(usize, Type)],
    ty: &Type,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<bool, crate::value::Reason> {
    let projected =
        typework::materialize(declared, &[], &[], tables, work, &mut Ok)?;
    work.allocation(1, bindings.len(), bindings.len())?;
    let mut bindings = bindings
        .iter()
        .map(|(parameter, ty)| (*parameter, ty))
        .collect();
    super::resource::matches(&projected.0[0], ty, &mut bindings, work)
}

/// Whether a written row's route operation `op` is a prelude intrinsic. A
/// checked native is recorded in `intrinsic`; a refused one in `failure`.
fn prelude_intrinsic(
    program: &crate::mir::Program,
    tables: &hir::Tables,
    op: usize,
    meter: &Rc<RunMeter>,
    intrinsic: &mut Option<usize>,
    failure: &mut Option<crate::admit::RunError>,
) -> Result<bool, crate::value::Reason> {
    let declaration = tables.declarations.get(op).ok_or_else(invalid_leaf)?;
    if Some(declaration.namespace) != tables.prelude_namespace {
        return Ok(false);
    }
    match checked_native(program, op, meter) {
        Ok(_) => {
            *intrinsic = Some(op);
            Ok(true)
        }
        Err(error) => {
            *failure = Some(error);
            Err(invalid_leaf())
        }
    }
}

/// The structural part a type defaults to when no written row decides it:
/// a leaf, or the parts of a tuple, an array or a meaning; `None` for any
/// other type.
fn structural_part(
    ty: &Type,
    tables: &hir::Tables,
    prelude: &crate::value::Prelude,
    work: &typework::Work,
) -> Result<Option<(DefaultPartKind, Forest)>, crate::value::Reason> {
    if let Some(leaf) =
        crate::value::structural::default_leaf(ty, tables, prelude)
    {
        if let DefaultLeaf::Record {
            meaning,
            constructor,
        } = leaf
        {
            record_leaf(ty, meaning, constructor, tables, work)?;
        }
        return Ok(Some((DefaultPartKind::Leaf(leaf), Forest::default())));
    }
    work.nodes(1)?;
    match ty {
        Type::Tuple(parts) => Ok(Some((
            DefaultPartKind::Tuple,
            super::defaults::parts(parts.iter(), &[], &[], tables, work)?,
        ))),
        Type::Array { element, length } => {
            array_part(element, length, tables, work)
        }
        Type::Meaning { index, arguments } => {
            record_part(*index, arguments, tables, work)
        }
        _ => Ok(None),
    }
}

/// A record leaf must name `ty`'s own meaning, and its fields must project.
fn record_leaf(
    ty: &Type,
    meaning: usize,
    constructor: usize,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<(), crate::value::Reason> {
    let Type::Meaning { index, arguments } = ty else {
        return Err(invalid_leaf());
    };
    if *index != meaning {
        return Err(invalid_leaf());
    }
    let _fields =
        record_field_types(tables, meaning, arguments, constructor, 0, work)?;
    Ok(())
}

/// An array of a known length defaults element by element; a length not
/// yet a number is pending.
fn array_part(
    element: &Type,
    length: &Type,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<Option<(DefaultPartKind, Forest)>, crate::value::Reason> {
    let Type::Number(number) = length else {
        return Ok(Some((DefaultPartKind::Pending, Forest::default())));
    };
    work.proof(
        u64::try_from(number.bit_length().div_ceil(64))
            .map_err(|_| work.overflow())?,
    )?;
    let length =
        super::defaults::array_length(length).ok_or_else(invalid_leaf)?;
    Ok(Some((
        DefaultPartKind::Array(length),
        super::defaults::parts(
            core::iter::once(element),
            &[],
            &[],
            tables,
            work,
        )?,
    )))
}

/// A meaning with one constructor defaults field by field; any other
/// meaning is pending.
fn record_part(
    index: usize,
    arguments: &[Type],
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<Option<(DefaultPartKind, Forest)>, crate::value::Reason> {
    let meaning = tables.meanings.get(index).ok_or_else(invalid_leaf)?;
    let [constructor] = meaning.constructors.as_slice() else {
        return Ok(Some((DefaultPartKind::Pending, Forest::default())));
    };
    Ok(Some((
        DefaultPartKind::Record {
            meaning: index,
            constructor: 0,
        },
        super::defaults::parts(
            constructor.fields.iter().map(|field| &field.ty),
            &meaning.parameters,
            arguments,
            tables,
            work,
        )?,
    )))
}

#[cfg(test)]
pub(super) fn classify_default_leaf(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    site: (usize, usize),
    ty: &Type,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultLeafEvidence>, crate::admit::RunError> {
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
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    site: (usize, usize),
    meanings: &[Type],
    shape: &InvocationShape,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Forest, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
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
    let work = typework::Work::bounded(Rc::clone(meter));
    let actual = (|| {
        let invalid = || {
            crate::value::Reason::Defect(
                "invalid derived default source".into(),
            )
        };
        let body = program.bodies.get(site.0).ok_or_else(invalid)?;
        let metadata = shapes
            .get(site.0)
            .and_then(Option::as_ref)
            .ok_or_else(invalid)?;
        let Some(crate::mir::Terminator::Call {
            callee:
                crate::mir::Callee::Derived {
                    kind: hir::Derived::Default,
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
        if !typework::equal_current(&actual.0[0], shape.result(), &work)? {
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
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    caller: ((usize, usize), &[Type]),
    shape: &InvocationShape,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
    prepared: Option<&PreparedProgram>,
) -> Result<Option<DefaultLeafEvidence>, crate::admit::RunError> {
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
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    selected: &(usize, crate::mir::dispatch::Selected),
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultTarget>, crate::admit::RunError> {
    row_target(program, shapes, selected, 0, result, meter)
}

/// The target a selected written row runs with `arity` supplied arguments,
/// as `supplied_target` invokes it.
pub(super) fn row_target(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    selected: &(usize, crate::mir::dispatch::Selected),
    arity: usize,
    result: &Type,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultTarget>, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
    let work = typework::Work::bounded(Rc::clone(meter));
    let target = (|| {
        let tables = program.tables.borrow();
        let (member, selection) = selected;
        let row = tables
            .dispatch
            .get(*member)
            .and_then(|member| member.rows.get(selection.row))
            .ok_or_else(invalid_target)?;
        match &row.target {
            hir::Implementation::Definition { index, meanings } => {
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
                .ok_or_else(invalid_target)?;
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
                    program.bodies.get(body).ok_or_else(invalid_target)?;
                let metadata = shapes
                    .get(body)
                    .and_then(Option::as_ref)
                    .ok_or_else(invalid_target)?;
                if definition.captures != 0
                    || meanings.len() != definition.hidden.len()
                {
                    return Err(invalid_target());
                }
                let projected = row_meanings(
                    meanings,
                    &selection.bindings,
                    &metadata.parameters,
                    &tables,
                    &work,
                )?;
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
                .map_err(|_| invalid_target())?;
                Ok(body_target(
                    definition_index,
                    direct.is_none(),
                    body,
                    definition.arity,
                    arity,
                    projected,
                    invocation,
                ))
            }
            hir::Implementation::Declared(declaration) => declared_target(
                *declaration,
                row,
                selection,
                result,
                &tables,
                &work,
            )
            .map(Some),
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

fn invalid_target() -> crate::value::Reason {
    crate::value::Reason::Host("invalid selected default target".into())
}

/// The context a definition body runs with for a selected row: the row's
/// hidden meanings under the selection's bindings, then the body's own
/// parameters, still symbolic.
fn row_meanings(
    meanings: &[Type],
    bindings: &[(usize, Type)],
    parameters: &[usize],
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<Forest, crate::value::Reason> {
    work.allocation(
        1,
        work.sum(meanings.len(), parameters.len())?,
        meanings.len(),
    )?;
    let mut projected = Forest::default();
    for ty in meanings {
        projected
            .0
            .push(typework::substitute_bindings(ty, bindings, tables, work)?);
    }
    for parameter in parameters {
        work.nodes(1)?;
        projected.0.push(Type::Parameter(*parameter));
    }
    Ok(projected)
}

/// The target a selected definition's body is: the initializer of a lazy
/// global, a definition taking no arguments, or a function. `None` when a
/// nonzero `arity` is supplied and the function takes another number.
fn body_target(
    definition: usize,
    lazy: bool,
    body: usize,
    body_arity: usize,
    arity: usize,
    meanings: Forest,
    call_shape: InvocationShape,
) -> Option<DefaultTarget> {
    Some(if lazy {
        DefaultTarget::Global {
            definition,
            context: Some((body, meanings)),
            invocation: call_shape,
        }
    } else if body_arity == 0 {
        DefaultTarget::Definition {
            body,
            meanings,
            invocation: call_shape,
        }
    } else if arity != 0 && body_arity != arity {
        return None;
    } else {
        DefaultTarget::Function {
            body,
            meanings,
            invocation: call_shape,
        }
    })
}

/// A declared row runs its declaration, with a call shape for `result`.
fn declared_target(
    declaration: usize,
    row: &hir::DispatchRow,
    selection: &crate::mir::dispatch::Selected,
    result: &Type,
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<DefaultTarget, crate::value::Reason> {
    let mut actual =
        typework::materialize(result, &[], &[], tables, work, &mut Ok)?;
    let invocation = InvocationShape::selected(
        row,
        &selection.bindings,
        0,
        actual.0.pop().ok_or_else(invalid_target)?,
        tables,
        work,
    )?;
    Ok(DefaultTarget::Declared {
        declaration,
        invocation,
    })
}

pub fn native_default_output(
    program: &crate::mir::Program,
    site: (usize, usize),
    shape: &InvocationShape,
    prelude: &crate::value::Prelude,
    meter: &Rc<RunMeter>,
) -> Result<Option<DefaultLeafEvidence>, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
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
