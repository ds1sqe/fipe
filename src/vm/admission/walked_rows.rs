use super::{
    apply_instantiation, context_witnesses, default_target, extend_parameters,
    ir, project_context, row_target, selected_row_references, DefaultTarget,
    Forest, InvocationShape, PreparedProgram, Rc, RunBound, RunMeter, Type,
};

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
