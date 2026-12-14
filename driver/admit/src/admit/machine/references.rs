use super::{
    closure_meanings, hidden_witness, hir, type_references_using,
    value_reference, visit_predicate_tests_using, HiddenUse, Rc, RunMeter,
    Space, Type,
};
use crate::value::{current, typework};

/// Trusted-code reference inventory, before input shape or installed membership.
/// The returned sites belong only to this borrowed prospective physical program.
#[derive(Clone, Copy)]
pub enum ReferenceOrigins<'a> {
    Uniform(&'a crate::admit::producer::Catalog),
    Bodies(&'a [Rc<crate::admit::producer::Catalog>]),
}
#[derive(Clone, Copy)]
pub(super) struct GenerationReferences<'a> {
    pub(super) origins: ReferenceOrigins<'a>,
    pub(super) target: &'a crate::admit::producer::Catalog,
}

pub fn program_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    roots: &[usize],
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admit::RunError> {
    references_using(program, shapes, roots, None, meter)
}
pub fn program_generation_references(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    roots: &[usize],
    origins: ReferenceOrigins<'_>,
    target: &crate::admit::producer::Catalog,
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admit::RunError> {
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
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    roots: &[usize],
    generations: Option<GenerationReferences<'_>>,
    meter: &Rc<RunMeter>,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admit::RunError> {
    let work = typework::Work::bounded(Rc::clone(meter));
    let mut scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admit::Locator::default(),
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
                    crate::admit::RunError::StaleContext { at: scan.at }
                } else {
                    crate::admit::RunError::InvalidReference { at: scan.at }
                }
            },
            |bound| crate::admit::RunError::LimitExceeded {
                bound,
                at: scan.at,
            },
        )
    })?;
    Ok(scan.seen)
}

pub(super) struct References<'a> {
    pub(super) program: &'a crate::mir::Program,
    pub(super) shapes: &'a [Option<Rc<crate::mir::shape::BodyShape>>],
    pub(super) work: &'a typework::Work,
    pub(super) at: crate::admit::Locator,
    pub(super) pending: alloc::vec::Vec<(usize, usize)>,
    pub(super) seen: alloc::vec::Vec<(usize, usize)>,
    pub(super) constants: alloc::vec::Vec<(usize, usize)>,
    pub(super) generations: Option<GenerationReferences<'a>>,
    pub(super) stale: core::cell::Cell<bool>,
}
impl References<'_> {
    /// A program of declaration-only lines has no node yet: the compiler
    /// lowers its main and each module init, which only yield `Unit`, at
    /// the placeholder node 0. Their statements and terminators are still
    /// scanned, and each must be a [`Self::unit_placeholder`].
    fn empty_unit_body(
        &self,
        body: usize,
        tables: &hir::Tables,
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
    pub(super) fn check(
        &self,
        body: usize,
        space: crate::admit::producer::Space,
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
    pub(super) fn ty(
        &self,
        body: usize,
        ty: &Type,
        tables: &hir::Tables,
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
    pub(super) fn predicate(
        &self,
        body: usize,
        predicate: &hir::Predicate,
        tables: &hir::Tables,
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
    ) -> Result<Option<&crate::admit::producer::Catalog>, crate::value::Reason>
    {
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
    pub(super) fn row(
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
        record: &hir::Instantiation,
        tables: &hir::Tables,
    ) -> Result<(), crate::value::Reason> {
        self.check(body, Space::Node, record.node)?;
        match record.target {
            hir::InstantiationTarget::Definition(index) => {
                self.check(body, Space::Definition, index)?;
            }
            hir::InstantiationTarget::Slot(index) => {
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
    pub(super) fn constant(
        &self,
        body: usize,
        value: &crate::value::Value,
        tables: &hir::Tables,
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
    pub(super) fn invalid() -> crate::value::Reason {
        crate::value::Reason::Host("invalid code reference".into())
    }
    /// A receiver context's roles, and no receiver or callable role without it.
    fn context_roles(
        &self,
        index: usize,
        roles: &[crate::mir::shape::HiddenRole],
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
        roles: &[crate::mir::shape::HiddenRole],
        position: usize,
        used: HiddenUse,
    ) -> Result<(), crate::value::Reason> {
        let work = self.work;
        hidden_witness(Some(roles), position, used, None, &|units| {
            work.proof(units).map_err(|_| {
                crate::admit::RunError::from(crate::admit::RunBound::Work)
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
                            current::data_charge(kind, amount, work)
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
                hir::InstantiationTarget::Definition(definition) => {
                    self.check(index, Space::Definition, definition)?;
                }
                hir::InstantiationTarget::Slot(slot) => {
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
    fn run(&mut self) -> Result<(), crate::value::Reason> {
        while let Some((body_index, block_index)) = self.pending.pop() {
            self.at = crate::admit::Locator {
                body: Some(body_index),
                block: Some(block_index),
                ..crate::admit::Locator::default()
            };
            self.work.nodes(1)?;
            let known_body = match self.visit_status(body_index, block_index)? {
                Seen::Block => continue,
                Seen::Body => true,
                Seen::Neither => false,
            };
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
                self.locate(body_index, block, index, *node, &tables)?;
                let Some(statement) = block.statements.get(index) else {
                    break;
                };
                self.statement(body_index, body, statement, &tables)?;
            }
            self.terminator(body_index, body, &block.terminator)?;
        }
        Ok(())
    }
    /// What the walk has already seen of a block: the block itself, only
    /// its body, or neither. Each prior entry scanned costs one proof unit.
    fn visit_status(
        &self,
        body_index: usize,
        block_index: usize,
    ) -> Result<Seen, crate::value::Reason> {
        let mut known_body = false;
        for prior in &self.seen {
            self.work.proof(1)?;
            known_body |= prior.0 == body_index;
            if *prior == (body_index, block_index) {
                return Ok(Seen::Block);
            }
        }
        Ok(if known_body {
            Seen::Body
        } else {
            Seen::Neither
        })
    }
    /// Check the block's node and the node's namespace before recording
    /// the node and span for later errors. For an empty unit body, accept
    /// only a valid placeholder.
    fn locate(
        &mut self,
        body_index: usize,
        block: &crate::mir::Block,
        index: usize,
        node: usize,
        tables: &hir::Tables,
    ) -> Result<(), crate::value::Reason> {
        if !self.empty_unit_body(body_index, tables)? {
            self.check(body_index, Space::Node, node)?;
            let original = tables.nodes.get(node).ok_or_else(Self::invalid)?;
            self.check(body_index, Space::Namespace, original.namespace)?;
            self.at.node = Some(node);
            self.at.span = original.span;
        } else if !Self::unit_placeholder(block, index) {
            return Err(Self::invalid());
        }
        Ok(())
    }
    /// The references a statement names: its operands, then its own kind's.
    fn statement(
        &mut self,
        body_index: usize,
        body: &crate::mir::Body,
        statement: &crate::mir::Statement,
        tables: &hir::Tables,
    ) -> Result<(), crate::value::Reason> {
        use crate::mir::Statement;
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
                let entry =
                    tables.entries.get(*entry).ok_or_else(Self::invalid)?;
                self.predicate(body_index, &entry.predicate, tables)?;
            }
            Statement::Push { key, .. } => {
                self.check(body_index, Space::Key, *key)?;
                if tables.keys.get(*key).is_none() {
                    return Err(Self::invalid());
                }
            }
            Statement::Pop | Statement::Line(_) => (),
        }
        Ok(())
    }
    /// The references a terminator names: its operands, then its own
    /// kind's, queueing each successor block.
    fn terminator(
        &mut self,
        body_index: usize,
        body: &crate::mir::Body,
        terminator: &crate::mir::Terminator,
    ) -> Result<(), crate::value::Reason> {
        use crate::mir::Terminator;
        let program = self.program;
        super::globals::in_terminator(terminator, &mut |operand| {
            self.operand(body_index, operand)
        })?;
        match terminator {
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
                self.callee(body_index, callee, &tables)?;
                self.queue(body_index, *target)?;
            }
            Terminator::Return | Terminator::Unreachable => (),
        }
        Ok(())
    }
    /// The references a call's callee names; a body callee is queued.
    fn callee(
        &mut self,
        body_index: usize,
        callee: &crate::mir::Callee,
        tables: &hir::Tables,
    ) -> Result<(), crate::value::Reason> {
        use crate::mir::{Callee, Witness};
        match callee {
            Callee::Body(body) => self.queue(*body, 0)?,
            Callee::Host(index) | Callee::Native(index) => {
                self.check(body_index, Space::Declaration, *index)?;
                if tables.declarations.get(*index).is_none() {
                    return Err(Self::invalid());
                }
            }
            Callee::Derived { ty, .. } => {
                self.ty(body_index, ty, tables)?;
            }
            Callee::Dispatch { member, witness } => {
                self.check(body_index, Space::Dispatch, *member)?;
                if tables.dispatch.get(*member).is_none() {
                    return Err(Self::invalid());
                }
                match witness {
                    Witness::Meaning(ty) => {
                        self.ty(body_index, ty, tables)?;
                    }
                    Witness::Value(_) => (),
                }
            }
            Callee::Value(_) => (),
        }
        Ok(())
    }
}

/// What the reference walk has already seen of a block it pops.
enum Seen {
    /// The block itself: it is not walked again.
    Block,
    /// Another block of its body: the body's own checks are done.
    Body,
    /// Nothing of its body yet.
    Neither,
}
