//! A body under construction: locals, blocks, statements and charges.
use super::Lowering;
use crate::typed::lowering::Derived;
use crate::{
    hir,
    host_tables::HostTables,
    mir::{self, Operand, Rvalue, Statement, Terminator},
};
use alloc::{collections::BTreeMap, vec::Vec};

/// A block under construction.
pub(super) struct Open {
    statements: Vec<Statement>,
    nodes: Vec<usize>,
    terminator: Option<(Terminator, usize)>,
    /// IR nodes lowered into this block, the charge, in the order
    /// their lowering completed.
    charged: Vec<usize>,
    /// The node that opened the block, the charge's node.
    opener: usize,
}

/// A body under construction.
pub(super) struct Builder<'l, 'a> {
    pub(super) lowering: &'l mut Lowering<'a>,
    pub(super) node: usize,
    host_uses: Vec<hir::host::BodyRecord>,
    pub(super) arity: usize,
    pub(super) binding: Option<mir::OpenBinding>,
    /// The hidden meaning parameters this body's frame carries.
    pub(super) hidden: Vec<usize>,
    /// The IR slots a closure of this body captures, by position.
    pub(super) captured: Vec<usize>,
    /// How many captures a closure of this body supplies; a thunk's are
    /// values, not slots, so it sets the count itself.
    pub(super) captures: usize,
    /// Value thunks have creation-site types rather than captured IR slots.
    pub(super) capture_sources: Vec<super::admission::CaptureSource>,
    pub(super) call_parameters: Vec<super::admission::CallShape>,
    /// IR slot to local.
    pub(super) slots: BTreeMap<usize, usize>,
    /// Nodes read as another operand while a marked stage is lowered:
    /// the stage's supply of the left reads the payload.
    pub(super) substituted: BTreeMap<usize, Operand>,
    pub(super) locals: Vec<mir::Local>,
    pub(super) blocks: Vec<Open>,
    pub(super) current: usize,
}

/// A recorded instantiation and its source site.
type CreationSite = ((usize, usize), hir::Instantiation);

impl Drop for Builder<'_, '_> {
    fn drop(&mut self) {
        if self.lowering.admission_meter.is_some() {
            for local in &mut self.locals {
                crate::hir::owned::Forest::drain(&mut local.ty);
            }
            for block in &mut self.blocks {
                for statement in &mut block.statements {
                    super::admission::drain_statement(statement);
                }
                if let Some((terminator, _)) = &mut block.terminator {
                    super::admission::drain_terminator(terminator);
                }
            }
            super::admission::drain_records(&mut self.host_uses);
        }
    }
}

impl<'l, 'a> Builder<'l, 'a> {
    /// A body for `node` whose `_0` has type `result`.
    pub(super) fn new(
        lowering: &'l mut Lowering<'a>,
        node: usize,
        result: hir::Type,
        hidden: Vec<usize>,
        captured: Vec<usize>,
    ) -> super::Lowered<Self> {
        Ok({
            if let Err(bound) = lowering.charge(1, 2, 1) {
                drop(crate::hir::owned::Forest(alloc::vec![result]));
                return Err(bound);
            }
            Self {
                lowering,
                node,
                host_uses: Vec::new(),
                arity: 0,
                binding: None,
                hidden,
                captures: captured.len(),
                capture_sources: Vec::new(),
                call_parameters: Vec::new(),
                captured,
                slots: BTreeMap::new(),
                substituted: BTreeMap::new(),
                locals: alloc::vec![mir::Local {
                    ty: result,
                    slot: None
                }],
                blocks: alloc::vec![Open {
                    statements: Vec::new(),
                    nodes: Vec::new(),
                    terminator: None,
                    charged: Vec::new(),
                    opener: node,
                }],
                current: 0,
            }
        })
    }

    pub(super) fn creation_instantiations(
        &self,
        meter: &crate::meter::RunMeter,
    ) -> Result<Vec<CreationSite>, crate::meter::RunBound> {
        let mut found = Vec::new();
        for (block_index, block) in self.blocks.iter().enumerate() {
            meter.work(1)?;
            for (index, statement) in block.statements.iter().enumerate() {
                meter.work(1)?;
                if !matches!(
                    statement,
                    Statement::Assign(_, Rvalue::Closure { .. })
                ) {
                    continue;
                }
                let node = block.nodes[index];
                meter.work(
                    u64::try_from(self.tables().instantiations.len())
                        .unwrap_or(u64::MAX)
                        .saturating_add(1),
                )?;
                if let Some(record) = self
                    .tables()
                    .instantiations
                    .iter()
                    .find(|record| record.node == node)
                {
                    meter.nodes(1)?;
                    meter.edges(4)?;
                    let statement = index
                        .checked_add(usize::from(!block.charged.is_empty()))
                        .and_then(|n| n.checked_add(1))
                        .ok_or(crate::meter::RunBound::Edges)?;
                    found.push(((block_index, statement), record.clone()));
                }
            }
        }
        Ok(found)
    }

    pub(super) fn tables(&self) -> &'a hir::Tables {
        self.lowering.tables
    }

    /// The next spot, declared before any other local.
    pub(super) fn spot(
        &mut self,
        slot: Option<usize>,
        ty: hir::Type,
    ) -> super::Lowered<usize> {
        Ok({
            debug_assert_eq!(self.locals.len(), self.arity + 1);
            let local = self.local(ty, slot)?;
            self.arity += 1;
            if let Some(slot) = slot {
                self.slots.insert(slot, local);
            }
            local
        })
    }

    pub(super) fn local(
        &mut self,
        ty: hir::Type,
        slot: Option<usize>,
    ) -> super::Lowered<usize> {
        Ok({
            if let Err(bound) = self.lowering.charge(1, 1, 1) {
                drop(crate::hir::owned::Forest(alloc::vec![ty]));
                return Err(bound);
            }
            self.locals.push(mir::Local { ty, slot });
            self.locals.len() - 1
        })
    }

    /// The local of an IR slot, made on first use.
    pub(super) fn slot_local(&mut self, slot: usize) -> super::Lowered<usize> {
        Ok({
            if let Some(local) = self.slots.get(&slot) {
                return Ok(*local);
            }
            let ty =
                self.lowering.copied_type(&self.tables().slots[slot].ty)?;
            let local = self.local(ty, Some(slot))?;
            self.slots.insert(slot, local);
            local
        })
    }

    /// Where a slot's value is read from in this body.
    pub(super) fn operand_of_slot(&self, slot: usize) -> Operand {
        if let Some(local) = self.slots.get(&slot) {
            return Operand::Local(*local);
        }
        self.captured
            .iter()
            .position(|captured| *captured == slot)
            .map_or_else(
                || {
                    self.lowering.unavailable(super::Unavailable::Local(slot));
                    Operand::Capture(0)
                },
                Operand::Capture,
            )
    }

    /// The position of a meaning parameter among this frame's witnesses.
    pub(super) fn hidden_position(&self, parameter: usize) -> usize {
        self.hidden
            .iter()
            .position(|hidden| *hidden == parameter)
            .unwrap_or_else(|| {
                self.lowering
                    .unavailable(super::Unavailable::Witness(parameter));
                0
            })
    }

    /// The meanings a closure made here hands its body: the frame's own.
    pub(super) fn inherited(&self) -> Vec<hir::Type> {
        self.hidden
            .iter()
            .copied()
            .map(hir::Type::Parameter)
            .collect()
    }

    /// One more IR node lowered into the current block.
    pub(super) fn count(&mut self, node: usize) -> super::Lowered<()> {
        let _: () = {
            self.lowering.charge(0, 1, 1)?;
            self.blocks[self.current].charged.push(node);
            let target = match &self.tables().nodes[node].kind {
                hir::Kind::Declared(index) => {
                    Some(hir::Implementation::Declared(*index))
                }
                hir::Kind::Definition { index, .. } => {
                    Some(hir::Implementation::Definition {
                        index: *index,
                        meanings: Vec::new(),
                    })
                }
                _ => None,
            };
            if let Some(target) = target {
                self.record_contract_target(
                    node,
                    &target,
                    hir::host::Operation::Source { node },
                )?;
            }
        };
        Ok(())
    }

    fn record_contract_target(
        &mut self,
        node: usize,
        target: &hir::Implementation,
        mut operation: hir::host::Operation,
    ) -> super::Lowered<()> {
        let result = (|| {
            let tables = self.lowering.tables;
            let host = HostTables::read(&tables.host);
            for (index, usage) in host.uses.iter().enumerate() {
                self.lowering.charge(0, 0, 1)?;
                if usage.node != node {
                    continue;
                }
                let member = &usage.usage.source.member;
                let origin = if member.origin == crate::resolve::Origin::This {
                    &usage.origin
                } else {
                    &member.origin
                };
                let mut matched = false;
                for selected in &host.targets {
                    let size = |origin: &crate::resolve::Origin| match origin {
                        crate::resolve::Origin::Host(name)
                        | crate::resolve::Origin::File(name) => name.len(),
                        _ => 0,
                    };
                    self.lowering.charge(
                        0,
                        0,
                        u64::try_from(size(&selected.origin).max(size(origin)))
                            .map_err(|_| crate::meter::RunBound::Work)?
                            .checked_add(1)
                            .ok_or(crate::meter::RunBound::Work)?,
                    )?;
                    if &selected.origin != origin
                        || selected.site != member.declaration
                    {
                        continue;
                    }
                    matched = match (&selected.target, target) {
                        (
                            hir::Implementation::Declared(a),
                            hir::Implementation::Declared(b),
                        )
                        | (
                            hir::Implementation::Definition {
                                index: a, ..
                            },
                            hir::Implementation::Definition {
                                index: b, ..
                            },
                        ) => a == b,
                        _ => false,
                    };
                    if matched {
                        break;
                    }
                }
                if matched {
                    self.record_contract(
                        hir::host::BodyUse::Node(index),
                        &operation,
                    )?;
                }
            }
            Ok(())
        })();
        hir::host::drain_operation(&mut operation);
        result
    }

    fn record_contract(
        &mut self,
        reference: hir::host::BodyUse,
        operation: &hir::host::Operation,
    ) -> super::Lowered<()> {
        for known in &self.host_uses {
            self.lowering.charge(0, 0, 1)?;
            if known.reference == reference
                && crate::capture::same(
                    &known.operation,
                    operation,
                    self.lowering.admission_meter.as_ref(),
                )?
            {
                return Ok(());
            }
        }
        self.lowering.charge(1, 1, 1)?;
        let operation = match &self.lowering.admission_meter {
            Some(meter) => crate::capture::copier::Copier {
                meter: alloc::rc::Rc::clone(meter),
            }
            .operation(operation)?,
            None => operation.clone(),
        };
        self.host_uses.push(hir::host::BodyRecord {
            reference,
            operation,
        });
        Ok(())
    }

    pub(super) fn record_contract_call(
        &mut self,
        node: usize,
        callee: &mir::Callee,
    ) -> super::Lowered<()> {
        let _: () = {
            match callee {
                mir::Callee::Host(index) => self.record_contract_target(
                    node,
                    &hir::Implementation::Declared(*index),
                    hir::host::Operation::Call {
                        block: self.current,
                    },
                )?,
                mir::Callee::Body(body) => {
                    for index in 0..self.lowering.definitions.len() {
                        self.lowering.charge(0, 0, 1)?;
                        if self.lowering.definitions[index] == Some(*body) {
                            self.record_contract_target(
                                node,
                                &hir::Implementation::Definition {
                                    index,
                                    meanings: Vec::new(),
                                },
                                hir::host::Operation::Call {
                                    block: self.current,
                                },
                            )?;
                        }
                    }
                }
                mir::Callee::Native(index) => {
                    let label = &self.tables().declarations[*index].label;
                    self.record_walked_contracts(
                        super::Lowering::walked_members(label),
                    )?;
                }
                mir::Callee::Derived { kind, .. } => {
                    let member = match kind {
                        Derived::Eq => "eq",
                        Derived::Cmp => "cmp",
                        Derived::Show => "show",
                        Derived::Default => "default",
                    };
                    self.record_walked_contracts(&[member])?;
                }
                mir::Callee::Dispatch { member, .. } => {
                    let tables = self.lowering.tables;
                    let host = HostTables::read(&tables.host);
                    for (index, usage) in host.rows.iter().enumerate() {
                        self.lowering.charge(0, 0, 1)?;
                        if usage.dispatch == *member {
                            self.record_contract(
                                hir::host::BodyUse::Row(index),
                                &hir::host::Operation::DynamicRow {
                                    dispatch: usage.dispatch,
                                    row: usage.row,
                                    block: self.current,
                                },
                            )?;
                        }
                    }
                }
                mir::Callee::Value(_) => (),
            }
        };
        Ok(())
    }

    fn record_walked_contracts(
        &mut self,
        labels: &[&str],
    ) -> super::Lowered<()> {
        let tables = self.lowering.tables;
        let host = HostTables::read(&tables.host);
        for (index, usage) in host.rows.iter().enumerate() {
            let label = tables.dispatch[usage.dispatch].label.as_str();
            let comparisons = label
                .len()
                .checked_add(1)
                .and_then(|n| n.checked_mul(labels.len()))
                .ok_or(crate::meter::RunBound::Work)?;
            self.lowering.charge(
                0,
                0,
                u64::try_from(comparisons)
                    .map_err(|_| crate::meter::RunBound::Work)?
                    .checked_add(1)
                    .ok_or(crate::meter::RunBound::Work)?,
            )?;
            if labels.contains(&label) {
                self.record_contract(
                    hir::host::BodyUse::Row(index),
                    &hir::host::Operation::WalkedRow {
                        dispatch: usage.dispatch,
                        row: usage.row,
                        block: self.current,
                    },
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn record_contract_row(
        &mut self,
        dispatch: usize,
        row: usize,
        mut operation: hir::host::Operation,
    ) -> super::Lowered<()> {
        let result = (|| {
            let tables = self.lowering.tables;
            let host = HostTables::read(&tables.host);
            for (index, usage) in host.rows.iter().enumerate() {
                self.lowering.charge(0, 0, 1)?;
                if usage.dispatch == dispatch && usage.row == row {
                    self.record_contract(
                        hir::host::BodyUse::Row(index),
                        &operation,
                    )?;
                }
            }
            Ok(())
        })();
        hir::host::drain_operation(&mut operation);
        result
    }

    pub(super) fn emit(
        &mut self,
        mut statement: Statement,
        node: usize,
    ) -> super::Lowered<()> {
        if let Err(bound) = self.lowering.charge(1, 2, 1) {
            super::admission::drain_statement(&mut statement);
            return Err(bound);
        }
        let block = &mut self.blocks[self.current];
        block.statements.push(statement);
        block.nodes.push(node);
        Ok(())
    }

    pub(super) fn assign(
        &mut self,
        dest: usize,
        rvalue: Rvalue,
        node: usize,
    ) -> super::Lowered<()> {
        self.emit(Statement::Assign(dest, rvalue), node)?;
        Ok(())
    }

    /// A new block, not yet current.
    pub(super) fn open(&mut self, opener: usize) -> super::Lowered<usize> {
        Ok({
            self.lowering.charge(1, 1, 1)?;
            self.blocks.push(Open {
                statements: Vec::new(),
                nodes: Vec::new(),
                terminator: None,
                charged: Vec::new(),
                opener,
            });
            self.blocks.len() - 1
        })
    }

    pub(super) const fn switch_to(&mut self, block: usize) {
        self.current = block;
    }

    pub(super) fn terminate(
        &mut self,
        mut terminator: Terminator,
        node: usize,
    ) -> super::Lowered<()> {
        if let Err(bound) = self.lowering.charge(1, 1, 1) {
            super::admission::drain_terminator(&mut terminator);
            return Err(bound);
        }
        if let Terminator::Call { callee, args, .. } = &terminator {
            if let Err(bound) = self.record_actual_call(callee, args, None) {
                super::admission::drain_terminator(&mut terminator);
                return Err(bound);
            }
        }
        let block = &mut self.blocks[self.current];
        assert!(block.terminator.is_none(), "block terminated twice");
        block.terminator = Some((terminator, node));
        Ok(())
    }

    /// Place an rvalue in `dest` or a fresh temporary.
    pub(super) fn materialize(
        &mut self,
        mut rvalue: Rvalue,
        dest: Option<usize>,
        ty: &hir::Type,
        node: usize,
    ) -> super::Lowered<Operand> {
        Ok({
            let dest = match dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            ) {
                Ok(dest) => dest,
                Err(bound) => {
                    super::admission::drain_rvalue(&mut rvalue);
                    return Err(bound);
                }
            };
            self.assign(dest, rvalue, node)?;
            Operand::Local(dest)
        })
    }

    /// An operand already computed, copied into `dest` when one is asked.
    pub(super) fn place(
        &mut self,
        operand: Operand,
        dest: Option<usize>,
        node: usize,
    ) -> super::Lowered<Operand> {
        Ok({
            match dest {
                Some(dest) if operand != Operand::Local(dest) => {
                    self.assign(dest, Rvalue::Use(operand), node)?;
                    Operand::Local(dest)
                }
                _ => operand,
            }
        })
    }

    /// Close the body: `Return` on the current block, charges at each
    /// block head; pushed as a new body or into a reserved index.
    pub(super) fn finish(
        mut self,
        reserved: Option<usize>,
    ) -> super::Lowered<usize> {
        Ok({
            let mut shape = self
                .lowering
                .admission_meter
                .as_ref()
                .map(|meter| super::admission::BodyShape::capture(&self, meter))
                .transpose()?;
            self.lowering.charge(
                3,
                self.blocks
                    .len()
                    .checked_add(3)
                    .ok_or(crate::meter::RunBound::Edges)?,
                u64::try_from(self.blocks.len()).unwrap_or(u64::MAX),
            )?;
            for open in &self.blocks {
                let edges = open
                    .statements
                    .len()
                    .checked_add(open.nodes.len())
                    .and_then(|n| n.checked_add(3))
                    .ok_or(crate::meter::RunBound::Edges)?;
                self.lowering.charge(
                    1,
                    edges,
                    u64::try_from(edges).unwrap_or(u64::MAX),
                )?;
            }
            let lowering = &mut *self.lowering;
            let (node, arity, captures) =
                (self.node, self.arity, self.captures);
            let binding = self.binding.take();
            let hidden = core::mem::take(&mut self.hidden);
            let locals = core::mem::take(&mut self.locals);
            let blocks = core::mem::take(&mut self.blocks);
            let host_uses = core::mem::take(&mut self.host_uses);
            let call_parameters = core::mem::take(&mut self.call_parameters);
            if let Some(shape) = &mut shape {
                shape.calls = call_parameters;
            }
            let blocks = blocks
                .into_iter()
                .map(|open| {
                    let (terminator, last) =
                        open.terminator.expect("every block is terminated");
                    let mut statements =
                        Vec::with_capacity(open.statements.len() + 1);
                    let mut nodes = Vec::with_capacity(open.nodes.len() + 2);
                    if !open.charged.is_empty() {
                        statements.push(Statement::Charge(open.charged));
                        nodes.push(open.opener);
                    }
                    statements.extend(open.statements);
                    nodes.extend(open.nodes);
                    nodes.push(last);
                    mir::Block {
                        statements,
                        terminator,
                        nodes,
                    }
                })
                .collect();
            let body = mir::Body {
                node,
                arity,
                captures,
                binding,
                hidden,
                locals,
                blocks,
            };
            let index = if let Some(index) = reserved {
                lowering.bodies[index] = body;
                index
            } else {
                lowering.bodies.push(body);
                lowering.bodies.len() - 1
            };
            lowering
                .host_bodies
                .resize(lowering.bodies.len(), Vec::new());
            lowering.host_bodies[index] = host_uses;
            if let Some(shapes) = &mut lowering.admission_shapes {
                shapes.resize_with(lowering.bodies.len(), || None);
                shapes[index] = shape;
            }
            index
        })
    }
}
