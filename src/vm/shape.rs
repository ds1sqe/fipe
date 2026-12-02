use crate::{
    hir::{self, owned::Forest, Type},
    value::typework,
};
use alloc::rc::Rc;

/// One actual invocation owns its parameter, result and hidden witness syntax.
/// Parameters precede the result; remaining roots are the selected witnesses.
#[derive(Debug)]
pub struct InvocationShape {
    pub(crate) types: Forest,
    pub(crate) arity: usize,
    pub(crate) instantiation: Option<hir::Instantiation>,
}
impl InvocationShape {
    pub(crate) fn result_only(result: Type) -> Self {
        Self {
            types: Forest(alloc::vec![result]),
            arity: 0,
            instantiation: None,
        }
    }
    pub(crate) fn parameters(&self) -> &[Type] {
        &self.types.0[..self.arity]
    }
    pub(crate) fn result(&self) -> &Type {
        &self.types.0[self.arity]
    }
    pub(crate) fn witnesses(&self) -> &[Type] {
        &self.types.0[self.arity + 1..]
    }
    pub(crate) fn selected(
        row: &hir::DispatchRow,
        bindings: &[(usize, Type)],
        arity: usize,
        result: Type,
        tables: &hir::Tables,
        work: &typework::Work,
    ) -> Result<Self, crate::value::Reason> {
        use crate::value::Reason;
        work.nodes(1)?;
        let mut types = Forest::default();
        let mut callable = &row.ty;
        for _ in 0..arity {
            work.pay(1)?;
            let Type::Function { parameter, result } = callable else {
                return Err(Reason::Host(
                    "invalid supplied member arity".into(),
                ));
            };
            work.edges(1)?;
            types.0.push(typework::substitute_bindings(
                parameter, bindings, tables, work,
            )?);
            callable = result;
        }
        work.edges(1)?;
        types.0.push(result);
        work.edges(bindings.len())?;
        for (_, ty) in bindings {
            let mut copied =
                typework::materialize(ty, &[], &[], tables, work, &mut Ok)?;
            types.0.append(&mut copied.0);
        }
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }
}

impl super::Machine {
    /// Read the compiler's actual formal places at the paused call terminator.
    pub(super) fn invocation_shape(
        &self,
        program: &crate::mir::Program,
    ) -> Result<Option<InvocationShape>, crate::value::Reason> {
        if self.admission_shapes.is_empty() {
            return Ok(None);
        }
        let work = self.resource_work().independent();
        let shape = (|| {
            let frame = self
                .frames
                .iter()
                .rev()
                .find_map(|frame| match frame {
                    super::Frame::Body(frame) => Some(frame),
                    super::Frame::Native(_) => None,
                })
                .expect("caller's body");
            let metadata = self
                .admission_shapes
                .get(frame.body)
                .and_then(Option::as_ref)
                .ok_or_else(|| {
                    crate::value::Reason::Host(
                        "missing invocation creation shape".into(),
                    )
                })?;
            invocation_context(
                program,
                (frame.body, frame.block),
                metadata,
                &work,
                &mut |ty| project_frame(self, frame, program, ty, &work),
            )
            .map(Some)
        })();
        shape
    }
}

impl InvocationShape {
    pub(crate) fn callable(
        &self,
        work: &typework::Work,
        tables: &hir::Tables,
    ) -> Result<Forest, crate::value::Reason> {
        let mut callable = typework::materialize(
            self.result(),
            &[],
            &[],
            tables,
            work,
            &mut Ok,
        )?;
        for parameter in self.parameters().iter().rev() {
            work.allocation(1, 2, 2)?;
            let mut parameter = typework::materialize(
                parameter,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            let result = callable.0.pop().expect("one result");
            callable.0.push(Type::Function {
                parameter: alloc::boxed::Box::new(
                    parameter.0.pop().expect("one parameter"),
                ),
                result: alloc::boxed::Box::new(result),
            });
        }
        Ok(callable)
    }
}

impl InvocationShape {
    pub(crate) fn from_callable(
        callable: &Type,
        arity: usize,
        tables: &hir::Tables,
        work: &typework::Work,
    ) -> Result<Self, crate::value::Reason> {
        let mut callable = callable;
        let mut types = Forest::default();
        work.allocation(1, work.sum(arity, 1)?, arity)?;
        for _ in 0..arity {
            let Type::Function { parameter, result } = callable else {
                return Err(crate::value::Reason::Host(
                    "invalid checked callback arity".into(),
                ));
            };
            let mut parameter = typework::materialize(
                parameter,
                &[],
                &[],
                tables,
                work,
                &mut Ok,
            )?;
            types.0.append(&mut parameter.0);
            callable = result;
        }
        let mut result =
            typework::materialize(callable, &[], &[], tables, work, &mut Ok)?;
        types.0.append(&mut result.0);
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }

    pub(crate) fn remainder(
        &self,
        applied: usize,
        tables: &hir::Tables,
        work: &typework::Work,
    ) -> Result<Self, crate::value::Reason> {
        if applied > self.arity {
            return Err(crate::value::Reason::Host(
                "invalid checked applied arity".into(),
            ));
        }
        let arity = self.arity - applied;
        work.allocation(1, work.sum(arity, 1)?, arity)?;
        let mut types = Forest::default();
        for ty in self.parameters()[applied..]
            .iter()
            .chain(core::iter::once(self.result()))
        {
            let mut copied =
                typework::materialize(ty, &[], &[], tables, work, &mut Ok)?;
            types.0.append(&mut copied.0);
        }
        Ok(Self {
            types,
            arity,
            instantiation: None,
        })
    }
}

impl InvocationShape {
    pub(crate) fn row(
        location: (usize, usize),
        selected: (&hir::DispatchRow, &[(usize, Type)]),
        arity: usize,
        result: Option<&Type>,
        checked: bool,
        tables: &hir::Tables,
        work: &typework::Work,
    ) -> Result<Option<Self>, crate::value::Reason> {
        let (row, bindings) = selected;
        if !checked {
            return Ok(None);
        }
        let work = work.independent();
        let actual = tables
            .dispatch
            .get(location.0)
            .and_then(|dispatch| dispatch.rows.get(location.1))
            .ok_or_else(|| {
                crate::value::Reason::Host(
                    "invalid selected row locator".into(),
                )
            })?;
        if !core::ptr::eq(actual, row) {
            return Err(crate::value::Reason::Host(
                "mismatched selected row locator".into(),
            ));
        }
        let prototype;
        let row = if matches!(row.target, hir::Implementation::Field(_)) {
            prototype = field_prototype(row, &work)?;
            &prototype
        } else {
            row
        };
        let mut selected = &row.ty;
        for _ in 0..arity {
            work.proof(1)?;
            let Type::Function { result, .. } = selected else {
                return Err(crate::value::Reason::Host(
                    "invalid selected callable arity".into(),
                ));
            };
            selected = result;
        }
        let mut result = if let Some(result) = result {
            typework::materialize(result, &[], &[], tables, &work, &mut Ok)?
        } else {
            Forest(alloc::vec![typework::substitute_bindings(
                selected, bindings, tables, &work
            )?])
        };
        let mut shape = Self::selected(
            row,
            bindings,
            arity,
            result.0.pop().expect("selected result"),
            tables,
            &work,
        )?;
        work.proof(
            u64::try_from(tables.instantiations.len())
                .map_err(|_| work.overflow())?
                .saturating_add(1),
        )?;
        if let Some(record) = tables
            .instantiations
            .iter()
            .find(|record| record.row == Some(location))
        {
            let parameters = instantiation_parameters(tables, record, &work)?;
            work.allocation(
                2,
                work.sum(parameters.len(), record.bindings.arguments.0.len())?,
                parameters.len(),
            )?;
            let mut projected = hir::InstantiationBindings {
                parameters: parameters.to_vec(),
                arguments: Forest::default(),
            };
            for ty in &record.bindings.arguments.0 {
                projected.arguments.0.push(typework::substitute_bindings(
                    ty, bindings, tables, &work,
                )?);
            }
            shape.instantiation = Some(hir::Instantiation {
                node: record.node,
                target: record.target,
                row: record.row,
                bindings: Rc::new(projected),
            });
        }
        Ok(Some(shape))
    }
}

/// A field row's `ty` is the projected field value; its call also supplies
/// the receiver, at `receiver_spot`. The row with that callable prototype.
fn field_prototype(
    row: &hir::DispatchRow,
    work: &typework::Work,
) -> Result<hir::DispatchRow, crate::value::Reason> {
    let spot = row.receiver_spot.unwrap_or(0);
    let mut peeled = alloc::vec::Vec::new();
    let mut rest = &row.ty;
    for _ in 0..spot {
        work.proof(1)?;
        let Type::Function { parameter, result } = rest else {
            return Err(crate::value::Reason::Host(
                "invalid field receiver spot".into(),
            ));
        };
        peeled.push(parameter);
        rest = result;
    }
    work.allocation(1, work.sum(spot, 1)?, spot)?;
    let mut ty = Type::Function {
        parameter: alloc::boxed::Box::new(row.receiver.clone()),
        result: alloc::boxed::Box::new(rest.clone()),
    };
    for parameter in peeled.into_iter().rev() {
        ty = Type::Function {
            parameter: parameter.clone(),
            result: alloc::boxed::Box::new(ty),
        };
    }
    Ok(hir::DispatchRow { ty, ..row.clone() })
}

impl InvocationShape {
    pub(super) fn without_parameter(
        mut self,
        index: usize,
        work: &typework::Work,
    ) -> Result<Self, crate::value::Reason> {
        if index >= self.arity {
            return Err(crate::value::Reason::Host(
                "invalid checked receiver position".into(),
            ));
        }
        work.proof(
            u64::try_from(self.types.0.len()).map_err(|_| work.overflow())?,
        )?;
        let removed = self.types.0.remove(index);
        drop(Forest(alloc::vec![removed]));
        self.arity -= 1;
        Ok(self)
    }
}

fn project_instantiation(
    machine: &super::Machine,
    frame: &super::BodyFrame,
    program: &crate::mir::Program,
    record: &hir::Instantiation,
    work: &typework::Work,
) -> Result<hir::Instantiation, crate::value::Reason> {
    let work = work.independent();
    project_record(record, &program.tables.borrow(), &work, &mut |ty| {
        project_frame(machine, frame, program, ty, &work)
    })
}

impl super::Machine {
    pub(super) fn closure_instantiation(
        &self,
        program: &crate::mir::Program,
    ) -> Result<Option<hir::Instantiation>, crate::value::Reason> {
        if self.admission_shapes.is_empty() {
            return Ok(None);
        }
        let Some(super::Frame::Body(frame)) = self.frames.last() else {
            return Err(crate::value::Reason::Host(
                "missing checked closure creator".into(),
            ));
        };
        let shape = self
            .admission_shapes
            .get(frame.body)
            .and_then(Option::as_ref)
            .ok_or_else(|| {
                crate::value::Reason::Host(
                    "missing checked closure shape".into(),
                )
            })?;
        let work = self.resource_work().independent();
        work.proof(
            u64::try_from(shape.creations.len())
                .map_err(|_| work.overflow())?
                .saturating_add(1),
        )?;
        shape
            .creations
            .iter()
            .find(|(position, _)| *position == (frame.block, frame.statement))
            .map(|(_, record)| {
                project_instantiation(self, frame, program, record, &work)
            })
            .transpose()
    }
}

/// The selected operation: its index, its witness types and its contract row.
type CallUse<'a> = (usize, &'a [(usize, Type)], Option<(usize, usize)>);

/// Preserve the original operation priority for both witness projection and
/// source-contract selection at the same physical invocation site.
pub fn selected_call_use<'a>(
    requirements: &'a crate::capture::Requirements,
    site: (usize, usize),
    work: &typework::Work,
) -> Result<Option<CallUse<'a>>, crate::value::Reason> {
    let operations = requirements.body_operations(site.0).unwrap_or(&[]);
    for priority in 0..3 {
        for operation in operations {
            work.pay(1)?;
            let bindings = match &operation.operation {
                crate::capture::Operation::Call { block }
                    if priority == 0 && *block == site.1 =>
                {
                    Some(&[][..])
                }
                crate::capture::Operation::SelectedRow {
                    block,
                    bindings,
                    ..
                } if priority == 1 && *block == site.1 => {
                    Some(bindings.as_slice())
                }
                crate::capture::Operation::ReceiverAdapter { .. }
                    if priority == 2 =>
                {
                    Some(&[][..])
                }
                _ => None,
            };
            if let Some(bindings) = bindings {
                let adapter = match operation.operation {
                    crate::capture::Operation::ReceiverAdapter {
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

pub fn invocation_context(
    program: &crate::mir::Program,
    site: (usize, usize),
    metadata: &crate::compile::admission::BodyShape,
    work: &typework::Work,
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
    work: &typework::Work,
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
            if let crate::hir::Implementation::Declared(declaration) =
                row.target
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
            let bound = Forest(alloc::vec![typework::substitute_bindings(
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

/// Canonicalize only positions whose original type establishes number kind.
/// Standalone witnesses and contextual alternatives keep their original role.
pub fn normalize_projected(
    types: &mut Forest,
    tables: &hir::Tables,
    work: &typework::Work,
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
    work: &typework::Work,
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

pub fn project_context(
    ty: &Type,
    body: &crate::mir::Body,
    shape: &crate::compile::admission::BodyShape,
    meanings: &[Type],
    tables: &hir::Tables,
    work: &typework::Work,
) -> Result<Forest, crate::value::Reason> {
    use crate::value::Reason;
    if shape.source_node != body.node
        || meanings.len()
            != work.sum(body.hidden.len(), shape.parameters.len())?
    {
        return Err(Reason::Host("invalid checked witness layout".into()));
    }
    let prefix = typework::materialize(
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
        typework::materialize(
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

fn instantiation_parameters<'a>(
    tables: &'a hir::Tables,
    record: &hir::Instantiation,
    work: &typework::Work,
) -> Result<&'a [usize], crate::value::Reason> {
    use crate::value::Reason;
    let node = tables
        .nodes
        .get(record.node)
        .ok_or_else(|| Reason::Host("invalid instantiation node".into()))?;
    let parameters = match (record.target, &node.kind) {
        (
            hir::InstantiationTarget::Definition(index),
            hir::Kind::Definition { index: actual, .. },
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
            hir::InstantiationTarget::Slot(slot),
            hir::Kind::Local { slot: actual, .. }
            | hir::Kind::Capture { slot: actual, .. },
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
        if !matches!((record.target,target),(hir::InstantiationTarget::Definition(index),hir::Implementation::Definition {index:actual,..}) if index==*actual)
        {
            return Err(Reason::Host(
                "mismatched instantiation row target".into(),
            ));
        }
    }
    Ok(parameters)
}

pub fn project_record(
    record: &hir::Instantiation,
    tables: &hir::Tables,
    work: &typework::Work,
    project: &mut impl FnMut(&Type) -> Result<Forest, crate::value::Reason>,
) -> Result<hir::Instantiation, crate::value::Reason> {
    let parameters = instantiation_parameters(tables, record, work)?;
    work.allocation(
        2,
        work.sum(parameters.len(), record.bindings.arguments.0.len())?,
        parameters.len(),
    )?;
    let mut bindings = hir::InstantiationBindings {
        parameters: parameters.to_vec(),
        arguments: Forest::default(),
    };
    for argument in &record.bindings.arguments.0 {
        let mut argument = project(argument)?;
        bindings.arguments.0.append(&mut argument.0);
    }
    Ok(hir::Instantiation {
        node: record.node,
        target: record.target,
        row: record.row,
        bindings: Rc::new(bindings),
    })
}

/// Project the checked suffix separately, leaving ordinary witness fuel unchanged.
pub(super) fn project_frame(
    machine: &super::Machine,
    frame: &super::BodyFrame,
    program: &crate::mir::Program,
    ty: &Type,
    work: &typework::Work,
) -> Result<Forest, crate::value::Reason> {
    use crate::value::Reason;
    let independent = work.independent();
    let work = &independent;
    let body = program
        .bodies
        .get(frame.body)
        .ok_or_else(|| Reason::Host("invalid checked body".into()))?;
    let shape = machine
        .admission_shapes
        .get(frame.body)
        .and_then(Option::as_ref)
        .ok_or_else(|| Reason::Host("missing checked body shape".into()))?;
    project_context(
        ty,
        body,
        shape,
        &frame.meanings,
        &program.tables.borrow(),
        work,
    )
}
