//! Export, import, capture and restoration of a machine environment.

use super::machine::{
    prepare_root, program_generation_references, transfer_dependencies,
    transfer_global, transfer_pending_initializers, transfer_shapes,
    transfer_value_generations, PreparedProgram, ReferenceOrigins,
};
use super::{
    proof::RetainedProof, Catalog, CheckedMachine, Executable, Installed,
    Offers, RunError, RunLimits, RunMeter, Value,
};
use crate::meter::{transfer::TransferMeter, Locator};
use alloc::{rc::Rc, vec::Vec};

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    pub(in super::super) fn transfer_run(
        &self,
        root: &Value,
        coverage: super::super::transfer::source::Coverage,
        meter: &mut TransferMeter,
    ) -> Result<super::super::transfer::source::Run, super::TransferError> {
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let state =
            super::machine::transfer_state(&self.machine, &coverage, meter)?;
        let mut owners = Vec::new();
        meter.grow(&mut owners, installed.bodies.len())?;
        for owner in &installed.bodies {
            meter.edges(1)?;
            owners.push(Rc::clone(owner));
        }
        meter.edges(3)?;
        Ok(super::super::transfer::source::Run {
            program: state.program,
            shapes: state.shapes,
            owners,
            root: root.clone(),
            globals: state.globals,
            initialized: state.initialized,
            coverage,
            catalog: Rc::clone(&installed.catalog),
            code: Rc::clone(&installed.code.0),
        })
    }

    pub(in super::super) fn transfer_export(
        &self,
        root: &Value,
        origin: &Executable,
        joining: bool,
        meter: &mut TransferMeter,
    ) -> Result<super::super::transfer::source::Run, super::TransferError> {
        meter.observe(|meter| {
            self.transfer_export_using(root, origin, joining, meter)
        })
    }

    fn transfer_export_using(
        &self,
        root: &Value,
        origin: &Executable,
        joining: bool,
        meter: &mut TransferMeter,
    ) -> Result<super::super::transfer::source::Run, super::TransferError> {
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        if !Rc::ptr_eq(&origin.0.owner, &installed.code.0.owner) {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            }
            .into());
        }
        let run_meter = Rc::clone(meter.run());
        let latest = origin
            .0
            .owner
            .latest(&run_meter)?
            .ok_or(RunError::MissingProducer)?;
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        transfer_value_generations(
            program,
            transfer_shapes(&self.machine),
            root,
            &origin.0.catalog,
            &latest,
            &run_meter,
        )?;
        let mut modules = Vec::new();
        meter.grow(&mut modules, program.tables.borrow().modules.len())?;
        modules.resize(program.tables.borrow().modules.len(), false);
        let mut selected_globals = Vec::new();
        meter.grow(
            &mut selected_globals,
            program.tables.borrow().definitions.len(),
        )?;
        selected_globals
            .resize(program.tables.borrow().definitions.len(), false);
        let mut selection = ExportSelection {
            program,
            latest: &latest,
            run_meter: &run_meter,
            modules,
            selected_globals,
            bodies: Vec::new(),
        };
        loop {
            meter.work(1)?;
            let prepared = prepare_root(
                &self.machine,
                &installed.code,
                &installed.bodies,
                &installed.catalog,
                &selection.modules,
                &run_meter,
            )?;

            let roots = self
                .export_roots(root, installed, &prepared, &selection, meter)?;
            let expanded = self.trace_export(
                installed,
                &prepared,
                &roots,
                &mut selection,
                joining,
                meter,
            )?;
            let (coverage, expanded) = self.expand_export(
                installed,
                &prepared,
                &mut selection,
                expanded,
                meter,
            )?;
            if !expanded {
                return self.transfer_run(root, coverage, meter);
            }
        }
    }

    fn export_roots<'a>(
        &'a self,
        root: &'a Value,
        installed: &Installed<'handler, H, R>,
        prepared: &PreparedProgram,
        selection: &ExportSelection<'_>,
        meter: &TransferMeter,
    ) -> Result<super::graph::InputRoots<'a>, super::TransferError> {
        let program = selection.program;
        let run_meter = selection.run_meter;
        let mut roots = super::graph::InputRoots::retained(
            root,
            &program.tables.borrow(),
            run_meter,
        )?;
        for (index, selected) in selection.selected_globals.iter().enumerate() {
            meter.work(1)?;
            if !selected {
                continue;
            }
            if let Some(value) = transfer_global(&self.machine, index) {
                transfer_value_generations(
                    program,
                    prepared.shapes(),
                    value,
                    &installed.catalog,
                    selection.latest,
                    run_meter,
                )?;
                roots.callables.extend(
                    super::graph::InputRoots::retained(
                        value,
                        &program.tables.borrow(),
                        run_meter,
                    )?
                    .callables,
                );
            }
        }
        roots.closure_parts(
            program,
            prepared.shapes(),
            prepared.prelude(),
            run_meter,
        )?;
        Ok(roots)
    }

    fn trace_export<'a>(
        &'a self,
        installed: &Installed<'handler, H, R>,
        prepared: &'a PreparedProgram,
        roots: &super::graph::InputRoots<'a>,
        selection: &mut ExportSelection<'_>,
        joining: bool,
        meter: &mut TransferMeter,
    ) -> Result<bool, super::TransferError> {
        for root in &roots.callables {
            if let Value::Function(function) = root.value {
                add_body(&mut selection.bodies, function.body, meter)?;
            }
        }
        let references = program_generation_references(
            selection.program,
            prepared.shapes(),
            &selection.bodies,
            ReferenceOrigins::Bodies(&installed.bodies),
            selection.latest,
            selection.run_meter,
        )?;
        let trace = roots.calls_root(
            prepared,
            &references,
            &self.machine,
            None,
            joining,
            selection.run_meter,
        )?;
        // A joined trace that stops short may miss code that the other one
        // reaches, and the import may need. So a host learns at the export
        // what the other machine would refuse at the start. The check reads
        // again what the trace has paid for, so it has a meter of its own.
        if joining {
            let check = RunMeter::new(RunLimits::default());
            let at = trace.first_incomplete(prepared.program(), &check)?;
            if let Some(at) = at {
                return Err(RunError::Incomplete { at }.into());
            }
        }
        let mut expanded = false;
        for context in &trace.contexts {
            expanded |= add_body(&mut selection.bodies, context.body, meter)?;
        }
        drop(trace);
        Ok(expanded)
    }

    fn expand_export(
        &self,
        installed: &Installed<'handler, H, R>,
        prepared: &PreparedProgram,
        selection: &mut ExportSelection<'_>,
        mut expanded: bool,
        meter: &mut TransferMeter,
    ) -> Result<
        (super::super::transfer::source::Coverage, bool),
        super::TransferError,
    > {
        let program = selection.program;
        let references = program_generation_references(
            program,
            prepared.shapes(),
            &selection.bodies,
            ReferenceOrigins::Bodies(&installed.bodies),
            selection.latest,
            selection.run_meter,
        )?;
        let coverage = transfer_dependencies(program, &references, meter)?;
        for (module, body) in
            transfer_pending_initializers(&self.machine, &references, meter)?
        {
            let pending =
                selection.modules.get_mut(module).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
            if !*pending {
                *pending = true;
                expanded = true;
            }
            expanded |= add_body(&mut selection.bodies, body, meter)?;
        }
        for (known, reached) in
            selection.selected_globals.iter_mut().zip(&coverage.globals)
        {
            if *reached && !*known {
                *known = true;
                expanded = true;
            }
        }
        for (known, reached) in
            selection.modules.iter_mut().zip(&coverage.modules)
        {
            if *reached && !*known {
                *known = true;
                expanded = true;
            }
        }
        Ok((coverage, expanded))
    }

    pub(in super::super) fn transfer_import(
        run: &super::super::transfer::source::Run,
        offers: Rc<Offers<'handler, H, R>>,
        fuel: Option<u64>,
        joining: bool,
        meter: &mut TransferMeter,
    ) -> Result<Self, super::TransferError> {
        meter.observe(|meter| {
            Self::transfer_import_using(run, offers, fuel, joining, meter)
        })
    }

    fn transfer_import_using(
        run: &super::super::transfer::source::Run,
        offers: Rc<Offers<'handler, H, R>>,
        fuel: Option<u64>,
        joining: bool,
        meter: &mut TransferMeter,
    ) -> Result<Self, super::TransferError> {
        use super::super::transfer::source::Coverage;
        use super::machine::{prepare_root, transfer_install};
        let coverage = Coverage {
            bodies: meter.scalars(&run.coverage.bodies)?,
            constants: meter.scalars(&run.coverage.constants)?,
            globals: meter.scalars(&run.coverage.globals)?,
            modules: meter.scalars(&run.coverage.modules)?,
        };
        meter.allocation::<Coverage>(1)?;
        meter.allocation::<usize>(2)?;
        let coverage = Rc::new(coverage);
        let mut bodies = Vec::new();
        meter.grow(&mut bodies, run.owners.len())?;
        for owner in &run.owners {
            meter.edges(1)?;
            bodies.push(Rc::clone(owner));
        }
        meter.allocation::<usize>(2)?;
        let mut machine = Self::new(offers, fuel);
        transfer_install(&mut machine.machine, run, meter)?;
        meter.edges(4)?;
        let resources = run.code.program.tables.borrow().has_resources;
        let code = Executable(Rc::clone(&run.code), None, None, resources);
        machine.installed = Some(Installed {
            code: code.clone(),
            catalog: Rc::clone(&run.catalog),
            bodies,
            run: 0,
            offers: Rc::clone(&machine.offers),
            epoch: 0,
            hosts: Vec::new(),
            external: None,
            natives: Vec::new(),
            deferred: Vec::new(),
            input: None,
            replies: Vec::new(),
            facts: None,
            coverage: Some(Rc::clone(&coverage)),
            root: None,
        });
        let run_meter = Rc::clone(meter.run());
        let prepared = prepare_root(
            &machine.machine,
            &code,
            &run.owners,
            &run.catalog,
            &coverage.modules,
            &run_meter,
        )?;
        let roots = super::graph::InputRoots::retained(
            &run.root,
            &run.program.tables.borrow(),
            &run_meter,
        )?;
        let _proved_calls = machine.prove_retained(
            &machine.offers,
            &prepared,
            roots,
            None,
            RetainedProof {
                coverage: Some(&coverage),
                target: &run.catalog,
                joining,
            },
            &run_meter,
        )?;
        Ok(machine)
    }

    /// The whole environment of this idle machine: every body, constant,
    /// module and global, with no result root.
    pub(in super::super) fn capture_using(
        &self,
        meter: &mut TransferMeter,
    ) -> Result<super::super::transfer::source::Run, super::TransferError> {
        use super::super::transfer::source::Coverage;
        if !super::machine::transfer_idle(&self.machine) {
            return Err(RunError::RunPaused.into());
        }
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        // An imported machine holds only what its root reached.
        if installed.coverage.is_some() {
            return Err(RunError::InvalidCall.into());
        }
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        let run_meter = Rc::clone(meter.run());
        let latest = installed
            .code
            .0
            .owner
            .latest(&run_meter)?
            .ok_or(RunError::MissingProducer)?;
        for (definition, value) in self.machine.globals() {
            current_global(
                program,
                super::machine::transfer_shapes(&self.machine),
                (definition, value),
                &installed.catalog,
                &latest,
                &run_meter,
            )?;
        }
        let tables = program.tables.borrow();
        let mut all = |length| {
            let mut flags = Vec::new();
            meter.grow(&mut flags, length)?;
            flags.resize(length, true);
            Ok::<_, super::TransferError>(flags)
        };
        let coverage = Coverage {
            bodies: all(program.bodies.len())?,
            constants: all(program.constants.len())?,
            globals: all(tables.definitions.len())?,
            modules: all(tables.modules.len())?,
        };
        drop(tables);
        self.transfer_run(&Value::Unit, coverage, meter)
    }

    /// A fresh idle machine with a captured environment installed under
    /// `code`'s producer, so that its later lines join it.
    pub(in super::super) fn restore_using(
        run: &super::super::transfer::source::Run,
        code: &Executable,
        offers: Rc<Offers<'handler, H, R>>,
        fuel: Option<u64>,
        joining: bool,
        meter: &mut TransferMeter,
    ) -> Result<Self, super::TransferError> {
        use super::super::transfer::source::Global;
        use super::machine::{prepare_root, transfer_install};
        let run_meter = Rc::clone(meter.run());
        let latest = code
            .0
            .owner
            .latest(&run_meter)?
            .ok_or(RunError::MissingProducer)?;
        for (definition, global) in run.globals.iter().enumerate() {
            meter.work(1)?;
            if let Global::Completed(value) = global {
                current_global(
                    &run.program,
                    &run.shapes,
                    (definition, value),
                    &run.catalog,
                    &latest,
                    &run_meter,
                )?;
            }
        }
        let mut bodies = Vec::new();
        meter.grow(&mut bodies, run.owners.len())?;
        for owner in &run.owners {
            meter.edges(1)?;
            bodies.push(Rc::clone(owner));
        }
        let mut pending = Vec::new();
        meter.grow(&mut pending, run.initialized.len())?;
        pending.extend(run.initialized.iter().map(|done| !done));
        meter.allocation::<usize>(2)?;
        let mut machine = Self::new(offers, fuel);
        transfer_install(&mut machine.machine, run, meter)?;
        meter.edges(4)?;
        machine.installed = Some(Installed {
            code: code.clone(),
            catalog: Rc::clone(&run.catalog),
            bodies,
            run: 0,
            offers: Rc::clone(&machine.offers),
            epoch: 0,
            hosts: Vec::new(),
            external: None,
            natives: Vec::new(),
            deferred: Vec::new(),
            input: None,
            replies: Vec::new(),
            facts: None,
            coverage: None,
            root: None,
        });
        let prepared = prepare_root(
            &machine.machine,
            code,
            &run.owners,
            &run.catalog,
            &pending,
            &run_meter,
        )?;
        let mut roots = super::graph::InputRoots {
            callables: Vec::new(),
        };
        for global in &run.globals {
            meter.work(1)?;
            if let Global::Completed(value) = global {
                roots.callables.extend(
                    super::graph::InputRoots::retained(
                        value,
                        &run.program.tables.borrow(),
                        &run_meter,
                    )?
                    .callables,
                );
            }
        }
        let _proved_calls = machine.prove_retained(
            &machine.offers,
            &prepared,
            roots,
            None,
            RetainedProof {
                coverage: None,
                target: &latest,
                joining,
            },
            &run_meter,
        )?;
        Ok(machine)
    }
}

/// The export context and the modules, globals and bodies selected so far.
struct ExportSelection<'a> {
    program: &'a crate::mir::Program,
    latest: &'a Catalog,
    run_meter: &'a Rc<RunMeter>,
    modules: Vec<bool>,
    selected_globals: Vec<bool>,
    bodies: Vec<usize>,
}

fn add_body(
    bodies: &mut Vec<usize>,
    body: usize,
    meter: &mut TransferMeter,
) -> Result<bool, super::TransferError> {
    meter.work(bodies.len())?;
    if bodies.contains(&body) {
        return Ok(false);
    }
    meter.grow(bodies, 1)?;
    bodies.push(body);
    Ok(true)
}

/// A captured global stays current while its own definition and every
/// code reference of its value keep, in `latest`, the generation they had
/// in `origin`: an unset, withdrawn or regenerated one is stale.
fn current_global(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::mir::shape::BodyShape>>],
    (definition, value): (usize, &Value),
    origin: &Catalog,
    latest: &Catalog,
    meter: &Rc<RunMeter>,
) -> Result<(), RunError> {
    use super::producer::Space;
    meter.work(1)?;
    let generation = origin.generations.get(Space::Definition, definition);
    if generation.is_none()
        || generation != latest.generations.get(Space::Definition, definition)
    {
        return Err(RunError::StaleContext {
            at: Locator::default(),
        });
    }
    super::machine::transfer_value_generations(
        program, shapes, value, origin, latest, meter,
    )
}
