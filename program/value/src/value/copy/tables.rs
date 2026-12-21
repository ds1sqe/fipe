//! Metered copies of indexed HIR tables and constants, with iterative cleanup.
use super::{Copier, Patterns};
use crate::hir::{
    self,
    owned::{Forest, Predicates},
};
use crate::meter::RunBound;
use crate::value::typework;
use alloc::{boxed::Box, rc::Rc, vec::Vec};

impl Copier {
    pub fn meaning(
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
    pub fn slot(&self, slot: &hir::Slot) -> Result<hir::Slot, RunBound> {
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
    pub fn node(&self, node: &hir::Node) -> Result<hir::Node, RunBound> {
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

    /// Every actual indexed table is copied; no public Tables clone or borrowed
    /// mutable producer context can become executable snapshot authority.
    pub fn tables(
        &self,
        original: &hir::Tables,
    ) -> Result<hir::Tables, RunBound> {
        self.meter.nodes(1)?;
        let mut snapshot = TableCopy(hir::Tables::default());
        snapshot.0.has_resources = original.has_resources;
        snapshot.0.prelude_namespace = original.prelude_namespace;
        snapshot.0.entry_namespace = original.entry_namespace;
        self.copy_instantiations(original, &mut snapshot)?;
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
        self.copy_dispatch(original, &mut snapshot)?;
        self.copy_definitions(original, &mut snapshot)?;
        self.copy_declarations(original, &mut snapshot)?;
        self.copy_modules(original, &mut snapshot)?;
        self.copy_tests(original, &mut snapshot)?;
        self.copy_entries(original, &mut snapshot)?;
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

    fn copy_instantiations(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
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
        Ok(())
    }

    fn copy_dispatch(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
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
        Ok(())
    }

    fn copy_definitions(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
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
        Ok(())
    }

    fn copy_declarations(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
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
        Ok(())
    }

    fn copy_modules(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
        for module in &original.modules {
            self.meter.nodes(1)?;
            snapshot.0.modules.push(hir::Module {
                namespace: module.namespace,
                label: self.text(&module.label)?,
                lines: self.scalars(&module.lines)?,
            });
        }
        Ok(())
    }

    fn copy_tests(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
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
        Ok(())
    }

    fn copy_entries(
        &self,
        original: &hir::Tables,
        snapshot: &mut TableCopy,
    ) -> Result<(), RunBound> {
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
        Ok(())
    }
}

#[derive(Default)]
pub struct Constants(pub Vec<hir::Constant>);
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

enum ConstantJob<'a> {
    Read(&'a hir::Constant),
    Finish(&'a hir::Constant, usize),
}

impl Copier {
    fn constant(
        &self,
        root: &hir::Constant,
    ) -> Result<hir::Constant, RunBound> {
        self.meter.edges(1)?;
        let mut pending = alloc::vec![ConstantJob::Read(root)];
        let mut done = Constants::default();
        while let Some(job) = pending.pop() {
            self.meter.work(1)?;
            match job {
                ConstantJob::Read(constant) => {
                    self.read_constant(constant, &mut pending, &mut done)?;
                }
                ConstantJob::Finish(constant, count) => {
                    finish_constant(constant, count, &mut done);
                }
            }
        }
        Ok(done.0.pop().expect("one copied constant"))
    }

    fn read_constant<'a>(
        &self,
        constant: &'a hir::Constant,
        pending: &mut Vec<ConstantJob<'a>>,
        done: &mut Constants,
    ) -> Result<(), RunBound> {
        self.meter.nodes(1)?;
        match constant {
            hir::Constant::Unit => done.0.push(hir::Constant::Unit),
            hir::Constant::Integer {
                negative,
                magnitude,
            } => {
                self.meter.work(
                    u64::try_from(magnitude.bit_length().div_ceil(64))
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
                    parts.len().checked_add(1).ok_or(RunBound::Edges)?,
                )?;
                pending.push(ConstantJob::Finish(constant, parts.len()));
                pending.extend(parts.iter().rev().map(ConstantJob::Read));
            }
            hir::Constant::Packed { value, .. } => {
                self.meter.edges(2)?;
                pending.push(ConstantJob::Finish(constant, 1));
                pending.push(ConstantJob::Read(value));
            }
        }
        Ok(())
    }
}

fn finish_constant(
    constant: &hir::Constant,
    count: usize,
    done: &mut Constants,
) {
    let mut parts = Constants(done.0.split_off(done.0.len() - count));
    let constant = match constant {
        hir::Constant::Sequence(_) => {
            hir::Constant::Sequence(core::mem::take(&mut parts.0))
        }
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
        hir::Constant::Packed { source, target, .. } => hir::Constant::Packed {
            source: Rc::clone(source),
            target: Rc::clone(target),
            value: Box::new(parts.0.pop().expect("packed constant payload")),
        },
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

/// Own partially built tables until every fallible reservation succeeds.
/// Any failed deep copy destroys its accumulated recursive syntax iteratively.
pub struct TableCopy(pub hir::Tables);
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

pub fn drain_implementation(target: hir::Implementation) {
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
