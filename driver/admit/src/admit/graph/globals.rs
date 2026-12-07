//! What a read of a global sees: main's stores, an initializer's stores, calls
//! that keep it, and readers that may run before main stores it.
use super::super::machine;
use super::{CallResult, EnteredBy, Trace};
use crate::hir::Derived;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// Main's run context and the stores of one global in main: (block,
/// statement, stored value) each.
pub(super) type MainStores = (usize, Vec<(usize, usize, crate::mir::Operand)>);

impl Trace<'_> {
    /// Main's run context and each store of global `definition` in main,
    /// as (block, statement, value), when this run's main stores it on every
    /// path to its return and it has no initializer body: then nothing but
    /// main writes it. `None` otherwise, or outside a run.
    pub(super) fn stored_by_main(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        if self.prepared.is_none()
            || program.globals.get(definition).copied().flatten().is_some()
        {
            return Ok(None);
        }
        let mut main = None;
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if context.body == program.main
                && context.entered_by == Some(EnteredBy::Run)
                && context.origin.is_none()
                && context.arguments.is_empty()
            {
                main = Some(index);
                break;
            }
        }
        let Some(main) = main else {
            return self.stored_by_initializer(program, definition, meter);
        };
        self.stores_in_entry(program, main, definition, meter)
    }

    fn stored_by_initializer(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        if !self
            .prepared
            .is_some_and(machine::PreparedProgram::retained)
        {
            return Ok(None);
        }
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if context.entered_by != Some(EnteredBy::Run)
                || context.origin.is_some()
                || !context.arguments.is_empty()
            {
                continue;
            }
            meter.work(
                u64::try_from(program.inits.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if program.inits.iter().any(|(_, body)| *body == context.body) {
                if let Some(stores) =
                    self.stores_in_entry(program, index, definition, meter)?
                {
                    return Ok(Some(stores));
                }
            }
        }
        Ok(None)
    }

    fn stores_in_entry(
        &self,
        program: &crate::mir::Program,
        main: usize,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        use crate::mir::{Statement, Terminator};
        let body =
            program
                .bodies
                .get(self.contexts[main].body)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                })?;
        let mut stores = Vec::new();
        for (block, current) in body.blocks.iter().enumerate() {
            for (statement, kind) in current.statements.iter().enumerate() {
                meter.work(1)?;
                if let Statement::Store {
                    definition: stored,
                    value,
                } = kind
                {
                    if *stored == definition {
                        meter.edges(1)?;
                        stores.push((block, statement, *value));
                    }
                }
            }
        }
        // A return reached from the entry without passing a store would
        // leave the global unset.
        meter.nodes(1)?;
        meter.edges(body.blocks.len())?;
        let mut seen = alloc::vec![false; body.blocks.len()];
        let mut pending = alloc::vec![0usize];
        while let Some(block) = pending.pop() {
            meter.work(
                u64::try_from(stores.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?
                    .saturating_add(1),
            )?;
            if core::mem::replace(
                seen.get_mut(block).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?,
                true,
            ) || stores.iter().any(|store| store.0 == block)
            {
                continue;
            }
            match &body.blocks[block].terminator {
                Terminator::Return => return Ok(None),
                Terminator::Goto(target) | Terminator::Call { target, .. } => {
                    pending.push(*target);
                }
                Terminator::Switch {
                    cases, otherwise, ..
                } => {
                    meter.work(
                        u64::try_from(cases.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    pending.extend(cases.iter().map(|case| case.1));
                    pending.extend(*otherwise);
                }
                Terminator::Test { pass, fail, .. } => {
                    pending.push(*pass);
                    pending.push(*fail);
                }
                Terminator::Unreachable => (),
            }
        }
        Ok((!stores.is_empty()).then_some((main, stores)))
    }

    /// A context that reads a global as main stored it but may run before
    /// main returns: one reachable from main or a module init, or from a
    /// callable root, through the edges `first_incomplete` follows. Code
    /// reached only from main's result applied to the input runs after
    /// main returned, with each such global stored.
    pub(super) fn early_stored_read(
        &self,
        retained_roots: bool,
        meter: &RunMeter,
    ) -> Result<Option<usize>, RunError> {
        if self.stored_reads.is_empty() {
            return Ok(None);
        }
        meter.nodes(1)?;
        meter.edges(self.contexts.len())?;
        let mut early: Vec<bool> = Vec::with_capacity(self.contexts.len());
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(
                u64::try_from(self.applied.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            early.push(
                context.entered_by == Some(EnteredBy::Run)
                    && !self.applied.contains(&index),
            );
        }
        for &root in &self.roots {
            meter.work(1)?;
            if !retained_roots {
                continue;
            }
            if self
                .prepared
                .is_some_and(machine::PreparedProgram::retained)
            {
                meter.work(
                    u64::try_from(self.applied.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if self.applied.contains(&root) {
                    continue;
                }
            }
            early[root] = true;
        }
        let mut progress = true;
        while progress {
            progress = false;
            for call in &self.calls {
                meter.work(1)?;
                if !early[call.context] {
                    continue;
                }
                for &target in &call.targets {
                    meter.work(1)?;
                    progress |= !core::mem::replace(&mut early[target], true);
                }
            }
            for &(owner, target) in
                self.guard_entries.iter().chain(&self.global_entries)
            {
                meter.work(1)?;
                if early[owner] {
                    progress |= !core::mem::replace(&mut early[target], true);
                }
            }
        }
        for &reader in &self.stored_reads {
            meter.work(1)?;
            if early[reader] {
                return Ok(Some(reader));
            }
        }
        Ok(None)
    }

    fn preserved_global_initializers(
        &self,
        program: &crate::mir::Program,
        site: (usize, usize),
        definition: usize,
        pending: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        if let Some((prepared, machine)) = self.prepared.zip(self.machine) {
            let mut ready = true;
            prepared.visit_global_entries(
                machine,
                site,
                meter,
                |target, _| {
                    // Prospective live state does not establish a reaching Store.
                    if program.globals.get(definition) == Some(&Some(target)) {
                        ready = false;
                        return Ok(());
                    }
                    let mut found = false;
                    for (index, candidate) in self.contexts.iter().enumerate() {
                        meter.work(1)?;
                        if candidate.body == target {
                            found = true;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            pending.push(index);
                        }
                    }
                    ready &= found;
                    Ok(())
                },
            )?;
            Ok(ready)
        } else {
            // No authenticated prospective initializer owner is available.
            for global in &program.globals {
                meter.work(1)?;
                if global.is_some() {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }

    // Follow established execution edges before carrying a global source
    // through a call; unresolved writes cannot preserve its earlier value.
    #[expect(
        clippy::too_many_lines,
        reason = "one worklist over execution edges and the writes they reach"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn call_preserves_global(
        &self,
        program: &crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        definition: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use crate::mir::{Callee, Rvalue, Statement, Terminator};
        fn push(
            queue: &mut Vec<usize>,
            context: usize,
            meter: &RunMeter,
        ) -> Result<(), RunError> {
            meter.nodes(1)?;
            meter.edges(1)?;
            queue.push(context);
            Ok(())
        }
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        meter.nodes(2)?;
        let mut queue = Vec::new();
        let mut seen = Vec::new();
        let first = self.calls.get(call).ok_or_else(invalid)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        let mut calls = alloc::vec![call];
        // Selected admission jobs may execute before the body itself.
        for &(owner, target) in &self.guard_entries {
            meter.work(1)?;
            if owner == first.context {
                push(&mut queue, target, meter)?;
            }
        }
        loop {
            while let Some(index) = calls.pop() {
                meter.work(1)?;
                let call = self.calls.get(index).ok_or_else(invalid)?;
                let block = program
                    .bodies
                    .get(call.site.0)
                    .and_then(|body| body.blocks.get(call.site.1))
                    .ok_or_else(invalid)?;
                let Terminator::Call { callee, .. } = &block.terminator else {
                    return Err(invalid());
                };
                // Arguments can trigger a lazy initializer before body entry.
                if !self.preserved_global_initializers(
                    program, call.site, definition, &mut queue, meter,
                )? {
                    return Ok(false);
                }
                if matches!(callee, Callee::Host(_)) {
                    continue;
                }
                if let Callee::Native(declaration) = callee {
                    let callback =
                        machine::native_callback(program, *declaration, meter)?;
                    // A complete call has entered every row it can run:
                    // callbacks and `sort`'s `cmp` rows in
                    // `native_callback_application`, walked, member and
                    // `read` rows in `native_walk_rows`. Those rows are
                    // its targets; the worklist below visits each.
                    let closed = callback.is_some()
                        || !matches!(
                            machine::native_members(
                                program,
                                *declaration,
                                &call.shape,
                                meter,
                            )?,
                            machine::NativeMembers::Unmodeled
                        );
                    if call.complete && closed {
                        // These operations write no globals themselves. Their
                        // actual callback and guard/initializer effects remain
                        // in the same selected-target worklist below.
                        for &target in &call.targets {
                            push(&mut queue, target, meter)?;
                        }
                        continue;
                    }
                }
                if matches!(
                    callee,
                    Callee::Derived {
                        kind: Derived::Default,
                        ..
                    }
                ) && call.complete
                {
                    let mut closed = !call.results.is_empty();
                    for result in &call.results {
                        meter.work(1)?;
                        closed &= matches!(result, CallResult::DefaultLeaf(source)
                            if source.call == index && source.evidence.intrinsic.is_none());
                    }
                    let mut composite = false;
                    for result in &call.results {
                        meter.work(1)?;
                        if let CallResult::DefaultPart(part) = result {
                            let part =
                                self.defaults.get(*part).ok_or_else(invalid)?;
                            composite |= part.call == index && part.complete;
                        }
                    }
                    if closed || composite {
                        for &target in &call.targets {
                            push(&mut queue, target, meter)?;
                        }
                        continue;
                    }
                }

                if !matches!(
                    callee,
                    Callee::Body(_)
                        | Callee::Value(_)
                        | Callee::Dispatch { .. }
                ) || !call.complete
                    || (call.targets.is_empty() && call.results.is_empty())
                {
                    return Ok(false);
                }
                for &target in &call.targets {
                    meter.work(1)?;
                    push(&mut queue, target, meter)?;
                }
            }
            let Some(context) = queue.pop() else {
                return Ok(true);
            };
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if seen.contains(&context) {
                continue;
            }
            meter.nodes(1)?;
            seen.push(context);
            let body = self.contexts.get(context).ok_or_else(invalid)?.body;
            for &(owner, target) in &self.guard_entries {
                meter.work(1)?;
                if owner == context {
                    push(&mut queue, target, meter)?;
                }
            }
            for &(current, block_index) in references {
                meter.work(1)?;
                if current != body {
                    continue;
                }
                let block = program
                    .bodies
                    .get(body)
                    .and_then(|body| body.blocks.get(block_index))
                    .ok_or_else(invalid)?;
                for statement in &block.statements {
                    meter.work(1)?;
                    match statement {
                        Statement::Store {
                            definition: written,
                            ..
                        } if *written == definition => return Ok(false),
                        Statement::Assign(_, Rvalue::Native { .. }) => {
                            return Ok(false)
                        }
                        _ => (),
                    }
                }
                if !matches!(block.terminator, Terminator::Call { .. })
                    && !self.preserved_global_initializers(
                        program,
                        (body, block_index),
                        definition,
                        &mut queue,
                        meter,
                    )?
                {
                    return Ok(false);
                }
                match &block.terminator {
                    Terminator::Call { .. } => {
                        let mut found = false;
                        for (index, call) in self.calls.iter().enumerate() {
                            meter.work(1)?;
                            if call.context == context
                                && call.site == (body, block_index)
                            {
                                found = true;
                                meter.nodes(1)?;
                                meter.edges(1)?;
                                calls.push(index);
                            }
                        }
                        if !found {
                            return Ok(false);
                        }
                    }
                    Terminator::Test { .. } => return Ok(false),
                    _ => (),
                }
            }
        }
    }
}
