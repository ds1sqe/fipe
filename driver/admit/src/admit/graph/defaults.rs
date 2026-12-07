//! Default values: the part tree a default call builds, its leaves and schemas,
//! and the default operations the runtime installs.
use super::super::machine;
#[cfg(test)]
use super::source_run::SourceWork;
#[cfg(test)]
use super::CallResult;
use super::{OperandUse, Trace, ValueSource};
use crate::hir;
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::typework;
use alloc::rc::Rc;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq)]
pub(super) struct DefaultSource {
    pub(super) call: usize,
    pub(super) part: Option<usize>,
    pub(super) evidence: machine::DefaultLeafEvidence,
}

pub(super) struct DefaultPart<'a> {
    pub(super) call: usize,
    pub(super) parent: Option<usize>,
    pub(super) schema: Rc<Forest>,
    pub(super) kind: machine::DefaultPartKind,
    pub(super) selected: Option<Rc<(usize, crate::mir::dispatch::Selected)>>,
    pub(super) intrinsic: Option<usize>,
    pub(super) children: Vec<usize>,
    pub(super) context: Option<usize>,
    pub(super) function: Option<(usize, Rc<Forest>)>,
    declaration: Option<usize>,
    invocation: Option<Rc<crate::vm::shape::InvocationShape>>,
    pub(super) global: Option<usize>,
    pub(super) initializer_used: bool,
    pub(super) values: Vec<ValueSource<'a>>,
    pub(super) complete: bool,
    pub(super) source_complete: bool,
}

impl DefaultPart<'_> {
    /// A part of `call` with pending kind and nothing yet attached.
    const fn pending(
        call: usize,
        parent: Option<usize>,
        schema: Rc<Forest>,
    ) -> Self {
        DefaultPart {
            call,
            parent,
            schema,
            kind: machine::DefaultPartKind::Pending,
            selected: None,
            intrinsic: None,
            children: Vec::new(),
            context: None,
            function: None,
            declaration: None,
            invocation: None,
            global: None,
            initializer_used: false,
            values: Vec::new(),
            complete: false,
            source_complete: false,
        }
    }
}

impl<'a> Trace<'a> {
    fn default_part(
        &mut self,
        program: &'a crate::mir::Program,
        call: usize,
        parent: Option<usize>,
        schema: Forest,
        slot: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        use machine::DefaultPartKind as Kind;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let site = self.calls.get(call).ok_or_else(invalid)?.site;
        let ty = schema.0.first().ok_or_else(invalid)?;
        let plan = machine::default_part_plan(
            program,
            self.shapes,
            site,
            ty,
            &self.prelude,
            meter,
            self.prepared,
        )?;
        let (kind, selected, intrinsic, mut parts) = match plan {
            Some(plan) => {
                (plan.kind, plan.selected, plan.intrinsic, plan.parts)
            }
            None => (Kind::Pending, None, None, Forest::default()),
        };
        // Only structural descent can cycle. Written selection precedes this
        // check, since an actual implementation may terminate recursive data.
        let cycle =
            if matches!(kind, Kind::Written | Kind::Leaf(_) | Kind::Pending) {
                false
            } else {
                self.default_cycle(parent, ty, meter)?
            };
        meter.nodes(4)?;
        meter.edges(parts.0.len())?;
        let index = slot.unwrap_or(self.defaults.len());
        let owner = DefaultPart {
            kind: if cycle { Kind::Pending } else { kind },
            selected: selected.map(Rc::new),
            intrinsic,
            ..DefaultPart::pending(call, parent, Rc::new(schema))
        };
        if slot.is_some() {
            self.defaults[index] = owner;
        } else {
            self.defaults.push(owner);
        }
        if cycle {
            return Ok(index);
        }
        if matches!(kind, Kind::Written) {
            self.written_default_target(program, index, meter)?;
        }
        // Children are queued by the owner loop, rather than recursively built.
        // Move their Forest into a flat temporary owner until that loop consumes it.
        meter.nodes(
            parts
                .0
                .len()
                .checked_mul(3)
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?,
        )?;
        meter.edges(parts.0.len())?;
        for ty in parts.0.drain(..) {
            let child = self.defaults.len();
            self.defaults.push(DefaultPart::pending(
                call,
                Some(index),
                Rc::new(Forest(alloc::vec![ty])),
            ));
            self.defaults[index].children.push(child);
        }
        Ok(index)
    }

    /// Whether `parent` or a part above it has a schema type equal to `ty`.
    fn default_cycle(
        &self,
        parent: Option<usize>,
        ty: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let mut prior = parent;
        while let Some(index) = prior {
            meter.work(1)?;
            let ancestor = self.defaults.get(index).ok_or_else(invalid)?;
            if typework::types_equal(&ancestor.schema.0[0], ty, meter)? {
                return Ok(true);
            }
            prior = ancestor.parent;
        }
        Ok(false)
    }

    /// For the written part at `index`, record where its implementation
    /// lives: a definition context, a function, a declaration or a global.
    fn written_default_target(
        &mut self,
        program: &'a crate::mir::Program,
        index: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        use machine::DefaultTarget;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let selected = Rc::clone(
            self.defaults[index].selected.as_ref().ok_or_else(invalid)?,
        );
        if let Some(target) = machine::default_target(
            program,
            self.shapes,
            &selected,
            &self.defaults[index].schema.0[0],
            meter,
        )? {
            match target {
                DefaultTarget::Definition {
                    body,
                    meanings,
                    invocation,
                } => {
                    meter.nodes(2)?;
                    let context = self.insert(
                        body,
                        Rc::new(meanings),
                        Some(ValueSource::DefaultPart(index)),
                        Vec::new(),
                        meter,
                    )?;
                    self.defaults[index].context = Some(context);
                    self.defaults[index].invocation = Some(Rc::new(invocation));
                }
                DefaultTarget::Function {
                    body,
                    meanings,
                    invocation,
                } => {
                    meter.nodes(2)?;
                    self.defaults[index].function =
                        Some((body, Rc::new(meanings)));
                    self.defaults[index].invocation = Some(Rc::new(invocation));
                }
                DefaultTarget::Declared {
                    declaration,
                    invocation,
                } => {
                    meter.nodes(1)?;
                    self.defaults[index].declaration = Some(declaration);
                    self.defaults[index].invocation = Some(Rc::new(invocation));
                }
                DefaultTarget::Global {
                    definition,
                    context,
                    invocation,
                } => {
                    self.defaults[index].global = Some(definition);
                    self.defaults[index].invocation = Some(Rc::new(invocation));
                    if let Some((body, meanings)) = context {
                        meter.nodes(1)?;
                        let context = self.insert(
                            body,
                            Rc::new(meanings),
                            Some(ValueSource::DefaultPart(index)),
                            Vec::new(),
                            meter,
                        )?;
                        self.defaults[index].context = Some(context);
                    }
                }
            }
        }
        Ok(())
    }

    /// Build the flat default part tree of `call`'s output; returns its root.
    fn build_default(
        &mut self,
        program: &'a crate::mir::Program,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let owner = &self.calls[call];
        let schema = machine::default_output_type(
            program,
            self.shapes,
            owner.site,
            &self.contexts[owner.context].meanings.0,
            &owner.shape,
            meter,
            self.prepared,
        )?;
        let root =
            self.default_part(program, call, None, schema, None, meter)?;
        let mut cursor = root + 1;
        while cursor < self.defaults.len() {
            // Placeholder children keep occurrence identity while the same
            // flat builder processes arbitrary structural depth.
            let parent = self.defaults[cursor].parent;
            let schema =
                typework::copy_type(&self.defaults[cursor].schema.0[0], meter)?;
            self.default_part(
                program,
                call,
                parent,
                schema,
                Some(cursor),
                meter,
            )?;
            cursor += 1;
        }
        Ok(root)
    }
    pub(super) fn default_root(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, bool, Vec<usize>), RunError> {
        use machine::DefaultPartKind as Kind;
        let mut root = None;
        for (index, part) in self.defaults.iter().enumerate() {
            meter.work(1)?;
            if part.call == call && part.parent.is_none() {
                root = Some(index);
                break;
            }
        }
        let root = if let Some(root) = root {
            root
        } else {
            self.build_default(program, call, meter)?
        };
        meter.nodes(1)?;
        let mut targets = Vec::new();
        for index in (root..self.defaults.len()).rev() {
            meter.work(1)?;
            if self.defaults[index].call != call {
                continue;
            }
            let mut ready = match self.defaults[index].kind {
                Kind::Pending => false,
                Kind::Leaf(_) => {
                    self.defaults[index].intrinsic.is_none()
                        || self.prepared.is_some()
                }
                Kind::Written => {
                    self.defaults[index].function.is_some()
                        || self.defaults[index].declaration.is_some()
                }
                _ => true,
            };
            let mut source_ready = ready;
            if let Some(definition) = self.defaults[index].global {
                let owner = &self.calls[call];
                let site = owner.site;
                let context = owner.context;
                let before =
                    program.bodies[site.0].blocks[site.1].statements.len();
                self.defaults[index].initializer_used = false;
                let (values, complete) = self.sources(
                    program,
                    references,
                    OperandUse {
                        default: Some(index),
                        context,
                        block: site.1,
                        before,
                        operand: crate::mir::Operand::Global(definition),
                        fields: Vec::new(),
                    },
                    meter,
                )?;
                for value in values {
                    self.default_value(index, value, meter)?;
                }
                source_ready = complete;
                ready = complete || self.defaults[index].initializer_used;
                if let Some(context) = self.defaults[index].context {
                    // The actual unset initializer must enter; an initialized
                    // slot instead returns its stored value without applying it.
                    if self.defaults[index].values.iter().any(|source| {
                        matches!(source,
                        ValueSource::DefaultPart(part) if *part == index)
                    }) {
                        ready = false;
                    }
                    if self.defaults[index].initializer_used {
                        meter.edges(1)?;
                        targets.push(context);
                    }
                }
            } else if let Some(context) = self.defaults[index].context {
                meter.edges(1)?;
                targets.push(context);
                let (values, complete) =
                    self.return_sources(program, references, context, meter)?;
                for value in values {
                    self.default_value(index, value, meter)?;
                }
                source_ready = complete;
                ready = true;
            }
            if self.defaults[index].declaration.is_some() {
                source_ready = false;
            }
            for child in &self.defaults[index].children {
                meter.work(1)?;
                ready &= self.defaults[*child].complete;
                if !matches!(self.defaults[index].kind, Kind::Array(0)) {
                    source_ready &= self.defaults[*child].source_complete;
                }
            }
            self.defaults[index].complete = ready;
            self.defaults[index].source_complete = source_ready;
        }
        Ok((root, self.defaults[root].complete, targets))
    }

    fn default_value(
        &mut self,
        part: usize,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.defaults[part].values.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !self.defaults[part].values.contains(&source) {
            meter.edges(1)?;
            self.defaults[part].values.push(source);
        }
        Ok(())
    }

    pub(super) fn default_facts(
        &self,
        meter: &RunMeter,
    ) -> Result<(usize, usize, usize, usize), RunError> {
        let mut values = 0usize;
        let mut ready = 0usize;
        let mut sources = 0usize;
        for part in &self.defaults {
            meter.work(1)?;
            values = values
                .checked_add(part.values.len())
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            ready = ready
                .checked_add(usize::from(part.complete))
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            sources = sources
                .checked_add(usize::from(part.source_complete))
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
        }
        Ok((self.defaults.len(), values, ready, sources))
    }

    #[cfg(test)]
    pub(super) fn default_snapshot(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<DefaultPart<'a>>, RunError> {
        meter.nodes(1)?;
        meter.edges(self.defaults.len())?;
        let mut parts = Vec::new();
        for part in &self.defaults {
            meter.nodes(3)?;
            meter.edges(part.children.len() + part.values.len())?;
            meter.work(
                u64::try_from(part.children.len() + part.values.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            parts.push(DefaultPart {
                call: part.call,
                parent: part.parent,
                schema: Rc::clone(&part.schema),
                kind: part.kind,
                selected: part.selected.as_ref().map(Rc::clone),
                intrinsic: part.intrinsic,
                children: part.children.clone(),
                context: part.context,
                function: part
                    .function
                    .as_ref()
                    .map(|(body, meanings)| (*body, Rc::clone(meanings))),
                declaration: part.declaration,
                invocation: part.invocation.as_ref().map(Rc::clone),
                global: part.global,
                initializer_used: part.initializer_used,
                values: part.values.clone(),
                complete: part.complete,
                source_complete: part.source_complete,
            });
        }
        Ok(parts)
    }
    pub(in super::super) const fn default_operations(&self) -> usize {
        self.defaults.len()
    }

    pub(in super::super) fn default_operation(
        &self,
        index: usize,
        meter: &RunMeter,
    ) -> Result<
        Option<(usize, usize, &crate::vm::shape::InvocationShape)>,
        RunError,
    > {
        meter.work(1)?;
        let Some(part) = self.defaults.get(index) else {
            return Ok(None);
        };
        Ok(part.intrinsic.or(part.declaration).map(|declaration| {
            (
                part.call,
                declaration,
                part.invocation
                    .as_deref()
                    .unwrap_or_else(|| self.calls[part.call].shape.as_ref()),
            )
        }))
    }

    pub(super) fn default_leaf_schema(
        &self,
        source: DefaultSource,
        meter: &RunMeter,
    ) -> Result<(&hir::Type, bool), RunError> {
        meter.work(1)?;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let call = self.calls.get(source.call).ok_or_else(invalid)?;
        if let Some(index) = source.part {
            let part = self
                .defaults
                .get(index)
                .filter(|part| part.call == source.call)
                .ok_or_else(invalid)?;
            Ok((
                &part.schema.0[0],
                part.complete && part.source_complete && call.complete,
            ))
        } else {
            Ok((call.shape.result(), call.complete))
        }
    }

    #[cfg(test)]
    pub(in super::super) fn default_pre_reply_sources(
        &mut self,
        call: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, bool, bool), RunError> {
        let mut root = None;
        for (index, part) in self.defaults.iter().enumerate() {
            meter.work(1)?;
            if part.call == call && part.parent.is_none() {
                root = Some(index);
                break;
            }
        }
        let source = ValueSource::DefaultPart(root.ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?);
        let returned = self.source_work(
            program,
            references,
            SourceWork::Emit {
                source,
                fields: Vec::new(),
                goal: 0,
            },
            meter,
        )?;
        let preflight =
            self.preflight_source(source, program, references, meter)?;
        Ok((returned.values.len(), returned.complete, preflight))
    }

    #[cfg(test)]
    pub(in super::super) fn default_intrinsic(
        &self,
        index: usize,
        meter: &RunMeter,
    ) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let call = self.calls.get(index).ok_or_else(invalid)?;
        let mut selected = None;
        for result in &call.results {
            meter.work(1)?;
            if let CallResult::DefaultLeaf(source) = result {
                if source.call != index {
                    return Err(invalid());
                }
                if let Some(declaration) = source.evidence.intrinsic {
                    if source.evidence.selected.is_none() {
                        return Err(invalid());
                    }
                    if selected.is_some_and(|prior| prior != declaration) {
                        return Err(invalid());
                    }
                    selected = Some(declaration);
                }
            }
        }
        for part in &self.defaults {
            meter.work(1)?;
            if part.call == index {
                if let Some(declaration) = part.intrinsic {
                    if selected.is_some_and(|prior| prior != declaration) {
                        return Err(invalid());
                    }
                    selected = Some(declaration);
                }
            }
        }
        Ok(selected)
    }
}
