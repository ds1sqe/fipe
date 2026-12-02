use super::{Copier, Patterns};
use crate::capture::{Host, Use};
use crate::hir::{
    self,
    host::{BodyRecord, HostSide, Operation},
    owned::{Forest, Predicates},
};
use crate::meter::{RunBound, RunMeter};
use crate::resolve::Origin;
use crate::typed::contract::host::{
    HostTables, IndexedRow, IndexedTarget, IndexedUse,
};
use crate::typed::contract::{ContractUse, SourceContract};
use crate::types::SourceTypes;
use crate::value::typework;
use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::any::Any;

impl Copier {
    pub(crate) fn meaning(
        &self,
        meaning: &hir::Meaning,
    ) -> Result<hir::Meaning, RunBound> {
        self.meter.nodes(1)?;
        let mut owner = TableCopy(hir::Tables::default());
        owner.0.meanings.push(hir::Meaning {
            resource: meaning.resource,
            parameter_kinds: self.scalars(&meaning.parameter_kinds)?,
            label: self.text(&meaning.label)?,
            namespace: meaning.namespace,
            parameters: self.scalars(&meaning.parameters)?,
            constructors: Vec::new(),
        });
        let copied = owner.0.meanings.last_mut().expect("one meaning");
        self.meter.edges(meaning.constructors.len())?;
        for constructor in &meaning.constructors {
            self.meter.nodes(1)?;
            copied.constructors.push(hir::Constructor {
                label: self.text(&constructor.label)?,
                fields: Vec::new(),
            });
            let fields = &mut copied
                .constructors
                .last_mut()
                .expect("constructor")
                .fields;
            self.meter.edges(constructor.fields.len())?;
            for field in &constructor.fields {
                self.meter.nodes(1)?;
                let label = self.text(&field.label)?;
                fields.push(hir::Field {
                    label,
                    ty: self.ty(&field.ty)?,
                });
            }
        }
        Ok(owner.0.meanings.pop().expect("one meaning"))
    }
    pub(crate) fn slot(&self, slot: &hir::Slot) -> Result<hir::Slot, RunBound> {
        self.meter.nodes(1)?;
        let parameters = self.scalars(&slot.parameters)?;
        let hidden = self.scalars(&slot.hidden)?;
        Ok(hir::Slot {
            ty: self.ty(&slot.ty)?,
            parameters,
            hidden,
            definition: slot.definition,
            name: slot.name,
        })
    }
    pub(crate) fn node(&self, node: &hir::Node) -> Result<hir::Node, RunBound> {
        self.meter.nodes(1)?;
        let mut ty = typework::copy_type(&node.ty, &self.meter)?;
        let kind = self.kind(&node.kind)?;
        Ok(hir::Node {
            namespace: node.namespace,
            span: node.span,
            ty: ty.0.pop().expect("node type"),
            kind,
        })
    }
    pub(crate) fn contract_use(
        &self,
        usage: &ContractUse,
    ) -> Result<ContractUse, RunBound> {
        self.source_use(
            usage.source.rc(),
            &usage.callable,
            &usage.meanings,
            usage.receiver.as_ref(),
        )
    }
    fn source_use(
        &self,
        source: &Rc<SourceContract>,
        callable: &crate::types::Type,
        meanings: &[crate::types::Type],
        receiver: Option<&crate::types::Type>,
    ) -> Result<ContractUse, RunBound> {
        self.meter.nodes(1)?;
        self.meter.edges(1)?;
        let mut roots = self.source_type(callable)?;
        self.meter.edges(meanings.len())?;
        for ty in meanings {
            roots.0.append(&mut self.source_type(ty)?.0);
        }
        if let Some(receiver) = receiver {
            roots.0.append(&mut self.source_type(receiver)?.0);
        }
        let receiver = receiver.map(|_| roots.0.pop().expect("receiver type"));
        let mut meanings = roots.0.split_off(1);
        let callable = roots.0.pop().expect("callable type");
        Ok(ContractUse {
            source: Rc::clone(source).into(),
            callable,
            meanings: core::mem::take(&mut meanings),
            receiver,
        })
    }

    pub(crate) fn usage(
        &self,
        usage: &Use,
        source: &Rc<SourceContract>,
    ) -> Result<Use, RunBound> {
        self.meter.nodes(1)?;
        let origin = self.origin(&usage.origin)?;
        let mut lowered =
            typework::copy_type(&usage.lowered_callable, &self.meter)?;
        let mut meanings = Forest(self.types(&usage.lowered_meanings)?);
        let copied = self.source_use(
            source,
            &usage.callable,
            &usage.meanings,
            usage.receiver.as_ref(),
        )?;
        Ok(Use {
            source: usage.source,
            origin,
            site: usage.site,
            callable: copied.callable,
            meanings: copied.meanings,
            receiver: copied.receiver,
            lowered_callable: lowered.0.pop().expect("one copied callable"),
            lowered_meanings: core::mem::take(&mut meanings.0),
        })
    }

    /// Every actual indexed table is copied; no public Tables clone or borrowed
    /// mutable producer context can become executable snapshot authority.
    #[allow(
        clippy::too_many_lines,
        reason = "copies every table field in declaration order under one meter"
    )]
    pub(crate) fn tables(
        &self,
        original: &hir::Tables,
    ) -> Result<hir::Tables, RunBound> {
        self.meter.nodes(1)?;
        let mut snapshot = TableCopy(hir::Tables::default());
        snapshot.0.has_resources = original.has_resources;
        snapshot.0.prelude_namespace = original.prelude_namespace;
        self.meter.edges(original.instantiations.len())?;
        for original in &original.instantiations {
            self.meter.nodes(2)?;
            let parameters = self.scalars(&original.bindings.parameters)?;
            self.meter.edges(original.bindings.arguments.0.len())?;
            let mut bindings = hir::InstantiationBindings {
                parameters,
                arguments: Forest::default(),
            };
            for ty in &original.bindings.arguments.0 {
                self.meter.work(1)?;
                bindings.arguments.0.push(self.ty(ty)?);
            }
            snapshot.0.instantiations.push(hir::Instantiation {
                node: original.node,
                target: original.target,
                row: original.row,
                bindings: Rc::new(bindings),
            });
        }
        for namespace in &original.namespaces {
            self.meter.nodes(1)?;
            snapshot.0.namespaces.push(self.text(namespace)?);
        }
        for key in &original.keys {
            self.meter.nodes(1)?;
            snapshot.0.keys.push(self.text(key)?);
        }
        for meaning in &original.meanings {
            snapshot.0.meanings.push(self.meaning(meaning)?);
        }
        for dispatch in &original.dispatch {
            self.meter.nodes(1)?;
            snapshot.0.dispatch.push(hir::Dispatch {
                label: self.text(&dispatch.label)?,
                rows: Vec::new(),
            });
            self.meter.edges(dispatch.rows.len())?;
            let rows = &mut snapshot
                .0
                .dispatch
                .last_mut()
                .expect("copied dispatch")
                .rows;
            for row in &dispatch.rows {
                rows.push(self.row(row)?);
            }
        }
        for definition in &original.definitions {
            self.meter.nodes(1)?;
            let label = self.text(&definition.label)?;
            let parameters = self.scalars(&definition.parameters)?;
            let hidden = self.scalars(&definition.hidden)?;
            snapshot.0.definitions.push(hir::Definition {
                derived_default: definition.derived_default,
                namespace: definition.namespace,
                label,
                span: definition.span,
                parameters,
                hidden,
                ty: self.ty(&definition.ty)?,
                body: definition.body,
                slot: definition.slot,
            });
        }
        for declaration in &original.declarations {
            self.meter.nodes(1)?;
            let label = self.text(&declaration.label)?;
            snapshot.0.declarations.push(hir::Declaration {
                namespace: declaration.namespace,
                index: declaration.index,
                label,
                ty: self.ty(&declaration.ty)?,
                reply: declaration.reply,
            });
        }
        for module in &original.modules {
            self.meter.nodes(1)?;
            snapshot.0.modules.push(hir::Module {
                label: self.text(&module.label)?,
                lines: self.scalars(&module.lines)?,
            });
        }
        for test in &original.tests {
            self.meter.nodes(1)?;
            snapshot.0.tests.push(hir::Test {
                parameters: self.scalars(&test.parameters)?,
                namespace: test.namespace,
                span: test.span,
                body: test.body,
                self_slot: test.self_slot,
            });
        }
        for entry in &original.entries {
            self.meter.nodes(1)?;
            let path = self.scalars(&entry.path)?;
            let label = self.text(&entry.label)?;
            snapshot.0.entries.push(hir::Entry {
                path,
                span: entry.span,
                namespace: entry.namespace,
                label,
                predicate: self.predicate(&entry.predicate)?,
                phase: entry.phase,
                frequency: entry.frequency,
                reason: entry.reason,
            });
        }
        for node in &original.nodes {
            snapshot.0.nodes.push(self.node(node)?);
        }
        for slot in &original.slots {
            snapshot.0.slots.push(self.slot(slot)?);
        }
        for ty in &original.session_meanings {
            self.meter.nodes(1)?;
            snapshot
                .0
                .session_meanings
                .push(ty.as_ref().map(|ty| self.ty(ty)).transpose()?);
        }
        snapshot.0.host = original.host.copied(&self.meter)?;
        for (node, constant) in &original.prepared {
            self.meter.nodes(1)?;
            snapshot.0.prepared.insert(*node, self.constant(constant)?);
        }
        // No subsequent logical failure may publish a partial original cache.
        snapshot.0.resource_cache = original
            .resource_cache
            .preserving_copy(original.meanings.len(), &self.meter)?;
        Ok(core::mem::take(&mut snapshot.0))
    }
}

#[derive(Default)]
pub struct Constants(pub(crate) Vec<hir::Constant>);
impl Drop for Constants {
    fn drop(&mut self) {
        while let Some(constant) = self.0.pop() {
            match constant {
                hir::Constant::Sequence(parts)
                | hir::Constant::Tuple(parts)
                | hir::Constant::Record { fields: parts, .. } => {
                    self.0.extend(parts);
                }
                hir::Constant::Packed { value, .. } => self.0.push(*value),
                hir::Constant::Unit
                | hir::Constant::Integer { .. }
                | hir::Constant::F32(_)
                | hir::Constant::F64(_)
                | hir::Constant::Text(_) => {}
            }
        }
    }
}
impl Copier {
    #[allow(
        clippy::too_many_lines,
        reason = "one worklist copy with an arm per constant variant"
    )]
    fn constant(
        &self,
        root: &hir::Constant,
    ) -> Result<hir::Constant, RunBound> {
        enum Job<'a> {
            Read(&'a hir::Constant),
            Finish(&'a hir::Constant, usize),
        }
        self.meter.edges(1)?;
        let mut pending = alloc::vec![Job::Read(root)];
        let mut done = Constants::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                Job::Read(constant) => {
                    self.meter.nodes(1)?;
                    match constant {
                        hir::Constant::Unit => done.0.push(hir::Constant::Unit),
                        hir::Constant::Integer {
                            negative,
                            magnitude,
                        } => {
                            self.meter.work(
                                u64::try_from(
                                    magnitude.bit_length().div_ceil(64),
                                )
                                .map_err(|_| RunBound::Work)?,
                            )?;
                            done.0.push(hir::Constant::Integer {
                                negative: *negative,
                                magnitude: magnitude.clone(),
                            });
                        }
                        hir::Constant::F32(bits) => {
                            done.0.push(hir::Constant::F32(*bits));
                        }
                        hir::Constant::F64(bits) => {
                            done.0.push(hir::Constant::F64(*bits));
                        }
                        hir::Constant::Text(text) => {
                            done.0.push(hir::Constant::Text(self.text(text)?));
                        }
                        hir::Constant::Sequence(parts)
                        | hir::Constant::Tuple(parts)
                        | hir::Constant::Record { fields: parts, .. } => {
                            self.meter.edges(
                                parts
                                    .len()
                                    .checked_add(1)
                                    .ok_or(RunBound::Edges)?,
                            )?;
                            pending.push(Job::Finish(constant, parts.len()));
                            pending.extend(parts.iter().rev().map(Job::Read));
                        }
                        hir::Constant::Packed { value, .. } => {
                            self.meter.edges(2)?;
                            pending.push(Job::Finish(constant, 1));
                            pending.push(Job::Read(value));
                        }
                    }
                }
                Job::Finish(constant, count) => {
                    let mut parts =
                        Constants(done.0.split_off(done.0.len() - count));
                    let constant = match constant {
                        hir::Constant::Sequence(_) => hir::Constant::Sequence(
                            core::mem::take(&mut parts.0),
                        ),
                        hir::Constant::Tuple(_) => {
                            hir::Constant::Tuple(core::mem::take(&mut parts.0))
                        }
                        hir::Constant::Record {
                            meaning,
                            constructor,
                            ..
                        } => hir::Constant::Record {
                            meaning: *meaning,
                            constructor: *constructor,
                            fields: core::mem::take(&mut parts.0),
                        },
                        hir::Constant::Packed { source, target, .. } => {
                            hir::Constant::Packed {
                                source: Rc::clone(source),
                                target: Rc::clone(target),
                                value: Box::new(
                                    parts
                                        .0
                                        .pop()
                                        .expect("packed constant payload"),
                                ),
                            }
                        }
                        hir::Constant::Unit
                        | hir::Constant::Integer { .. }
                        | hir::Constant::F32(_)
                        | hir::Constant::F64(_)
                        | hir::Constant::Text(_) => {
                            unreachable!("leaf constant has no finish job")
                        }
                    };
                    done.0.push(constant);
                }
            }
        }
        Ok(done.0.pop().expect("one copied constant"))
    }
}

/// Own partially built tables until every fallible reservation succeeds.
/// Any failed deep copy destroys its accumulated recursive syntax iteratively.
pub struct TableCopy(pub(crate) hir::Tables);
impl Drop for TableCopy {
    fn drop(&mut self) {
        let tables = &mut self.0;
        for field in tables
            .meanings
            .iter_mut()
            .flat_map(|meaning| &mut meaning.constructors)
            .flat_map(|constructor| &mut constructor.fields)
        {
            Forest::drain(&mut field.ty);
        }
        for row in tables
            .dispatch
            .iter_mut()
            .flat_map(|dispatch| &mut dispatch.rows)
        {
            drain_row(row);
        }
        for ty in tables
            .definitions
            .iter_mut()
            .map(|definition| &mut definition.ty)
            .chain(
                tables
                    .declarations
                    .iter_mut()
                    .map(|declaration| &mut declaration.ty),
            )
            .chain(tables.slots.iter_mut().map(|slot| &mut slot.ty))
        {
            Forest::drain(ty);
        }
        for entry in &mut tables.entries {
            Predicates::drain(&mut entry.predicate);
        }
        for node in &mut tables.nodes {
            Forest::drain(&mut node.ty);
            drain_kind(core::mem::replace(
                &mut node.kind,
                hir::Kind::Declared(0),
            ));
        }
        for slot in &mut tables.session_meanings {
            if let Some(ty) = slot.take() {
                drop(Forest(alloc::vec![ty]));
            }
        }
        drop(core::mem::take(&mut tables.host));
        for constant in core::mem::take(&mut tables.prepared).into_values() {
            drop(Constants(alloc::vec![constant]));
        }
    }
}

impl HostSide for Host {
    fn fork(&self) -> Box<dyn HostSide> {
        Box::new(self.clone())
    }

    fn same(&self, other: Option<&dyn HostSide>) -> bool {
        other.map_or_else(
            || self.0 == HostTables::default(),
            |other| other.data().downcast_ref() == Some(&self.0),
        )
    }

    fn data(&self) -> &dyn Any {
        &self.0
    }

    fn data_mut(&mut self) -> &mut dyn Any {
        &mut self.0
    }

    fn copied(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Box<dyn HostSide>, RunBound> {
        let copier = Copier {
            meter: Rc::clone(meter),
        };
        let original = &self.0;
        let mut snapshot = Self::default();
        for target in &original.targets {
            copier.meter.nodes(1)?;
            let origin = copier.origin(&target.origin)?;
            snapshot.0.targets.push(IndexedTarget {
                origin,
                site: target.site,
                target: copier.implementation(&target.target)?,
            });
        }
        for usage in &original.uses {
            copier.meter.nodes(1)?;
            let origin = copier.origin(&usage.origin)?;
            let mut lowered =
                typework::copy_type(&usage.callable, &copier.meter)?;
            lowered.0.extend(copier.types(&usage.meanings)?);
            let source = copier.contract_use(&usage.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.uses.push(IndexedUse {
                node: usage.node,
                origin,
                site: usage.site,
                usage: source,
                callable: lowered.0.pop().expect("use callable"),
                meanings,
            });
        }
        for row in &original.rows {
            copier.meter.nodes(1)?;
            let mut lowered =
                typework::copy_type(&row.callable, &copier.meter)?;
            lowered.0.extend(copier.types(&row.meanings)?);
            let usage = copier.contract_use(&row.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.rows.push(IndexedRow {
                dispatch: row.dispatch,
                row: row.row,
                usage,
                callable: lowered.0.pop().expect("row callable"),
                meanings,
            });
        }
        copier.meter.nodes(original.checked.len())?;
        copier.meter.edges(original.checked.len())?;
        for checked in &original.checked {
            snapshot.0.checked.push(crate::typed::DeclaredExpression {
                origin: copier.origin(&checked.origin)?,
                value: checked.value,
                resolved: Rc::clone(&checked.resolved),
                typed: Rc::clone(&checked.typed).into(),
            });
        }
        Ok(Box::new(snapshot))
    }

    fn record_contract_target(
        &self,
        node: usize,
        target: &hir::Implementation,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.uses.iter().enumerate() {
            charge(0, 0, 1)?;
            if usage.node != node {
                continue;
            }
            let member = &usage.usage.source.member;
            let origin = if member.origin == Origin::This {
                &usage.origin
            } else {
                &member.origin
            };
            let mut matched = false;
            for selected in &self.0.targets {
                let size = |origin: &Origin| match origin {
                    Origin::Host(name) | Origin::File(name) => name.len(),
                    _ => 0,
                };
                charge(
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
                        hir::Implementation::Definition { index: a, .. },
                        hir::Implementation::Definition { index: b, .. },
                    ) => a == b,
                    _ => false,
                };
                if matched {
                    break;
                }
            }
            if matched {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Node(index),
                    operation,
                )?;
            }
        }
        Ok(())
    }

    fn record_dispatch_contracts(
        &self,
        member: usize,
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.rows.iter().enumerate() {
            charge(0, 0, 1)?;
            if usage.dispatch == member {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Row(index),
                    &hir::host::Operation::DynamicRow {
                        dispatch: usage.dispatch,
                        row: usage.row,
                        block,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn record_walked_contracts(
        &self,
        tables: &hir::Tables,
        labels: &[&str],
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.rows.iter().enumerate() {
            let label = tables.dispatch[usage.dispatch].label.as_str();
            let comparisons = label
                .len()
                .checked_add(1)
                .and_then(|n| n.checked_mul(labels.len()))
                .ok_or(crate::meter::RunBound::Work)?;
            charge(
                0,
                0,
                u64::try_from(comparisons)
                    .map_err(|_| crate::meter::RunBound::Work)?
                    .checked_add(1)
                    .ok_or(crate::meter::RunBound::Work)?,
            )?;
            if labels.contains(&label) {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Row(index),
                    &hir::host::Operation::WalkedRow {
                        dispatch: usage.dispatch,
                        row: usage.row,
                        block,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn record_contract_row(
        &self,
        dispatch: usize,
        row: usize,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.rows.iter().enumerate() {
            charge(0, 0, 1)?;
            if usage.dispatch == dispatch && usage.row == row {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Row(index),
                    operation,
                )?;
            }
        }
        Ok(())
    }
}

fn record_contract(
    host_uses: &mut Vec<BodyRecord>,
    meter: Option<&Rc<RunMeter>>,
    charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    reference: hir::host::BodyUse,
    operation: &hir::host::Operation,
) -> Result<(), RunBound> {
    for known in &*host_uses {
        charge(0, 0, 1)?;
        if known.reference == reference
            && crate::capture::same(&known.operation, operation, meter)?
        {
            return Ok(());
        }
    }
    charge(1, 1, 1)?;
    let operation = match meter {
        Some(meter) => Copier {
            meter: alloc::rc::Rc::clone(meter),
        }
        .operation(operation)?,
        None => operation.clone(),
    };
    host_uses.push(hir::host::BodyRecord {
        reference,
        operation,
    });
    Ok(())
}

impl Drop for Host {
    fn drop(&mut self) {
        let tables = &mut self.0;
        for target in &mut tables.targets {
            drain_implementation(core::mem::replace(
                &mut target.target,
                hir::Implementation::Field(0),
            ));
        }
        for usage in &mut tables.uses {
            Forest::drain(&mut usage.callable);
            drop(Forest(core::mem::take(&mut usage.meanings)));
            drain_usage(&mut usage.usage);
        }
        for row in &mut tables.rows {
            Forest::drain(&mut row.callable);
            drop(Forest(core::mem::take(&mut row.meanings)));
            drain_usage(&mut row.usage);
        }
    }
}

fn drain_usage(usage: &mut ContractUse) {
    SourceTypes::drain(&mut usage.callable);
    drop(SourceTypes(core::mem::take(&mut usage.meanings)));
    if let Some(ty) = usage.receiver.take() {
        drop(SourceTypes(alloc::vec![ty]));
    }
}
fn drain_implementation(target: hir::Implementation) {
    match target {
        hir::Implementation::Definition { meanings, .. } => {
            drop(Forest(meanings));
        }
        hir::Implementation::Derived { ty, .. } => {
            drop(Forest(alloc::vec![ty]));
        }
        hir::Implementation::Field(_) | hir::Implementation::Declared(_) => (),
    }
}
pub fn drain_row(row: &mut hir::DispatchRow) {
    Forest::drain(&mut row.ty);
    Forest::drain(&mut row.receiver);
    if let Some(argument) = row.argument.take() {
        drop(Forest(alloc::vec![argument]));
    }
    drain_implementation(core::mem::replace(
        &mut row.target,
        hir::Implementation::Field(0),
    ));
}
fn drain_kind(kind: hir::Kind) {
    use hir::Kind as K;
    match kind {
        K::Convert {
            from,
            to,
            parameter,
            target,
            ..
        } => {
            drop(Forest(alloc::vec![from, to]));
            drop(Predicates(alloc::vec![parameter, target]));
        }
        K::Local { meanings, .. }
        | K::Capture { meanings, .. }
        | K::Definition { meanings, .. } => drop(Forest(meanings)),
        K::Derived { ty, .. }
        | K::Repeat { length: ty, .. }
        | K::Pack { tag: ty, .. }
        | K::Dispatch {
            receiver: hir::Receiver::Meaning(ty),
            ..
        } => drop(Forest(alloc::vec![ty])),
        K::Function { arms, .. } => {
            for arm in arms {
                drop(Patterns(arm.patterns));
            }
        }
        K::Bind { pattern, .. } | K::Lift { pattern, .. } => {
            drop(Patterns(alloc::vec![pattern]));
        }
        K::Cast { from, to, .. } => drop(Forest(alloc::vec![from, to])),
        K::Timing { .. }
        | K::Literal { .. }
        | K::Declared(_)
        | K::Construct { .. }
        | K::Constructor { .. }
        | K::Ordering { .. }
        | K::Field { .. }
        | K::Tuple(_)
        | K::Array(_)
        | K::Dispatch {
            receiver: hir::Receiver::Value(_),
            ..
        }
        | K::Call { .. }
        | K::If { .. }
        | K::Block(_)
        | K::With { .. }
        | K::Pipe { .. }
        | K::Marked { .. }
        | K::Or { .. }
        | K::And { .. }
        | K::Enter { .. } => {}
    }
}
