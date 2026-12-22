//! What a read of a global sees: main's stores, an initializer's stores, calls
//! that keep it, and readers that may run before main stores it.
use super::super::machine;
use super::{invalid, Call, CallResult, EnteredBy, Trace};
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
            return Ok(None);
        };
        self.stores_in_entry(program, main, definition, meter)
    }

    /// The run context of the module init that stores global `definition`,
    /// and its stores there, as [`Self::stored_by_main`] gives main's, when
    /// that init runs in this run. The slot is empty until then, as the
    /// machine forgets what an init that did not end stored, and a read of
    /// an empty slot ends the run.
    pub(super) fn stored_by_module(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        let Some(init) = Self::module_init(program, definition, meter)? else {
            return Ok(None);
        };
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if context.body == init {
                return self.stores_in_entry(program, index, definition, meter);
            }
        }
        Ok(None)
    }

    /// The init body of the module that holds global `definition`, if a
    /// module does. No other code stores such a global.
    pub(super) fn module_init(
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<usize>, RunError> {
        let tables = program.tables.borrow();
        let holder = tables
            .definitions
            .get(definition)
            .ok_or_else(invalid)?
            .namespace;
        for &(module, init) in &program.inits {
            meter.work(1)?;
            let module = tables.modules.get(module).ok_or_else(invalid)?;
            if module.namespace == holder {
                return Ok(Some(init));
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
    pub(super) fn call_preserves_global(
        &self,
        program: &crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        definition: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.nodes(2)?;
        let mut walk = GlobalWalk {
            contexts: Vec::new(),
            calls: Vec::new(),
        };
        let mut seen = Vec::new();
        let first = self.calls.get(call).ok_or_else(invalid)?;
        walk.queue_call(call, meter)?;
        // Selected admission jobs may execute before the body itself.
        for &(owner, target) in &self.guard_entries {
            meter.work(1)?;
            if owner == first.context {
                walk.enter(target, meter)?;
            }
        }
        loop {
            while let Some(index) = walk.calls.pop() {
                meter.work(1)?;
                if !self.call_keeps_global(
                    &mut walk, index, definition, program, meter,
                )? {
                    return Ok(false);
                }
            }
            let Some(context) = walk.contexts.pop() else {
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
            if !self.context_keeps_global(
                &mut walk, context, definition, program, references, meter,
            )? {
                return Ok(false);
            }
        }
    }

    /// Whether call `index` keeps global `definition`: its argument
    /// initializers keep it and its callee runs only targets it queues.
    fn call_keeps_global(
        &self,
        walk: &mut GlobalWalk,
        index: usize,
        definition: usize,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use crate::mir::{Callee, Terminator};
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
            program,
            call.site,
            definition,
            &mut walk.contexts,
            meter,
        )? {
            return Ok(false);
        }
        if matches!(callee, Callee::Host(_)) {
            return Ok(true);
        }
        if let Callee::Native(declaration) = callee {
            if native_closed(program, *declaration, call, meter)? {
                // These operations write no globals themselves. Their
                // actual callback and guard/initializer effects are
                // entered here into the caller's worklist, which visits
                // each.
                for &target in &call.targets {
                    walk.enter(target, meter)?;
                }
                return Ok(true);
            }
        }
        if matches!(
            callee,
            Callee::Derived {
                kind: Derived::Default,
                ..
            }
        ) && call.complete
            && self.default_closed(index, call, meter)?
        {
            for &target in &call.targets {
                walk.enter(target, meter)?;
            }
            return Ok(true);
        }

        if !matches!(
            callee,
            Callee::Body(_) | Callee::Value(_) | Callee::Dispatch { .. }
        ) || !call.complete
            || (call.targets.is_empty() && call.results.is_empty())
        {
            return Ok(false);
        }
        for &target in &call.targets {
            meter.work(1)?;
            walk.enter(target, meter)?;
        }
        Ok(true)
    }

    /// Whether complete default call `index` is built from its own leaves
    /// or from a complete part of its own.
    fn default_closed(
        &self,
        index: usize,
        call: &Call,
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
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
                let part = self.defaults.get(*part).ok_or_else(invalid)?;
                composite |= part.call == index && part.complete;
            }
        }
        Ok(closed || composite)
    }

    /// Whether context `context` keeps global `definition`: its blocks
    /// store nothing to it, assign no native result, run no test, and run
    /// only initializers and calls it queues.
    fn context_keeps_global(
        &self,
        walk: &mut GlobalWalk,
        context: usize,
        definition: usize,
        program: &crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use crate::mir::{Rvalue, Statement, Terminator};
        let body = self.contexts.get(context).ok_or_else(invalid)?.body;
        for &(owner, target) in &self.guard_entries {
            meter.work(1)?;
            if owner == context {
                walk.enter(target, meter)?;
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
                    &mut walk.contexts,
                    meter,
                )?
            {
                return Ok(false);
            }
            match &block.terminator {
                Terminator::Call { .. } => {
                    if !self.queue_site_calls(
                        walk,
                        context,
                        (body, block_index),
                        meter,
                    )? {
                        return Ok(false);
                    }
                }
                Terminator::Test { .. } => return Ok(false),
                _ => (),
            }
        }
        Ok(true)
    }

    /// Queue the trace's calls at call site `site` in context `context`;
    /// `false` when there is none.
    fn queue_site_calls(
        &self,
        walk: &mut GlobalWalk,
        context: usize,
        site: (usize, usize),
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        let mut found = false;
        for (index, call) in self.calls.iter().enumerate() {
            meter.work(1)?;
            if call.context == context && call.site == site {
                found = true;
                walk.queue_call(index, meter)?;
            }
        }
        Ok(found)
    }
}

/// The contexts and calls that may run during a call whose effect on a
/// global is being walked, still to visit.
struct GlobalWalk {
    contexts: Vec<usize>,
    calls: Vec<usize>,
}

impl GlobalWalk {
    /// Queue context `context` to visit.
    fn enter(
        &mut self,
        context: usize,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        meter.nodes(1)?;
        meter.edges(1)?;
        self.contexts.push(context);
        Ok(())
    }

    /// Queue call `index` to visit.
    fn queue_call(
        &mut self,
        index: usize,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        meter.nodes(1)?;
        meter.edges(1)?;
        self.calls.push(index);
        Ok(())
    }
}

/// Whether native call `call` of `declaration` is complete and has entered
/// every row it can run, so that its targets are all it runs.
fn native_closed(
    program: &crate::mir::Program,
    declaration: usize,
    call: &Call,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunError> {
    let callback = machine::native_callback(program, declaration, meter)?;
    // A complete call has entered every row it can run:
    // callbacks and `sort`'s `cmp` rows in
    // `native_callback_application`, walked, member and
    // `read` rows in `native_walk_rows`. Those rows are
    // its targets; the caller's worklist visits each.
    let closed = callback.is_some()
        || !matches!(
            machine::native_members(program, declaration, &call.shape, meter)?,
            machine::NativeMembers::Unmodeled
        );
    Ok(call.complete && closed)
}
