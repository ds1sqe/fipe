//! Private creation-site metadata, produced alongside the original compiler MIR.
use super::{builder::Builder, Capture, Lowering};
use crate::codec::codec_struct;
use crate::meter::{RunBound, RunMeter};
use crate::value::typework;
use crate::{hir, hir::owned::Forest, mir};
use alloc::{boxed::Box, rc::Rc, vec::Vec};

pub(super) fn charge(
    meter: Option<&Rc<RunMeter>>,
    nodes: usize,
    edges: usize,
    work: u64,
) -> Result<(), RunBound> {
    if let Some(meter) = meter {
        meter.reserve(crate::meter::Charges {
            nodes,
            edges,
            work,
            members: 0,
        })?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub(super) enum CaptureSource {
    Slot(usize),
    Node(usize),
}

/// Roles supplement a hidden witness's type; a length is not an arbitrary meaning.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HiddenRole {
    pub(crate) length: bool,
    pub(crate) receiver: bool,
    pub(crate) callable: bool,
}

codec_struct!(HiddenRole {
    length,
    receiver,
    callable
});

pub struct CallShape {
    pub(crate) block: usize,
    pub(crate) parameters: Forest,
    pub(crate) instantiation: Option<hir::Instantiation>,
}
impl core::fmt::Debug for CallShape {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CallShape")
            .field("block", &self.block)
            .field("parameters", &self.parameters)
            .field("instantiation", &self.instantiation)
            .finish()
    }
}

/// Types use the original hidden parameters, before any particular invocation.
/// Keeping syntax in Forest also makes failed preparation destroy it iteratively.
#[derive(Debug)]
pub struct BodyShape {
    pub(crate) source_node: usize,
    pub(crate) owner: Option<hir::InstantiationTarget>,
    /// Checked evidence only; these never select stored versus generic evaluation.
    pub(crate) parameters: Vec<usize>,
    /// Leading suffix binders come from captured places, before own open binders.
    pub(crate) creator: usize,
    pub(crate) captures: Forest,
    pub(crate) callable: Forest,
    pub(crate) roles: Vec<HiddenRole>,
    pub(crate) calls: Vec<CallShape>,
    pub(crate) creations: Vec<((usize, usize), hir::Instantiation)>,
}

fn source_owner(
    tables: &hir::Tables,
    node: usize,
    meter: &RunMeter,
) -> Result<Option<hir::InstantiationTarget>, RunBound> {
    let root = |mut node: usize| -> Result<usize, RunBound> {
        loop {
            meter.work(1)?;
            match &tables.nodes[node].kind {
                hir::Kind::Block(parts) if parts.len() == 1 => node = parts[0],
                _ => return Ok(node),
            }
        }
    };
    // An empty main (a line of declarations only) names node 0, which an
    // empty first line does not have; it has no source owner.
    let Some(source) = tables.nodes.get(node) else {
        return Ok(None);
    };
    match &source.kind {
        hir::Kind::Definition { index, .. } => {
            return Ok(Some(hir::InstantiationTarget::Definition(*index)))
        }
        hir::Kind::Local { slot, .. } | hir::Kind::Capture { slot, .. } => {
            return Ok(Some(hir::InstantiationTarget::Slot(*slot)))
        }
        _ => (),
    }
    for (index, definition) in tables.definitions.iter().enumerate() {
        meter.work(1)?;
        if root(definition.body)? == node {
            return Ok(Some(hir::InstantiationTarget::Definition(index)));
        }
    }
    for binding in &tables.nodes {
        meter.work(1)?;
        if let hir::Kind::Bind { pattern, value } = &binding.kind {
            if let hir::PatternKind::Slot(slot) = pattern.kind {
                if root(*value)? == node {
                    return Ok(Some(hir::InstantiationTarget::Slot(slot)));
                }
            }
        }
    }
    Ok(None)
}

impl BodyShape {
    #[allow(
        clippy::too_many_lines,
        reason = "one metered capture of a body's ordered parts"
    )]
    pub(super) fn capture(
        builder: &Builder<'_, '_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunBound> {
        meter.nodes(1)?;
        meter.edges(builder.captures)?;
        meter.edges(builder.hidden.len())?;
        let mut captures = Forest::default();
        if builder.capture_sources.is_empty() {
            for slot in &builder.captured {
                let mut copied = typework::copy_type(
                    &builder.tables().slots[*slot].ty,
                    meter,
                )?;
                captures.0.append(&mut copied.0);
            }
        } else {
            for source in &builder.capture_sources {
                let ty = match source {
                    CaptureSource::Slot(slot) => {
                        &builder.tables().slots[*slot].ty
                    }
                    CaptureSource::Node(node) => {
                        &builder.tables().nodes[*node].ty
                    }
                };
                let mut copied = typework::copy_type(ty, meter)?;
                captures.0.append(&mut copied.0);
            }
        }
        assert_eq!(builder.captures, captures.0.len());
        let mut callable = typework::copy_type(&builder.locals[0].ty, meter)?;
        for parameter in builder.locals[1..=builder.arity].iter().rev() {
            meter.nodes(1)?;
            meter.edges(2)?;
            let mut copied = typework::copy_type(&parameter.ty, meter)?;
            let result = callable.0.pop().expect("one callable result");
            callable.0.push(hir::Type::Function {
                parameter: Box::new(
                    copied.0.pop().expect("one callable parameter"),
                ),
                result: Box::new(result),
            });
        }
        let tables = builder.tables();
        let owner = source_owner(tables, builder.node, meter)?;
        let own = match owner {
            Some(hir::InstantiationTarget::Definition(index)) => {
                tables.definitions[index].parameters.as_slice()
            }
            Some(hir::InstantiationTarget::Slot(slot)) => {
                tables.slots[slot].parameters.as_slice()
            }
            None => match tables.nodes.get(builder.node).map(|n| &n.kind) {
                Some(hir::Kind::Function { parameters, .. }) => {
                    parameters.as_slice()
                }
                _ => &[],
            },
        };
        let mut parameters = Vec::new();
        for ty in captures
            .0
            .iter()
            .chain(&callable.0)
            .chain(builder.locals.iter().map(|local| &local.ty))
        {
            for parameter in super::thunks::type_parameters(ty, Some(meter))? {
                meter.work(
                    u64::try_from(builder.hidden.len()).unwrap_or(u64::MAX),
                )?;
                meter.work(
                    u64::try_from(parameters.len()).unwrap_or(u64::MAX),
                )?;
                if !builder.hidden.contains(&parameter)
                    && !parameters.contains(&parameter)
                {
                    meter.edges(1)?;
                    parameters.push(parameter);
                }
            }
        }
        let mut creator = 0;
        for index in 0..parameters.len() {
            meter.work(u64::try_from(own.len()).unwrap_or(u64::MAX))?;
            if !own.contains(&parameters[index]) {
                meter.work(
                    u64::try_from(index - creator + 1).unwrap_or(u64::MAX),
                )?;
                parameters[creator..=index].rotate_right(1);
                creator += 1;
            }
        }
        Ok(Self {
            source_node: builder.node,
            owner,
            parameters,
            creator,
            calls: Vec::new(),
            creations: builder.creation_instantiations(meter)?,
            captures,
            callable,
            roles: alloc::vec![HiddenRole::default(); builder.hidden.len()],
        })
    }

    fn complete(
        &mut self,
        body: &mir::Body,
        context: Option<&mir::ReceiverContext>,
    ) {
        for block in &body.blocks {
            for statement in &block.statements {
                if let mir::Statement::Assign(
                    _,
                    mir::Rvalue::Repeat {
                        length: mir::Length::Hidden(position),
                        ..
                    },
                ) = statement
                {
                    self.roles[*position].length = true;
                }
            }
        }
        if let Some(context) = context {
            self.roles[context.receiver_meaning].receiver = true;
            if let Some(result) = &context.protocol_result {
                self.roles[result.meaning].callable = true;
            }
        }
    }
}

pub struct Compiled {
    pub(crate) program: mir::Program,
    pub(crate) shapes: Vec<Rc<BodyShape>>,
}
pub fn drain_program(program: &mut mir::Program) {
    drain_bodies(&mut program.bodies);
    drop(crate::value::resource::Values(core::mem::take(
        &mut program.constants,
    )));
}

/// Called only inside the source-owning admission producer, before Unit escapes.
pub fn compile(
    unit: &hir::Unit,
    meter: Rc<RunMeter>,
    capture: Capture,
) -> Result<Compiled, RunBound> {
    let tables = unit.tables();
    let mut lowering = Lowering::new(
        &tables,
        super::stored(&tables, false, Some(&meter))?,
        Some(meter),
    )?;
    let main = lowering.main(&unit.main)?;
    lowering.deliver_written(
        unit.written_members.as_deref().map_or(&[], Vec::as_slice),
    )?;
    let inits = (0..tables.modules.len())
        .map(|module| {
            lowering
                .lines(&tables.modules[module].lines)
                .map(|body| (module, body))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let program =
        lowering.program(unit, inits, main, unit.input, Some(capture))?;
    finish(program, &mut lowering)
}

pub(super) fn finish(
    mut program: mir::Program,
    lowering: &mut Lowering<'_>,
) -> Result<Compiled, RunBound> {
    let shapes = (|| -> Result<_, RunBound> {
        let mut shapes = Vec::new();
        if let Some(recorded) = lowering.admission_shapes.take() {
            let meter = lowering
                .admission_meter
                .as_ref()
                .expect("checked collector meter");
            meter.edges(recorded.len())?;
            for (index, shape) in recorded.into_iter().enumerate() {
                meter.nodes(1)?;
                let body = &program.bodies[index];
                meter.work(
                    u64::try_from(body.blocks.len()).unwrap_or(u64::MAX),
                )?;
                for block in &body.blocks {
                    meter.work(
                        u64::try_from(block.statements.len())
                            .unwrap_or(u64::MAX),
                    )?;
                }
                let mut shape = shape.expect("every reserved body completed");
                shape.complete(body, program.receiver_contexts[index].as_ref());
                shapes.push(Rc::new(shape));
            }
        }
        Ok(shapes)
    })();
    match shapes {
        Ok(shapes) => Ok(Compiled { program, shapes }),
        Err(bound) => {
            drain_program(&mut program);
            Err(bound)
        }
    }
}

pub enum EvaluationError {
    Unavailable(super::Unavailable),
    Limit(RunBound),
}
impl From<RunBound> for EvaluationError {
    fn from(bound: RunBound) -> Self {
        Self::Limit(bound)
    }
}
pub fn evaluation(
    unit: &hir::Unit,
    node: usize,
    contexts: &[usize],
    meter: Rc<RunMeter>,
    capture: Capture,
) -> Result<Compiled, EvaluationError> {
    super::lower_evaluation(unit, node, contexts, Some(meter), capture)
}

#[cfg(test)]
#[path = "admission_tests.rs"]
mod tests;

impl super::builder::Builder<'_, '_> {
    /// Retain the source-typed formal places before MIR operands erase them.
    pub(super) fn record_actual_call(
        &mut self,
        callee: &mir::Callee,
        args: &[mir::Operand],
        source: Option<usize>,
    ) -> super::Lowered<()> {
        let Some(meter) = self.lowering.admission_meter.as_ref().map(Rc::clone)
        else {
            return Ok(());
        };
        meter.work(
            u64::try_from(self.call_parameters.len()).unwrap_or(u64::MAX),
        )?;
        if self
            .call_parameters
            .iter()
            .any(|call| call.block == self.current)
        {
            return Ok(());
        }
        // A derived walk has no source callable; each spot it takes is a
        // value of its walked type. A constant spot (a unit pattern's `()`)
        // takes that type, a local spot its own.
        let parameters = if let mir::Callee::Derived { ty, .. } = callee {
            meter.nodes(1)?;
            meter.edges(args.len())?;
            let mut parameters = Forest::default();
            for operand in args {
                let mut copied = match operand {
                    mir::Operand::Local(_) | mir::Operand::Capture(_) => self
                        .copy_call_parameters(
                        core::slice::from_ref(operand),
                        None,
                        &meter,
                    )?,
                    mir::Operand::Global(_)
                    | mir::Operand::Const(_)
                    | mir::Operand::Hidden(_) => {
                        typework::copy_type(ty, &meter)?
                    }
                };
                parameters.0.append(&mut copied.0);
            }
            parameters
        } else {
            let prototype = source.map(|node| &self.tables().nodes[node].ty);
            self.copy_call_parameters(args, prototype, &meter)?
        };
        self.record_call_parameters(parameters, source, &meter)
    }

    pub(super) fn copy_call_parameters(
        &self,
        args: &[mir::Operand],
        mut prototype: Option<&hir::Type>,
        meter: &Rc<RunMeter>,
    ) -> super::Lowered<Forest> {
        Ok({
            meter.nodes(1)?;
            meter.edges(args.len().checked_add(1).ok_or(RunBound::Edges)?)?;
            let mut parameters = Forest::default();
            for operand in args {
                let ty = prototype.map_or_else(|| match operand {
                        mir::Operand::Local(local) => &self.locals[*local].ty,
                        mir::Operand::Capture(index) => {
                            if self.capture_sources.is_empty() { &self.tables().slots[self.captured[*index]].ty } else {
                                match self.capture_sources[*index] {
                                    CaptureSource::Slot(slot) => &self.tables().slots[slot].ty,
                                    CaptureSource::Node(node) => &self.tables().nodes[node].ty,
                                }
                            }
                        }
                        // Only a derived walk (typed by its callee) and calls whose
                        // operands are locals have no source callable.
                        mir::Operand::Global(_) | mir::Operand::Const(_) | mir::Operand::Hidden(_) => unreachable!("an untyped synthetic operand needs its original callable"),
                    }, |ty| {
                    let hir::Type::Function { parameter, result } = ty else {
                        unreachable!("source callable has every emitted formal")
                    };
                    prototype = Some(result);
                    parameter.as_ref()
                });
                let mut copied = typework::copy_type(ty, meter)?;
                parameters.0.append(&mut copied.0);
            }
            parameters
        })
    }

    pub(super) fn record_call_parameters(
        &mut self,
        parameters: Forest,
        source: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> super::Lowered<()> {
        let instantiation = if let Some(source) = source {
            meter.work(
                u64::try_from(self.tables().instantiations.len())
                    .unwrap_or(u64::MAX)
                    .saturating_add(1),
            )?;
            self.tables()
                .instantiations
                .iter()
                .find(|record| record.node == source)
                .cloned()
        } else {
            None
        };
        self.call_parameters.push(CallShape {
            block: self.current,
            parameters,
            instantiation,
        });
        Ok(())
    }
}

#[cfg(test)]
#[path = "admission_invocation_tests.rs"]
mod invocation_tests;

#[cfg(test)]
#[path = "admission_lowering_quota_tests.rs"]
mod lowering_quota_tests;

pub fn drain_bodies(bodies: &mut [mir::Body]) {
    for body in bodies {
        for local in &mut body.locals {
            Forest::drain(&mut local.ty);
        }
        for block in &mut body.blocks {
            for statement in &mut block.statements {
                drain_statement(statement);
            }
            drain_terminator(&mut block.terminator);
        }
    }
}
pub(super) fn drain_statement(statement: &mut mir::Statement) {
    if let mir::Statement::Assign(_, value) = statement {
        drain_rvalue(value);
    }
}
pub(super) fn drain_rvalue(value: &mut mir::Rvalue) {
    match value {
        mir::Rvalue::Closure { meanings, .. } => {
            drop(Forest(core::mem::take(meanings)));
        }
        mir::Rvalue::Cast { from, to, .. } => {
            Forest::drain(from);
            Forest::drain(to);
        }
        mir::Rvalue::Pack { tag, .. } => Forest::drain(tag),
        mir::Rvalue::Convert { predicate, .. } => {
            crate::hir::owned::Predicates::drain(predicate);
        }
        mir::Rvalue::Use(_)
        | mir::Rvalue::Admit { .. }
        | mir::Rvalue::Construct { .. }
        | mir::Rvalue::Tuple(_)
        | mir::Rvalue::Array(_)
        | mir::Rvalue::Repeat { .. }
        | mir::Rvalue::Field(_, _)
        | mir::Rvalue::Length(_)
        | mir::Rvalue::Wrap { .. }
        | mir::Rvalue::Native { .. } => {}
    }
}
pub(super) fn drain_terminator(terminator: &mut mir::Terminator) {
    match terminator {
        mir::Terminator::Test { predicate, .. } => {
            crate::hir::owned::Predicates::drain(predicate);
        }
        mir::Terminator::Call {
            callee, meanings, ..
        } => {
            drain_callee(callee);
            drop(Forest(core::mem::take(meanings)));
        }
        mir::Terminator::Goto(_)
        | mir::Terminator::Switch { .. }
        | mir::Terminator::Return
        | mir::Terminator::Unreachable => {}
    }
}
pub(super) fn drain_callee(callee: &mut mir::Callee) {
    match callee {
        mir::Callee::Derived { ty, .. }
        | mir::Callee::Dispatch {
            witness: mir::Witness::Meaning(ty),
            ..
        } => Forest::drain(ty),
        mir::Callee::Body(_)
        | mir::Callee::Native(_)
        | mir::Callee::Host(_)
        | mir::Callee::Value(_)
        | mir::Callee::Dispatch { .. } => (),
    }
}
pub(super) fn drain_records(records: &mut [hir::host::BodyRecord]) {
    for record in records {
        hir::host::drain_operation(&mut record.operation);
    }
}

#[cfg(test)]
#[path = "admission_prepared_constant_tests.rs"]
mod prepared_constant_tests;

#[cfg(test)]
#[path = "admission_selector_quota_tests.rs"]
mod selector_quota_tests;
