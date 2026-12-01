//! Guarded execution error and locator boundary. No executable indexes are permits.
use super::{Error, RunBound};
use crate::token::Span;

/// Bounded original-source coordinates, without copied source or value dumps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locator {
    pub body: Option<usize>,
    pub block: Option<usize>,
    pub node: Option<usize>,
    pub source: Option<usize>,
    pub member: Option<usize>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareError {
    InvalidDeclarations(Error),
    InvalidState,
    InvalidTicket,
    InvalidSource { site: Span },
    LimitExceeded { bound: RunBound },
    RevisionExhausted,
}

/// Admission refusals precede effects and remain distinct from runtime Fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    MissingProducer,
    StaleContext {
        at: Locator,
    },
    InvalidContract {
        at: Locator,
    },
    InvalidReference {
        at: Locator,
    },
    InputArity {
        spots: usize,
    },
    InputMismatch {
        at: Locator,
    },
    InvalidInputReference {
        at: Locator,
    },
    /// Admission cannot validate an internal value's type or provenance.
    /// This is a program proof refusal, independent of supplied launch input.
    /// `at` preserves the proof's locator and may have no source location.
    ValueProof {
        at: Locator,
    },
    MissingMember {
        required: usize,
        at: Locator,
    },
    IncompatibleInterface {
        required: usize,
        at: Locator,
    },
    MissingIntrinsic {
        declaration: usize,
        at: Locator,
    },
    IncompatibleIntrinsic {
        declaration: usize,
        at: Locator,
    },
    UnsupportedTransport {
        required: usize,
        at: Locator,
    },
    /// The graph cannot model a walk the run may take, so it cannot prove
    /// every call the run reaches; `at` is the first such traced call.
    Incomplete {
        at: Locator,
    },
    InvalidProfile {
        selector: usize,
    },
    DuplicateEntry {
        selector: usize,
    },
    InvalidCall,
    AlreadyDispatched,
    InvalidReply,
    InvalidWithdrawal,
    /// A run is in progress, or its terminal result is still queued.
    RunPaused,
    LimitExceeded {
        bound: RunBound,
        at: Locator,
    },
}
impl From<RunBound> for RunError {
    fn from(bound: RunBound) -> Self {
        Self::LimitExceeded {
            bound,
            at: Locator::default(),
        }
    }
}

use super::{
    input::{AcquireError, InputDescriptor},
    producer::{Catalog, CheckedWithdrawal, Executable},
    profile::{CallId, Dispatched, Invocation, Profile},
    RunMeter,
};
use crate::compile::resources::Ingress;
use crate::{
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::Stop,
};
use alloc::{rc::Rc, vec::Vec};

/// A read-only view of a [`CheckedMachine`]'s installed code: its tables
/// and bodies, borrowed from the machine for the view's lifetime.
///
/// The view hands out shared references only, never the code's shared
/// table cell, so it cannot alias the tables mutably, and it cannot outlive
/// a borrow of the machine. A view is read, then dropped:
///
/// ```
/// # fn read(machine: &mut fipe::admission::CheckedMachine<'_, (), ()>) {
/// if let Some(view) = machine.view() {
///     let _ = (view.tables().namespaces.len(), view.bodies().len());
/// }
/// machine.set_budget(None);
/// # }
/// ```
///
/// Holding it across a mutation of the machine does not compile:
///
/// ```compile_fail
/// # fn hold(machine: &mut fipe::admission::CheckedMachine<'_, (), ()>) {
/// let view = machine.view();
/// machine.set_budget(None);
/// drop(view);
/// # }
/// ```
pub struct RunView<'machine> {
    program: &'machine crate::mir::Program,
    tables: core::cell::Ref<'machine, crate::ir::Tables>,
}
impl RunView<'_> {
    /// The installed tables: declarations, nodes, slots, namespaces.
    #[must_use]
    pub fn tables(&self) -> &crate::ir::Tables {
        &self.tables
    }
    /// Every installed body, indexed as frames and function values index
    /// them.
    #[must_use]
    pub fn bodies(&self) -> &[crate::mir::Body] {
        &self.program.bodies
    }
    /// The immutable invocation gate of each body, by body index.
    #[must_use]
    pub fn receiver_contexts(&self) -> &[Option<crate::mir::ReceiverContext>] {
        &self.program.receiver_contexts
    }
    /// The body of the last run's main lines.
    #[must_use]
    pub const fn main(&self) -> usize {
        self.program.main
    }
}

/// One Host call an external engine reached while running the program of
/// [`CheckedMachine::external_program`], for
/// [`CheckedMachine::dispatch_external`].
///
/// `declaration` and `node` name the call; dispatch refuses a pair the
/// admitted program does not contain. `parameters` are the call's
/// instantiated parameter types as the engine knows them (empty when it
/// knows only the result). `result` must be the site's own result type:
/// the type of the terminator's destination local with `meanings`, the
/// calling frame's witnesses, in place of its body's hidden parameters;
/// dispatch refuses any other. The engine checks the reply against
/// `result` itself.
#[non_exhaustive]
#[derive(Clone, Copy)]
pub struct ExternalCall<'call> {
    pub declaration: usize,
    /// The IR node of the call terminator.
    pub node: usize,
    pub arguments: &'call [Value],
    pub environment: &'call [(usize, Value)],
    pub parameters: &'call [crate::ir::Type],
    pub result: &'call crate::ir::Type,
    /// The calling frame's witnesses, in the order of its body's hidden
    /// parameters (empty for a frame without any).
    pub meanings: &'call [crate::ir::Type],
}
impl<'call> ExternalCall<'call> {
    #[must_use]
    pub const fn new(
        declaration: usize,
        node: usize,
        arguments: &'call [Value],
        environment: &'call [(usize, Value)],
        parameters: &'call [crate::ir::Type],
        result: &'call crate::ir::Type,
        meanings: &'call [crate::ir::Type],
    ) -> Self {
        Self {
            declaration,
            node,
            arguments,
            environment,
            parameters,
            result,
            meanings,
        }
    }
}

/// Original VM state and the authentic owners of its installed body map.
/// Every run entry is admitted against one immutable [`Profile`] first.
pub struct CheckedMachine<'binding, H, R> {
    pub(super) machine: crate::vm::Machine,
    profile: Rc<Profile<'binding, H, R>>,
    installed: Option<Installed<'binding, H, R>>,
    owed: Option<OwedCall<'binding, H, R>>,
    /// The owner identity every `CallId` of this machine carries.
    pub(super) identity: Rc<()>,
    pub(super) terminal: Option<super::transfer::Terminal>,
    data_entry: bool,
    runs: u64,
    requests: u64,
    /// Per counter, the largest charge of an accepting entry meter since
    /// the last reset: an entry's measured requirement (tests only).
    #[cfg(test)]
    peak: core::cell::Cell<super::Charges>,
}
struct Installed<'binding, H, R> {
    code: Executable,
    catalog: Rc<Catalog>,
    bodies: Vec<Rc<Catalog>>,
    run: u64,
    /// The profile this run was admitted against, and its epoch.
    profile: Rc<Profile<'binding, H, R>>,
    epoch: u64,
    /// Admitted Host declaration -> profile selector.
    hosts: Vec<(usize, usize)>,
    /// For a run an external engine executes: each direct call site of an
    /// admitted Host declaration.
    external: Option<Vec<ExternalSite>>,
    /// Intrinsic declarations whose natives are installed.
    natives: Vec<usize>,
    /// Generic scalar transports the gate could only check at the actual call.
    deferred: Vec<Deferred>,
    /// The admitted input and every accepted callable-carrying reply with
    /// its owed result type: the live roots a profile replacement re-proves.
    input: Option<Value>,
    replies: Vec<(Value, crate::ir::Type)>,
    facts: Option<Rc<super::graph::EntryFacts>>,
    coverage: Option<Rc<super::transfer::source::Coverage>>,
    root: Option<RetainedEntry>,
}
struct RetainedEntry(Value);
impl RetainedEntry {
    const fn take(&mut self) -> Value {
        core::mem::replace(&mut self.0, Value::Unit)
    }
}
impl Drop for RetainedEntry {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.0,
            Value::Unit,
        ));
    }
}
impl<H, R> Installed<'_, H, R> {
    fn clear_values(&mut self) {
        self.root = None;
        self.facts = None;
        if let Some(value) = self.input.take() {
            crate::value::resource::Values::drain(value);
        }
        for (value, ty) in self.replies.drain(..) {
            crate::value::resource::Values::drain(value);
            drop(crate::value::resource::Forest(alloc::vec![ty]));
        }
    }
}
#[cfg(test)]
impl<'binding, H, R> Installed<'binding, H, R> {
    /// An install without Host bindings, for proof-level tests.
    fn bare(
        code: Executable,
        bodies: Vec<Rc<Catalog>>,
        profile: Rc<Profile<'binding, H, R>>,
    ) -> Self {
        Self {
            catalog: Rc::clone(&code.0.catalog),
            bodies,
            code,
            run: 0,
            profile,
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
        }
    }
}
#[derive(Clone, Copy)]
struct Deferred {
    declaration: usize,
    place: TransportPlace,
    required: usize,
}
/// Proved Host bindings, reached natives and deferred transports.
type Proved = (Vec<(usize, usize)>, Vec<usize>, Vec<Deferred>);
#[derive(Clone, Copy)]
struct RetainedProof<'a> {
    coverage: Option<&'a super::transfer::source::Coverage>,
    target: &'a Catalog,
}

#[cfg(test)]
mod transfer_entry_proof_tests;
/// The emitted owned Request and its original binding while it is owed.
struct OwedCall<'binding, H, R> {
    call: CallId,
    request: Request,
    declaration: usize,
    profile: Rc<Profile<'binding, H, R>>,
    selector: usize,
    deferred: Vec<Deferred>,
    dispatched: bool,
    ordinary_reply: bool,
}
impl<'binding, H, R> CheckedMachine<'binding, H, R> {
    pub(super) fn terminal_code(&self) -> Option<Executable> {
        self.installed
            .as_ref()
            .map(|installed| installed.code.clone())
    }

    pub(super) fn transfer_run(
        &self,
        root: &Value,
        coverage: super::transfer::source::Coverage,
        meter: &mut super::transfer::Meter,
    ) -> Result<super::transfer::source::Run, super::TransferError> {
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let state = crate::vm::admission::transfer_state(
            &self.machine,
            &coverage,
            meter,
        )?;
        let mut owners = Vec::new();
        meter.grow(&mut owners, installed.bodies.len())?;
        for owner in &installed.bodies {
            meter.edges(1)?;
            owners.push(Rc::clone(owner));
        }
        meter.edges(3)?;
        Ok(super::transfer::source::Run {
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

    pub(super) fn transfer_export(
        &self,
        root: &Value,
        origin: &Executable,
        meter: &mut super::transfer::Meter,
    ) -> Result<super::transfer::source::Run, super::TransferError> {
        meter.observe(|meter| self.transfer_export_using(root, origin, meter))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one bounded environment fixed point over roots, code and global values"
    )]
    fn transfer_export_using(
        &self,
        root: &Value,
        origin: &Executable,
        meter: &mut super::transfer::Meter,
    ) -> Result<super::transfer::source::Run, super::TransferError> {
        fn add_body(
            bodies: &mut Vec<usize>,
            body: usize,
            meter: &mut super::transfer::Meter,
        ) -> Result<bool, super::TransferError> {
            meter.work(bodies.len())?;
            if bodies.contains(&body) {
                return Ok(false);
            }
            meter.grow(bodies, 1)?;
            bodies.push(body);
            Ok(true)
        }
        use crate::vm::admission as vm;
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        if !Rc::ptr_eq(&origin.0.owner, &installed.code.0.owner) {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            }
            .into());
        }
        let run_meter = Rc::clone(&meter.run);
        let latest = origin
            .0
            .owner
            .latest(&run_meter)?
            .ok_or(RunError::MissingProducer)?;
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        vm::transfer_value_generations(
            program,
            vm::transfer_shapes(&self.machine),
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
        let mut bodies = Vec::new();
        loop {
            meter.work(1)?;
            let prepared = vm::prepare_root(
                &self.machine,
                &installed.code,
                &installed.bodies,
                &installed.catalog,
                &modules,
                &run_meter,
            )?;
            let mut roots = super::graph::InputRoots::retained(
                root,
                &program.tables.borrow(),
                &run_meter,
            )?;
            for (index, selected) in selected_globals.iter().enumerate() {
                meter.work(1)?;
                if !selected {
                    continue;
                }
                if let Some(value) = vm::transfer_global(&self.machine, index) {
                    vm::transfer_value_generations(
                        program,
                        prepared.shapes(),
                        value,
                        &installed.catalog,
                        &latest,
                        &run_meter,
                    )?;
                    roots.callables.extend(
                        super::graph::InputRoots::retained(
                            value,
                            &program.tables.borrow(),
                            &run_meter,
                        )?
                        .callables,
                    );
                }
            }
            roots.closure_parts(
                program,
                prepared.shapes(),
                prepared.prelude(),
                &run_meter,
            )?;
            for root in &roots.callables {
                if let Value::Function(function) = root.value {
                    add_body(&mut bodies, function.body, meter)?;
                }
            }
            let references = vm::program_generation_references(
                program,
                prepared.shapes(),
                &bodies,
                vm::ReferenceOrigins::Bodies(&installed.bodies),
                &latest,
                &run_meter,
            )?;
            let trace = roots.calls_root(
                &prepared,
                &references,
                &self.machine,
                None,
                &run_meter,
            )?;
            let mut expanded = false;
            for context in &trace.contexts {
                expanded |= add_body(&mut bodies, context.body, meter)?;
            }
            drop(trace);
            let references = vm::program_generation_references(
                program,
                prepared.shapes(),
                &bodies,
                vm::ReferenceOrigins::Bodies(&installed.bodies),
                &latest,
                &run_meter,
            )?;
            let coverage =
                vm::transfer_dependencies(program, &references, meter)?;
            for (module, body) in vm::transfer_pending_initializers(
                &self.machine,
                &references,
                meter,
            )? {
                let pending = modules.get_mut(module).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                if !*pending {
                    *pending = true;
                    expanded = true;
                }
                expanded |= add_body(&mut bodies, body, meter)?;
            }
            for (known, reached) in
                selected_globals.iter_mut().zip(&coverage.globals)
            {
                if *reached && !*known {
                    *known = true;
                    expanded = true;
                }
            }
            for (known, reached) in modules.iter_mut().zip(&coverage.modules) {
                if *reached && !*known {
                    *known = true;
                    expanded = true;
                }
            }
            if !expanded {
                return self.transfer_run(root, coverage, meter);
            }
        }
    }

    pub(super) fn transfer_import(
        run: &super::transfer::source::Run,
        profile: Rc<Profile<'binding, H, R>>,
        fuel: Option<u64>,
        meter: &mut super::transfer::Meter,
    ) -> Result<Self, super::TransferError> {
        meter.observe(|meter| {
            Self::transfer_import_using(run, profile, fuel, meter)
        })
    }

    fn transfer_import_using(
        run: &super::transfer::source::Run,
        profile: Rc<Profile<'binding, H, R>>,
        fuel: Option<u64>,
        meter: &mut super::transfer::Meter,
    ) -> Result<Self, super::TransferError> {
        use super::transfer::source::Coverage;
        use crate::vm::admission as vm;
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
        let mut machine = Self::new(profile, fuel);
        vm::transfer_install(&mut machine.machine, run, meter)?;
        meter.edges(4)?;
        let resources = run.code.program.tables.borrow().has_resources;
        let code = Executable(Rc::clone(&run.code), None, None, resources);
        machine.installed = Some(Installed {
            code: code.clone(),
            catalog: Rc::clone(&run.catalog),
            bodies,
            run: 0,
            profile: Rc::clone(&machine.profile),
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
        let run_meter = Rc::clone(&meter.run);
        let prepared = vm::prepare_root(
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
        let _bindings = machine.prove_retained(
            &machine.profile,
            &prepared,
            roots,
            None,
            RetainedProof {
                coverage: Some(&coverage),
                target: &run.catalog,
            },
            &run_meter,
        )?;
        Ok(machine)
    }

    /// The whole environment of this idle machine: every body, constant,
    /// module and global, with no result root.
    pub(super) fn capture_using(
        &self,
        meter: &mut super::transfer::Meter,
    ) -> Result<super::transfer::source::Run, super::TransferError> {
        use super::transfer::source::Coverage;
        if !crate::vm::admission::transfer_idle(&self.machine) {
            return Err(RunError::RunPaused.into());
        }
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        // An imported machine holds only what its root reached.
        if installed.coverage.is_some() {
            return Err(RunError::InvalidCall.into());
        }
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        let run_meter = Rc::clone(&meter.run);
        let latest = installed
            .code
            .0
            .owner
            .latest(&run_meter)?
            .ok_or(RunError::MissingProducer)?;
        for (definition, value) in self.machine.globals() {
            current_global(
                program,
                crate::vm::admission::transfer_shapes(&self.machine),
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
    pub(super) fn restore_using(
        run: &super::transfer::source::Run,
        code: &Executable,
        profile: Rc<Profile<'binding, H, R>>,
        fuel: Option<u64>,
        meter: &mut super::transfer::Meter,
    ) -> Result<Self, super::TransferError> {
        use super::transfer::source::Global;
        use crate::vm::admission as vm;
        let run_meter = Rc::clone(&meter.run);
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
        let mut machine = Self::new(profile, fuel);
        vm::transfer_install(&mut machine.machine, run, meter)?;
        meter.edges(4)?;
        machine.installed = Some(Installed {
            code: code.clone(),
            catalog: Rc::clone(&run.catalog),
            bodies,
            run: 0,
            profile: Rc::clone(&machine.profile),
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
        let prepared = vm::prepare_root(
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
        let _bindings = machine.prove_retained(
            &machine.profile,
            &prepared,
            roots,
            None,
            RetainedProof {
                coverage: None,
                target: &latest,
            },
            &run_meter,
        )?;
        Ok(machine)
    }

    /// An idle machine over `profile`; `fuel` is the ordinary VM budget.
    #[must_use]
    pub fn new(
        profile: Rc<Profile<'binding, H, R>>,
        fuel: Option<u64>,
    ) -> Self {
        Self {
            machine: crate::vm::Machine::new(fuel),
            profile,
            installed: None,
            owed: None,
            identity: Rc::new(()),
            terminal: None,
            data_entry: false,
            runs: 0,
            requests: 0,
            #[cfg(test)]
            peak: core::cell::Cell::default(),
        }
    }

    #[cfg(test)]
    fn spent(&self, meter: &RunMeter) {
        let (used, peak) = (meter.charges(), self.peak.get());
        self.peak.set(super::Charges {
            nodes: peak.nodes.max(used.nodes),
            edges: peak.edges.max(used.edges),
            members: peak.members.max(used.members),
            work: peak.work.max(used.work),
        });
    }
    #[cfg(not(test))]
    #[allow(clippy::unused_self)]
    const fn spent(&self, _: &RunMeter) {}

    /// Authenticate source and index reuse before the original scratch join.
    /// Graph/profile/event proof must still accept before this plan is installed.
    /// A new run selects the newest compatible catalog of `code`.
    fn prepare_code(
        &self,
        code: &Executable,
        meter: &Rc<RunMeter>,
    ) -> Result<crate::vm::admission::PreparedProgram, RunError> {
        let code = code.in_latest(meter)?;
        self.prepare_in_catalog(&code, meter)
    }

    /// The paused run's own code in the catalog it was admitted with: a
    /// source revision published meanwhile never edits active code.
    fn prepare_installed(
        &self,
        installed: &Installed<'binding, H, R>,
        meter: &Rc<RunMeter>,
    ) -> Result<crate::vm::admission::PreparedProgram, RunError> {
        if installed.root.is_some() {
            let modules = installed
                .coverage
                .as_ref()
                .map(|coverage| coverage.modules.as_slice());
            let mut all_modules = Vec::new();
            if modules.is_none() {
                let count = installed.catalog.tables.borrow().modules.len();
                meter.edges(count)?;
                all_modules.resize(count, true);
            }
            return crate::vm::admission::prepare_root(
                &self.machine,
                &installed.code,
                &installed.bodies,
                &installed.catalog,
                modules.unwrap_or(&all_modules),
                meter,
            );
        }
        // The same charge as `in_latest` on an unchanged catalog.
        meter.work(1)?;
        meter.edges(2)?;
        self.prepare_in_catalog(&installed.code, meter)
    }

    fn prepare_in_catalog(
        &self,
        code: &Executable,
        meter: &Rc<RunMeter>,
    ) -> Result<crate::vm::admission::PreparedProgram, RunError> {
        meter.work(1)?;
        let kept = self.installed.as_ref().filter(|installed| {
            Rc::ptr_eq(&installed.code.0.owner, &code.0.owner)
        });
        if let Some(installed) = kept {
            let program = self.machine.program().ok_or_else(|| {
                RunError::StaleContext {
                    at: Locator::default(),
                }
            })?;
            validate_join_keys(
                program,
                &code.0.program,
                &installed.catalog,
                &code.0.catalog,
                meter,
            )?;
        }
        crate::vm::admission::prepare_program(
            &self.machine,
            code,
            kept.map_or(&[], |installed| installed.bodies.as_slice()),
            kept.map(|installed| &installed.catalog),
            kept.is_none(),
            meter,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one ordered root gate borrows old state until the single install boundary"
    )]
    pub(super) fn enter_root(
        &mut self,
        owner: &Rc<()>,
        root: &Value,
        origin: Option<&Executable>,
        input: Option<Value>,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        use crate::vm::admission as vm;
        let mut input = input.map(RetainedEntry);
        let meter = Rc::new(RunMeter::new(limits));
        meter.work(1)?;
        if !Rc::ptr_eq(owner, &self.identity) {
            return Err(RunError::InvalidCall);
        }
        let mut source = false;
        vm::visit_values(root, &meter, |value| {
            source |= matches!(
                value,
                Value::Record(_)
                    | Value::Function(_)
                    | Value::Meaning(_)
                    | Value::Packed(_)
                    | Value::Resource(_)
            );
            Ok(())
        })?;
        if !source {
            if input.is_some() {
                return Err(RunError::InputArity { spots: 0 });
            }
            meter.nodes(1)?;
            meter.edges(1)?;
            self.spent(&meter);
            if let Some(installed) = &mut self.installed {
                installed.clear_values();
            }
            self.runs += 1;
            self.terminal = None;
            self.owed = None;
            self.data_entry = true;
            vm::queue_retained_data(&mut self.machine, root.clone());
            return Ok(());
        }
        let origin = origin.ok_or(RunError::InvalidCall)?;
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        if !Rc::ptr_eq(&origin.0.owner, &installed.code.0.owner) {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        let latest = origin
            .0
            .owner
            .latest(&meter)?
            .ok_or(RunError::MissingProducer)?;
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        vm::transfer_value_generations(
            program,
            vm::transfer_shapes(&self.machine),
            root,
            &origin.0.catalog,
            &latest,
            &meter,
        )?;
        let shape = vm::root_application(
            program,
            vm::transfer_shapes(&self.machine),
            root,
            input.is_some(),
            &meter,
        )?;
        let module_count = installed.catalog.tables.borrow().modules.len();
        meter.edges(module_count)?;
        let mut modules = Vec::new();
        if shape.is_some() {
            if let Some(coverage) = &installed.coverage {
                if coverage.modules.len() != module_count {
                    return Err(RunError::InvalidReference {
                        at: Locator::default(),
                    });
                }
                modules.extend_from_slice(&coverage.modules);
            } else {
                modules.resize(module_count, true);
            }
        } else {
            modules.resize(module_count, false);
        }
        let prepared = vm::prepare_root(
            &self.machine,
            &installed.code,
            &installed.bodies,
            &installed.catalog,
            &modules,
            &meter,
        )?;
        let mut roots = if let Some(input) = &input {
            super::graph::InputRoots::collect(
                &input.0,
                &shape.as_ref().ok_or(RunError::InvalidCall)?.parameters()[0],
                &prepared.program().tables.borrow(),
                prepared.prelude(),
                &meter,
            )?
        } else {
            super::graph::InputRoots {
                callables: Vec::new(),
            }
        };
        roots.callables.extend(
            super::graph::InputRoots::retained(
                root,
                &prepared.program().tables.borrow(),
                &meter,
            )?
            .callables,
        );
        let (hosts, natives, deferred) = self.prove_retained(
            &self.profile,
            &prepared,
            roots,
            shape
                .as_ref()
                .map(|_| (root, input.as_ref().map(|input| &input.0))),
            RetainedProof {
                coverage: installed.coverage.as_deref(),
                target: &latest,
            },
            &meter,
        )?;
        let catalog = Rc::clone(&installed.catalog);
        let coverage = installed.coverage.as_ref().map(Rc::clone);
        let epoch = installed.epoch
            + u64::from(!Rc::ptr_eq(&installed.profile, &self.profile));
        meter.edges(6 + usize::from(input.is_some()))?;
        let ready = prepared.finish(&natives, &meter)?;
        self.spent(&meter);
        let (_program, bodies, code) = ready.install(&mut self.machine);
        if let Some(installed) = &mut self.installed {
            installed.clear_values();
        }
        self.runs += 1;
        self.terminal = None;
        self.owed = None;
        self.data_entry = shape.is_none();
        self.installed = Some(Installed {
            code,
            catalog,
            bodies,
            run: self.runs,
            profile: Rc::clone(&self.profile),
            epoch,
            hosts,
            external: None,
            natives,
            deferred,
            input: input.as_ref().map(|input| input.0.clone()),
            replies: Vec::new(),
            facts: None,
            coverage,
            root: Some(RetainedEntry(root.clone())),
        });
        if let Some(shape) = shape {
            vm::begin_retained_call(
                &mut self.machine,
                root.clone(),
                input.as_mut().map(RetainedEntry::take),
                shape,
                modules,
            );
        } else {
            vm::queue_retained_data(&mut self.machine, root.clone());
        }
        Ok(())
    }

    /// Begin a stepped run of `code` after the complete admission gate.
    ///
    /// A line refused here stays published in its [`CheckedSession`]:
    /// admission refuses execution, not the source. A caller that will not
    /// run the line again withdraws it with [`CheckedSession::withdraw`].
    ///
    /// [`CheckedSession`]: super::CheckedSession
    /// [`CheckedSession::withdraw`]: super::CheckedSession::withdraw
    ///
    /// # Errors
    /// A typed refusal, before any effect; the old Machine stays untouched.
    pub fn begin(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        self.enter(code, None, limits, false)
    }

    /// Begin a stepped run whose last line is applied to `input`, after the
    /// complete admission gate (C8 order: code, arity, input, graph, commit).
    ///
    /// # Errors
    /// A typed refusal, before any effect; the old Machine stays untouched.
    pub fn begin_with_input(
        &mut self,
        code: &Executable,
        input: crate::value::Value,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        self.enter(code, Some(input), limits, false)
    }

    /// Every step before `install` borrows the Machine immutably, so a refusal
    /// cannot alter its waiting call, queued stops, caches or charged fuel.
    /// An external run is installed but never begun on the Machine.
    fn enter(
        &mut self,
        code: &Executable,
        input: Option<crate::value::Value>,
        limits: super::RunLimits,
        external_run: bool,
    ) -> Result<(), RunError> {
        // C9: each execution-entry attempt pays a fresh, independent meter.
        let meter = Rc::new(RunMeter::new(limits));
        let prepared = self.prepare_code(code, &meter)?;
        let program = prepared.program();
        let roots = match &input {
            Some(value) => crate::vm::admission::input_spot(
                program,
                &meter,
                |spot, tables| {
                    super::graph::InputRoots::collect(
                        value,
                        spot,
                        tables,
                        prepared.prelude(),
                        &meter,
                    )
                },
            )?,
            None => super::graph::InputRoots {
                callables: Vec::new(),
            },
        };
        meter.nodes(1)?;
        let facts = Rc::new(super::graph::EntryFacts::collect(
            &prepared,
            &self.machine,
            &meter,
        )?);
        let (hosts, natives, deferred) = self.prove(
            &self.profile,
            &prepared,
            roots,
            input.as_ref(),
            Some(&facts),
            &meter,
        )?;
        let external = if external_run {
            Some(external_sites(program, &hosts, &meter)?)
        } else {
            None
        };
        let ready = prepared.finish(&natives, &meter)?;
        let fresh = self
            .installed
            .as_ref()
            .is_none_or(|old| !Rc::ptr_eq(&old.code.0.owner, &code.0.owner));
        let ordinary = fresh
            && match code.2.map(|proof| proof.ingress) {
                Some(Ingress::Ordinary) => true,
                Some(Ingress::Data) => {
                    self.profile.data_bindings(&hosts, &meter)?
                }
                _ => false,
            };
        let coverage = self
            .installed
            .as_ref()
            .filter(|old| Rc::ptr_eq(&old.code.0.owner, &code.0.owner))
            .and_then(|old| old.coverage.as_ref());
        let coverage = if let Some(coverage) = coverage {
            meter.edges(1)?;
            Some(Rc::clone(coverage))
        } else {
            None
        };
        self.spent(&meter);
        let (_program, bodies, code) = ready.install(&mut self.machine);
        self.machine.ordinary_resources = ordinary;
        let epoch = match &self.installed {
            Some(old) if Rc::ptr_eq(&old.profile, &self.profile) => old.epoch,
            Some(old) => old.epoch + 1,
            None => 0,
        };
        self.runs += 1;
        self.data_entry = false;
        self.terminal = None;
        self.owed = None;
        self.installed = Some(Installed {
            catalog: Rc::clone(&code.0.catalog),
            bodies,
            code,
            run: self.runs,
            profile: Rc::clone(&self.profile),
            epoch,
            hosts,
            external,
            natives,
            deferred,
            input: input.clone(),
            replies: Vec::new(),
            facts: Some(facts),
            coverage,
            root: None,
        });
        if !external_run {
            crate::vm::admission::begin_installed_with_input(
                &mut self.machine,
                input,
            );
        }
        Ok(())
    }

    /// Same-producer joins cannot widen a frozen imported environment.
    fn check_join_coverage(
        &self,
        prepared: &crate::vm::admission::PreparedProgram,
        trace: &super::graph::Trace<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let Some(coverage) = self
            .installed
            .as_ref()
            .filter(|installed| prepared.same_producer(&installed.code))
            .and_then(|installed| installed.coverage.as_ref())
        else {
            return Ok(());
        };
        let program = prepared.program();
        let mut bodies = Vec::new();
        meter.edges(trace.contexts.len())?;
        bodies.extend(trace.contexts.iter().map(|context| context.body));
        let references = crate::vm::admission::program_generation_references(
            program,
            prepared.shapes(),
            &bodies,
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            prepared.target_catalog(),
            meter,
        )?;
        crate::vm::admission::transfer_check_coverage(
            program,
            &references,
            coverage,
            meter,
        )
    }

    /// Validate the callable roots' parts, trace the complete graph from the
    /// prepared entries and the roots, and bind every reached requirement.
    fn prove<'a>(
        &'a self,
        profile: &Profile<'binding, H, R>,
        prepared: &'a crate::vm::admission::PreparedProgram,
        mut roots: super::graph::InputRoots<'a>,
        input: Option<&'a Value>,
        facts: Option<&Rc<super::graph::EntryFacts>>,
        meter: &Rc<RunMeter>,
    ) -> Result<Proved, RunError> {
        if let Some(installed) = self
            .installed
            .as_ref()
            .filter(|installed| prepared.retained() && installed.root.is_some())
        {
            let root = &installed.root.as_ref().expect("retained entry").0;
            roots.callables.extend(
                super::graph::InputRoots::retained(
                    root,
                    &prepared.program().tables.borrow(),
                    meter,
                )?
                .callables,
            );
            return self.prove_retained(
                profile,
                prepared,
                roots,
                Some((root, input)),
                RetainedProof {
                    coverage: installed.coverage.as_deref(),
                    target: prepared.target_catalog(),
                },
                meter,
            );
        }
        let program = prepared.program();
        roots.closure_parts(
            program,
            prepared.shapes(),
            prepared.prelude(),
            meter,
        )?;
        (|| {
            let references =
                crate::vm::admission::program_generation_references(
                    program,
                    prepared.shapes(),
                    &[program.main],
                    crate::vm::admission::ReferenceOrigins::Bodies(
                        prepared.owners(),
                    ),
                    prepared.target_catalog(),
                    meter,
                )?;
            let trace = roots.calls_applied(
                prepared,
                &references,
                &self.machine,
                input,
                facts,
                meter,
            )?;
            self.check_join_coverage(prepared, &trace, meter)?;
            let bindings = Self::prove_calls(profile, prepared, &trace, meter)?;
            // A definite refusal above wins; otherwise an unmodeled walk refuses
            // here, before any caller can install or run the plan.
            if let Some(at) = trace.first_incomplete(program, meter)? {
                return Err(RunError::Incomplete { at });
            }
            let deferred = bindings
                .deferred
                .iter()
                .map(|obligation| Deferred {
                    declaration: obligation.declaration,
                    place: obligation.place,
                    required: obligation.required,
                })
                .collect();
            Ok((bindings.hosts, bindings.natives, deferred))
        })()
        .map_err(|error| match error {
            RunError::InputMismatch { at }
            | RunError::InvalidInputReference { at } => {
                RunError::ValueProof { at }
            }
            other => other,
        })
    }

    fn prove_retained<'a>(
        &'a self,
        profile: &Profile<'binding, H, R>,
        prepared: &'a crate::vm::admission::PreparedProgram,
        mut roots: super::graph::InputRoots<'a>,
        entry: Option<(&'a Value, Option<&'a Value>)>,
        proof: RetainedProof<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Proved, RunError> {
        use crate::vm::admission as vm;
        let program = prepared.program();
        roots.closure_parts(
            program,
            prepared.shapes(),
            prepared.prelude(),
            meter,
        )?;
        let mut bodies = Vec::new();
        for root in &roots.callables {
            meter.work(1)?;
            if let Value::Function(function) = root.value {
                meter.edges(1)?;
                bodies.push(function.body);
            }
        }
        prepared.visit_entries(&self.machine, meter, |body, _| {
            meter.edges(1)?;
            bodies.push(body);
            Ok(())
        })?;
        let references = vm::program_generation_references(
            program,
            prepared.shapes(),
            &bodies,
            vm::ReferenceOrigins::Bodies(prepared.owners()),
            proof.target,
            meter,
        )?;
        let trace = roots.calls_root(
            prepared,
            &references,
            &self.machine,
            entry,
            meter,
        )?;
        for context in &trace.contexts {
            meter.edges(1)?;
            bodies.push(context.body);
        }
        let references = vm::program_generation_references(
            program,
            prepared.shapes(),
            &bodies,
            vm::ReferenceOrigins::Bodies(prepared.owners()),
            proof.target,
            meter,
        )?;
        if let Some(coverage) = proof.coverage {
            vm::transfer_check_coverage(program, &references, coverage, meter)?;
        }
        let bindings = Self::prove_calls(profile, prepared, &trace, meter)?;
        let incomplete = if entry.is_some() {
            trace.first_incomplete(program, meter)?
        } else {
            trace.first_incomplete_staged(program, meter)?
        };
        if let Some(at) = incomplete {
            return Err(RunError::Incomplete { at });
        }
        let deferred = bindings
            .deferred
            .iter()
            .map(|obligation| Deferred {
                declaration: obligation.declaration,
                place: obligation.place,
                required: obligation.required,
            })
            .collect();
        Ok((bindings.hosts, bindings.natives, deferred))
    }

    /// Step the begun run to its next stop from its current state. An owed
    /// Host call is reported again, from its retained Request, until replied.
    ///
    /// # Errors
    /// `InvalidCall` without a run that can stop; `InvalidContract` when an
    /// emitted Host call has no admitted binding.
    pub fn next_stop(
        &mut self,
        limits: super::RunLimits,
    ) -> Result<Stop, RunError> {
        let meter = RunMeter::new(limits);
        if self.data_entry {
            let stop =
                crate::vm::admission::take_retained_data(&mut self.machine)
                    .ok_or(RunError::InvalidCall)?;
            let Stop::Done(result) = &stop else {
                return Err(RunError::InvalidCall);
            };
            self.terminal =
                result.as_ref().ok().map(super::transfer::Terminal::new);
            self.data_entry = false;
            if let Some(installed) = &mut self.installed {
                installed.root = None;
            }
            return Ok(stop);
        }
        if let Some(owed) = &self.owed {
            if crate::vm::admission::waiting(&self.machine) {
                return Ok(Stop::Request(owed.request.clone()));
            }
            self.owed = None;
        }
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        if !crate::vm::admission::stop_ready(&self.machine) {
            return Err(RunError::InvalidCall);
        }
        lookup(&meter, installed.hosts.len(), installed.deferred.len())?;
        self.spent(&meter);
        let stop = self.machine.next_stop();
        if let Stop::Done(result) = &stop {
            self.terminal =
                result.as_ref().ok().map(super::transfer::Terminal::new);
        }
        let Stop::Request(request) = &stop else {
            if matches!(stop, Stop::Done(_)) {
                let installed =
                    self.installed.as_mut().ok_or(RunError::InvalidCall)?;
                installed.facts = None;
                installed.root = None;
            }
            return Ok(stop);
        };
        let at = Locator {
            span: crate::vm::admission::pending_site(&self.machine)
                .unwrap_or_default(),
            ..Locator::default()
        };
        let Request::Call { declaration, .. } = request else {
            return Err(RunError::InvalidContract { at });
        };
        let selector = installed
            .hosts
            .iter()
            .rev()
            .find(|(original, _)| original == declaration)
            .map(|(_, bound)| *bound)
            .ok_or(RunError::InvalidContract { at })?;
        let deferred = installed
            .deferred
            .iter()
            .filter(|obligation| obligation.declaration == *declaration)
            .copied()
            .collect();
        self.requests += 1;
        self.owed = Some(OwedCall {
            ordinary_reply: self.machine.ordinary_resources,
            call: CallId {
                machine: Rc::clone(&self.identity),
                run: installed.run,
                request: self.requests,
                profile: installed.epoch,
            },
            request: request.clone(),
            declaration: *declaration,
            profile: Rc::clone(&installed.profile),
            selector,
            deferred,
            dispatched: false,
        });
        Ok(stop)
    }

    /// The retained owed call `call` names, if it is this machine's current
    /// one.
    fn current(
        &self,
        call: &CallId,
    ) -> Result<&OwedCall<'binding, H, R>, RunError> {
        let waiting = crate::vm::admission::waiting(&self.machine);
        self.owed
            .as_ref()
            .filter(|owed| waiting && owed.call == *call)
            .ok_or(RunError::InvalidCall)
    }

    /// Invoke the owed call's original bound handler exactly once, after the
    /// pure gate: a current call, not yet dispatched, whose deferred generic
    /// transports fit the actual arguments. Grants stay the handler's policy.
    ///
    /// # Errors
    /// `InvalidCall` without an owed call, `AlreadyDispatched` on a repeat,
    /// `UnsupportedTransport` for an actual non-scalar deferred transport.
    pub fn dispatch(
        &mut self,
        host: &mut H,
        limits: super::RunLimits,
    ) -> Result<Dispatched<R>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let waiting = crate::vm::admission::waiting(&self.machine);
        let owed = self
            .owed
            .as_mut()
            .filter(|_| waiting)
            .ok_or(RunError::InvalidCall)?;
        if owed.dispatched {
            return Err(RunError::AlreadyDispatched);
        }
        let site = crate::vm::admission::pending_site(&self.machine)
            .ok_or(RunError::InvalidCall)?;
        let at = Locator {
            span: site,
            ..Locator::default()
        };
        let Request::Call {
            arguments,
            environment,
            ..
        } = &owed.request
        else {
            return Err(RunError::InvalidCall);
        };
        for obligation in &owed.deferred {
            meter.work(1)?;
            let parameter = match obligation.place {
                TransportPlace::Parameter(position) => Some(position),
                TransportPlace::Result => None,
            };
            if !crate::vm::admission::pending_scalar(
                &self.machine,
                arguments,
                parameter,
            ) {
                return Err(RunError::UnsupportedTransport {
                    required: obligation.required,
                    at,
                });
            }
        }
        let (parameters, result, meanings) =
            crate::vm::admission::pending_shape(&self.machine)
                .ok_or(RunError::InvalidContract { at })?;
        let profile = Rc::clone(&owed.profile);
        let entry = profile
            .entry(owed.selector, &meter)?
            .ok_or(RunError::InvalidContract { at })?;
        let program = self
            .machine
            .program()
            .ok_or(RunError::InvalidContract { at })?;
        let tables = program.tables.borrow();
        // The frames keep the exact current call node until it is replied.
        let node = match self.machine.frames().last() {
            Some(crate::vm::Frame::Native(frame)) => Some(frame.node),
            Some(crate::vm::Frame::Body(frame)) => program
                .bodies
                .get(frame.body)
                .and_then(|body| body.blocks.get(frame.block))
                .and_then(|block| block.nodes.last().copied()),
            None => None,
        };
        let namespace = node
            .and_then(|node| tables.nodes.get(node))
            .map(|node| node.namespace)
            .ok_or(RunError::InvalidContract { at })?;
        // Marked before invoking: no path can run this handler twice.
        owed.dispatched = true;
        let owed = &*owed;
        let machine = &self.machine;
        // Projections borrow the frozen expectation and pay the dispatch
        // meter; the mutating, fuel-charging legacy projection is not used.
        let mut project = |path: &[crate::value::resource::ResourceStep]| {
            if path.is_empty() {
                machine.pending_resource_type()
            } else {
                crate::vm::admission::pending_projection(
                    machine,
                    path,
                    Rc::clone(&meter),
                )
            }
        };
        let result = entry.invoke(
            host,
            Invocation {
                declaration: owed.declaration,
                selector: owed.selector,
                site,
                namespace,
                tables: &tables,
                arguments,
                environment,
                parameters,
                result,
                meanings,
                project: &mut project,
            },
        );
        drop(tables);
        let call = owed.call.clone();
        self.spent(&meter);
        Ok(Dispatched { call, result })
    }

    /// The pure reply gate (C8): a current, dispatched call; a value reply
    /// that fits the owed result's frozen shape and domain; then the graph of
    /// every callable the reply carries, against the current run's binding.
    /// Borrows the Machine immutably, so a refusal consumes nothing.
    #[allow(
        clippy::too_many_lines,
        reason = "the reply gate's ordered checks share one borrowed run state"
    )]
    fn preflight(
        &self,
        call: &CallId,
        reply: &Reply,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<ReplyPlan>, RunError> {
        if !self.current(call)?.dispatched {
            return Err(RunError::InvalidCall);
        }
        let value = match reply {
            Reply::File(_) => return Err(RunError::InvalidReply),
            // A Host failure is an ordinary runtime Fault at the call.
            Reply::Value(Err(_)) => return Ok(None),
            Reply::Value(Ok(value)) => value,
        };
        if !crate::vm::admission::pending_result_fits(
            &self.machine,
            value,
            meter,
        )? {
            return Err(RunError::InvalidReply);
        }
        let mut callable = false;
        let restricted = self.current(call)?.ordinary_reply;
        crate::vm::admission::visit_values(value, meter, |part| {
            if restricted
                && matches!(
                    part,
                    Value::Meaning(_)
                        | Value::Packed(_)
                        | Value::Resource(_)
                        | Value::Function(_)
                )
            {
                return Err(RunError::InvalidReply);
            }
            callable |= matches!(part, Value::Function(_));
            Ok(())
        })?;
        if !callable {
            // Its statically known transport was admitted with the run.
            return Ok(None);
        }
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let at = Locator {
            span: crate::vm::admission::pending_site(&self.machine)
                .unwrap_or_default(),
            ..Locator::default()
        };
        let (_, result, _) = crate::vm::admission::pending_shape(&self.machine)
            .ok_or(RunError::InvalidContract { at })?;
        // New reply code is gated now, over the current run's own join.
        let prepared = self.prepare_installed(installed, meter)?;
        let roots = super::graph::InputRoots::collect(
            value,
            result,
            &prepared.program().tables.borrow(),
            prepared.prelude(),
            meter,
        )
        .map_err(|error| match error {
            RunError::InputMismatch { .. }
            | RunError::InvalidInputReference { .. } => RunError::InvalidReply,
            other => other,
        })?;
        // New reply code runs after the owed call retires, so it binds to
        // the run's current profile, not to the owed call's original one.
        let (hosts, natives, deferred) = self
            .prove(
                &installed.profile,
                &prepared,
                roots,
                installed.input.as_ref(),
                installed.facts.as_ref(),
                meter,
            )
            .map_err(|error| match error {
                RunError::InputMismatch { .. }
                | RunError::InvalidInputReference { .. } => {
                    RunError::InvalidReply
                }
                other => other,
            })?;
        let mut plan = ReplyPlan {
            hosts: Vec::new(),
            deferred: Vec::new(),
            natives: None,
            root: (value.clone(), result.clone()),
        };
        for (declaration, selector) in hosts {
            meter.work(
                u64::try_from(installed.hosts.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            let prior = installed
                .hosts
                .iter()
                .find(|(original, _)| *original == declaration);
            match prior {
                Some((_, prior)) if *prior != selector => {
                    return Err(RunError::InvalidContract { at });
                }
                Some(_) => {}
                None => {
                    meter.edges(1)?;
                    plan.hosts.push((declaration, selector));
                }
            }
        }
        for obligation in deferred {
            meter.work(1)?;
            let known = installed.deferred.iter().any(|prior| {
                (prior.declaration, prior.place, prior.required)
                    == (
                        obligation.declaration,
                        obligation.place,
                        obligation.required,
                    )
            });
            if !known {
                meter.edges(1)?;
                plan.deferred.push(obligation);
            }
        }
        let mut selected = installed.natives.clone();
        for declaration in natives {
            meter.work(
                u64::try_from(selected.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            if !selected.contains(&declaration) {
                meter.edges(1)?;
                selected.push(declaration);
            }
        }
        if selected.len() > installed.natives.len() {
            let table = crate::vm::admission::checked_native_table(
                &prepared.program().tables.borrow(),
                &selected,
                meter,
            )?;
            plan.natives = Some((selected, table));
        }
        Ok(Some(plan))
    }

    /// Install an accepted reply: the owed call retires with the waiting,
    /// and the new code's bindings join the current run's.
    fn commit(&mut self, reply: Reply, plan: Option<ReplyPlan>) {
        if let (Some(plan), Some(installed)) = (plan, self.installed.as_mut()) {
            installed.hosts.extend(plan.hosts);
            installed.deferred.extend(plan.deferred);
            installed.replies.push(plan.root);
            if let Some((selected, table)) = plan.natives {
                installed.natives = selected;
                crate::vm::admission::install_native_table(
                    &mut self.machine,
                    table,
                );
            }
        }
        self.owed = None;
        self.machine.answer(reply);
        if crate::vm::admission::idle(&self.machine) {
            if let Some(installed) = &mut self.installed {
                installed.facts = None;
            }
        }
    }

    /// Reply to the dispatched call `call` and stop: the next `next_stop`
    /// continues from the delivered value.
    ///
    /// # Errors
    /// `InvalidCall` for a stale, foreign, undispatched or already replied
    /// call; `InvalidReply` for a reply of the wrong kind, shape or domain;
    /// the admission refusals of a callable the reply carries. Every refusal
    /// leaves the waiting call, the owed call, the profile and fuel intact.
    pub fn answer(
        &mut self,
        call: &CallId,
        reply: Reply,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let plan = self.preflight(call, &reply, &meter)?;
        self.spent(&meter);
        self.commit(reply, plan);
        Ok(())
    }

    /// Reply to the dispatched call `call`, then run on to the next Host
    /// request or the end of the run.
    ///
    /// # Errors
    /// As [`Self::answer`] before the reply is accepted; afterwards, the
    /// refusals of `next_stop`. An accepted reply is never rolled back.
    pub fn reply(
        &mut self,
        call: &CallId,
        reply: Reply,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let plan = self.preflight(call, &reply, &meter)?;
        self.spent(&meter);
        // The step after the reply pays its binding lookup on a fresh meter
        // (C9). A reply's own gate need not cover that lookup, so it is
        // reserved now: a refusal must come before the reply is consumed.
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let added = plan
            .as_ref()
            .map_or((0, 0), |plan| (plan.hosts.len(), plan.deferred.len()));
        let step = RunMeter::new(limits);
        lookup(
            &step,
            installed.hosts.len() + added.0,
            installed.deferred.len() + added.1,
        )?;
        self.spent(&step);
        self.commit(reply, plan);
        self.advance(limits)
    }

    /// Run `code` after the complete admission gate of [`Self::begin`] to
    /// its first Host request or its end.
    ///
    /// As for `begin`, a line refused here stays published in its
    /// [`CheckedSession`]; the caller withdraws it with
    /// [`CheckedSession::withdraw`].
    ///
    /// [`CheckedSession`]: super::CheckedSession
    /// [`CheckedSession::withdraw`]: super::CheckedSession::withdraw
    ///
    /// # Errors
    /// The refusals of `begin`, before any effect, with the old Machine
    /// untouched; afterwards, the refusals of `next_stop`.
    pub fn run(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        // `begin`'s proof already paid at least each step's lookup on every
        // counter (every Host binding and deferred transport it pushed
        // charged an edge and its work), so no step of a run that `begin`
        // admitted exceeds the same limits after the run is installed.
        self.begin(code, limits)?;
        self.advance(limits)
    }

    /// Run `code` applied to `input` after the complete admission gate of
    /// [`Self::begin_with_input`] to its first Host request or its end.
    ///
    /// # Errors
    /// As [`Self::run`], with the input refusals of `begin_with_input`.
    pub fn run_with_input(
        &mut self,
        code: &Executable,
        input: Value,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        self.begin_with_input(code, input, limits)?;
        self.advance(limits)
    }

    /// Run `code` applied to host input that `read` supplies only once
    /// the run can take it (C8): first the pure gate of code, input arity
    /// and the graph (for a text or bytes spot, applied to an empty input
    /// of that kind, which carries no code); then `read` is
    /// called exactly once with the spot's [`InputDescriptor`]; then the
    /// complete gate of [`Self::run_with_input`] proves the actual value
    /// against the current source and profile and commits the run.
    ///
    /// A run whose last line takes no input is [`Self::run`], and `read`
    /// is never called. A source revision published or withdrawn while
    /// `read` runs is seen by the final gate.
    ///
    /// # Errors
    /// `Refused` with the refusals of `run_with_input` (`InputArity` for
    /// more than one spot), before `read` is called or after it; `Reader`
    /// with `read`'s own error. Every refusal and reader error leaves the
    /// Machine, its waiting call, module inits and the Host untouched; the
    /// input `read` consumed is not rolled back.
    pub fn run_with_input_from<E>(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
        read: impl FnOnce(InputDescriptor) -> Result<Value, E>,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, AcquireError<E>> {
        let Some(descriptor) = self.input_gate(code, limits)? else {
            return Ok(self.run(code, limits)?);
        };
        let input = read(descriptor).map_err(AcquireError::Reader)?;
        Ok(self.run_with_input(code, input, limits)?)
    }

    /// Begin a stepped run of `code` applied to host input that `read`
    /// supplies, in the order of [`Self::run_with_input_from`].
    ///
    /// # Errors
    /// As [`Self::run_with_input_from`], with the refusals of
    /// [`Self::begin_with_input`] after the read.
    pub fn begin_with_input_from<E>(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
        read: impl FnOnce(InputDescriptor) -> Result<Value, E>,
    ) -> Result<(), AcquireError<E>> {
        let Some(descriptor) = self.input_gate(code, limits)? else {
            return Ok(self.begin(code, limits)?);
        };
        let input = read(descriptor).map_err(AcquireError::Reader)?;
        Ok(self.begin_with_input(code, input, limits)?)
    }

    /// Admit `code` for an external engine, in the order of
    /// [`Self::begin_with_input_from`] (the pure gate, then at most one
    /// `read`, then the complete gate), and install it without running it:
    /// the engine runs [`Self::external_program`] and hands each Host call
    /// it reaches to [`Self::dispatch_external`]. Returns the input `read`
    /// supplied, for the engine to apply; `None` when the last line takes
    /// no input.
    ///
    /// # Errors
    /// As [`Self::begin_with_input_from`]; every refusal precedes any
    /// install, and no handler runs here.
    pub fn begin_external<E>(
        &mut self,
        code: &Executable,
        limits: super::RunLimits,
        read: impl FnOnce(InputDescriptor) -> Result<Value, E>,
    ) -> Result<Option<Value>, AcquireError<E>> {
        let input = match self.input_gate(code, limits)? {
            Some(descriptor) => {
                Some(read(descriptor).map_err(AcquireError::Reader)?)
            }
            None => None,
        };
        self.enter(code, input.clone(), limits, true)?;
        Ok(input)
    }

    /// The program [`Self::begin_external`] installed, body for body as
    /// admitted; `None` without an external run.
    #[must_use]
    pub fn external_program(&self) -> Option<&crate::mir::Program> {
        self.installed.as_ref()?.external.as_ref()?;
        self.machine.program()
    }

    /// The resource pricing the admission gate chose for the installed run,
    /// as the VM applies it: true for ordinary prices, false for the full
    /// resource price. A program without resource declarations pays the
    /// same either way.
    #[must_use]
    pub const fn ordinary_resources(&self) -> bool {
        self.machine.ordinary_resources
    }

    /// Invoke the admitted handler for one Host call of the external run,
    /// once per call the engine reaches: `call` must name a direct call
    /// node of an admitted Host declaration in [`Self::external_program`],
    /// and its deferred generic transports must fit the actual arguments.
    /// Resource witnesses are projected from `call.result` on this call's
    /// meter, charged per projection. Grants stay the handler's policy.
    ///
    /// # Errors
    /// `InvalidCall` without an external run, for a declaration or node
    /// the admitted program does not pair, or for a `result` other than
    /// the site's own under `meanings`; `UnsupportedTransport` for an
    /// actual non-scalar deferred transport; a limit refusal. No handler
    /// runs on any refusal.
    pub fn dispatch_external(
        &self,
        host: &mut H,
        call: ExternalCall<'_>,
        limits: super::RunLimits,
    ) -> Result<R, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let sites = installed.external.as_ref().ok_or(RunError::InvalidCall)?;
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        meter.work(
            u64::try_from(sites.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        let site = sites
            .iter()
            .find(|site| {
                (site.node, site.declaration) == (call.node, call.declaration)
            })
            .ok_or(RunError::InvalidCall)?;
        let selector = site.selector;
        // The engine cannot choose the result type a handler issues or a
        // projection prices: it must be the site's own.
        let result = crate::vm::admission::external_site_result(
            program,
            (site.body, site.dest),
            call.meanings,
            &meter,
        )
        .map_err(|_| {
            meter
                .exhausted()
                .map_or(RunError::InvalidCall, RunError::from)
        })?;
        let result =
            crate::value::resource::Forest(result.into_iter().collect());
        if !result.0.first().is_some_and(|result| {
            crate::value::resource::type_equal(result, call.result)
        }) {
            return Err(RunError::InvalidCall);
        }
        let tables = program.tables.borrow();
        let (namespace, site) = tables
            .nodes
            .get(call.node)
            .map(|node| (node.namespace, node.span))
            .ok_or(RunError::InvalidCall)?;
        let at = Locator {
            span: site,
            ..Locator::default()
        };
        for obligation in &installed.deferred {
            meter.work(1)?;
            if obligation.declaration != call.declaration {
                continue;
            }
            let parameter = match obligation.place {
                TransportPlace::Parameter(position) => Some(position),
                TransportPlace::Result => None,
            };
            if !crate::vm::admission::scalar_transport(
                &self.machine,
                call.arguments,
                call.parameters,
                call.result,
                parameter,
            ) {
                return Err(RunError::UnsupportedTransport {
                    required: obligation.required,
                    at,
                });
            }
        }
        let entry = installed
            .profile
            .entry(selector, &meter)?
            .ok_or(RunError::InvalidContract { at })?;
        let machine = &self.machine;
        let mut project = |path: &[crate::value::resource::ResourceStep]| {
            crate::vm::admission::external_projection(
                machine,
                call.result,
                path,
                &meter,
            )
        };
        let reply = entry.invoke(
            host,
            Invocation {
                declaration: call.declaration,
                selector,
                site,
                namespace,
                tables: &tables,
                arguments: call.arguments,
                environment: call.environment,
                parameters: call.parameters,
                result: call.result,
                // The callee's selected witnesses, which the VM's checked
                // call shape carries, are not the engine's to name.
                meanings: &[],
                project: &mut project,
            },
        );
        drop(tables);
        self.spent(&meter);
        Ok(reply)
    }

    /// The pure gate before any input is read: code, then arity, then the
    /// graph. For a text or bytes spot the graph includes main's result
    /// applied to an empty input of that kind; otherwise it covers what the
    /// run reaches before that application. `None` when the last line
    /// takes no input.
    fn input_gate(
        &self,
        code: &Executable,
        limits: super::RunLimits,
    ) -> Result<Option<InputDescriptor>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let prepared = self.prepare_code(code, &meter)?;
        let descriptor = crate::vm::admission::input_spot(
            prepared.program(),
            &meter,
            |spot, tables| {
                super::input::describe(spot, tables, prepared.prelude(), &meter)
            },
        );
        let descriptor = match descriptor {
            Err(RunError::InputArity { spots: 0 }) => return Ok(None),
            other => other?,
        };
        // Text and bytes carry no code; an empty one stands for any, so the
        // graph the input is applied to is proved before it is read.
        let placeholder = match descriptor {
            InputDescriptor::Text => Some(Value::text("")),
            InputDescriptor::Bytes => Some(Value::bytes(&[])),
            InputDescriptor::Other => None,
        };
        let roots = super::graph::InputRoots {
            callables: Vec::new(),
        };
        meter.nodes(1)?;
        let facts = Rc::new(super::graph::EntryFacts::collect(
            &prepared,
            &self.machine,
            &meter,
        )?);
        self.prove(
            &self.profile,
            &prepared,
            roots,
            placeholder.as_ref(),
            Some(&facts),
            &meter,
        )?;
        self.spent(&meter);
        Ok(Some(descriptor))
    }

    /// End the run in progress without invoking the Host or undoing any
    /// effect. The owed call, dispatched or not, is dropped: its `CallId`
    /// is stale from now on, and a late reply to it is `InvalidCall`. The
    /// machine is no longer paused, so a checked withdrawal is accepted.
    /// Nothing else changes: globals, module inits, lines, charges, the
    /// profile and the installed code stay.
    ///
    /// Returns true when a run was abandoned. False, as for the ordinary
    /// Machine, leaves an already queued terminal stop intact; consume it
    /// with `next_stop`.
    pub fn abandon(&mut self) -> bool {
        self.owed = None;
        if let Some(installed) = &mut self.installed {
            installed.facts = None;
            installed.root = None;
        }
        self.machine.abandon()
    }

    /// The value each line of the runs so far ended with, by line node.
    #[must_use]
    pub fn lines(&self) -> &[(usize, Value)] {
        self.machine.lines()
    }

    /// The frames of the run in progress, the innermost last; empty
    /// between runs.
    #[must_use]
    pub fn frames(&self) -> &[crate::vm::Frame] {
        self.machine.frames()
    }

    /// The values the runs so far stored for value definitions, by index
    /// into the tables' definitions.
    pub fn globals(&self) -> impl Iterator<Item = (usize, &Value)> {
        self.machine.globals()
    }

    /// The charge units of the run in progress, or of the last run.
    #[must_use]
    pub const fn charged(&self) -> u64 {
        self.machine.charged()
    }

    /// The ordinary VM budget of each run; `None` is unbounded.
    #[must_use]
    pub const fn budget(&self) -> Option<u64> {
        self.machine.budget()
    }

    /// The ordinary VM budget of the runs to come; `None` is unbounded.
    pub const fn set_budget(&mut self, budget: Option<u64>) {
        self.machine.set_budget(budget);
    }

    /// A read-only view of the code installed so far, or `None` before the
    /// first run. See [`RunView`].
    #[must_use]
    pub fn view(&self) -> Option<RunView<'_>> {
        let program = self.machine.program()?;
        Some(RunView {
            tables: program.tables.borrow(),
            program,
        })
    }

    /// Replace the profile later runs, requests and reply code bind to.
    ///
    /// Between runs, `profile` is simply taken; the next run is proved
    /// against it. An ended run with its terminal result still queued counts
    /// as between runs: replacement needs no re-proof, although
    /// [`Self::withdraw`] still returns [`RunError::RunPaused`] until
    /// [`Self::next_stop`] consumes that result.
    /// A run is paused from [`Self::begin`] until it ends, even when no call
    /// is owed and no stop is queued. A paused run is first re-proved, purely,
    /// against `profile`: the graph its admission traced from the entries, its
    /// input and every accepted callable-carrying reply, over the current
    /// Machine. That graph contains everything the run can still reach.
    /// On acceptance the run's bindings move to `profile` and its epoch
    /// advances; an owed call, dispatched or not, keeps its `CallId` and its
    /// original binding until it retires.
    ///
    /// # Errors
    /// The graph refusals of `begin` (`MissingMember`,
    /// `IncompatibleInterface`, `UnsupportedTransport`, `Incomplete`,
    /// `LimitExceeded`, ...). A refusal leaves the Machine, the owed call, the profile, the
    /// epoch and the run's bindings unchanged.
    pub fn replace_profile(
        &mut self,
        profile: Rc<Profile<'binding, H, R>>,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        let paused = !crate::vm::admission::idle(&self.machine)
            && (crate::vm::admission::waiting(&self.machine)
                || crate::vm::admission::stop_ready(&self.machine));
        let Some(installed) = self.installed.as_ref().filter(|_| paused) else {
            self.profile = profile;
            return Ok(());
        };
        let meter = Rc::new(RunMeter::new(limits));
        let prepared = self.prepare_installed(installed, &meter)?;
        let mut roots = super::graph::InputRoots {
            callables: Vec::new(),
        };
        if let Some(input) = &installed.input {
            let found = if let Some(root) = &installed.root {
                let shape = crate::vm::admission::root_application(
                    prepared.program(),
                    prepared.shapes(),
                    &root.0,
                    true,
                    &meter,
                )?
                .ok_or(RunError::InvalidCall)?;
                super::graph::InputRoots::collect(
                    input,
                    &shape.parameters()[0],
                    &prepared.program().tables.borrow(),
                    prepared.prelude(),
                    &meter,
                )?
            } else {
                crate::vm::admission::input_spot(
                    prepared.program(),
                    &meter,
                    |spot, tables| {
                        super::graph::InputRoots::collect(
                            input,
                            spot,
                            tables,
                            prepared.prelude(),
                            &meter,
                        )
                    },
                )?
            };
            roots.callables.extend(found.callables);
        }
        for (value, ty) in &installed.replies {
            let found = super::graph::InputRoots::collect(
                value,
                ty,
                &prepared.program().tables.borrow(),
                prepared.prelude(),
                &meter,
            )
            .map_err(|error| match error {
                RunError::InputMismatch { .. }
                | RunError::InvalidInputReference { .. } => {
                    RunError::InvalidReply
                }
                other => other,
            })?;
            roots.callables.extend(found.callables);
        }
        // Natives are intrinsic, not profile members: the installed table
        // stays. Only Host bindings and their transports move.
        let (hosts, _, deferred) = self
            .prove(
                &profile,
                &prepared,
                roots,
                installed.input.as_ref(),
                installed.facts.as_ref(),
                &meter,
            )
            .map_err(|error| match error {
                RunError::InputMismatch { .. }
                | RunError::InvalidInputReference { .. } => {
                    RunError::InvalidReply
                }
                other => other,
            })?;
        self.spent(&meter);
        let installed = self.installed.as_mut().ok_or(RunError::InvalidCall)?;
        // Subsequent calls belong to the new route. A pending reply keeps
        // its frozen shape and the original binding that produced the request.
        self.machine.ordinary_resources = false;
        installed.hosts = hosts;
        installed.deferred = deferred;
        installed.profile = Rc::clone(&profile);
        installed.epoch += 1;
        self.profile = profile;
        Ok(())
    }

    /// Apply a checked source withdrawal to this machine, as the ordinary
    /// `Machine::withdraw` after `Session::withdraw`: the installed program
    /// moves to the withdrawal's post-journal catalog and forgets the
    /// withdrawn line's definitions, globals, tests and module inits.
    /// Retained bodies of the live prefix stay usable; later lines may
    /// reuse the freed indices under fresh creation generations.
    ///
    /// # Errors
    /// `InvalidWithdrawal` unless the ticket comes from the producer of the
    /// installed code and names a line this machine joined and has not
    /// withdrawn or moved past (foreign, never joined or duplicate).
    /// `RunPaused` while a run is in progress, even with no owed call or
    /// queued stop. Paused code may still reach the line. Even after the run
    /// ends, a queued terminal result must be consumed with [`Self::next_stop`]
    /// before withdrawal; [`Self::replace_profile`] already accepts a
    /// replacement without re-proof in that state. Every refusal leaves the
    /// machine unchanged.
    pub fn withdraw(
        &mut self,
        withdrawal: &CheckedWithdrawal,
    ) -> Result<(), RunError> {
        let installed = self.installed.as_mut().filter(|installed| {
            Rc::ptr_eq(&installed.code.0.owner, &withdrawal.owner)
                && withdrawal.removed_revision <= installed.catalog.revision
                && installed.catalog.revision < withdrawal.catalog.revision
        });
        let Some(installed) = installed else {
            return Err(RunError::InvalidWithdrawal);
        };
        if crate::vm::admission::waiting(&self.machine)
            || crate::vm::admission::stop_ready(&self.machine)
        {
            return Err(RunError::RunPaused);
        }
        crate::vm::admission::withdraw_installed(
            &mut self.machine,
            Rc::clone(&withdrawal.catalog.tables),
            &withdrawal.original,
        );
        installed.catalog = Rc::clone(&withdrawal.catalog);
        installed.facts = None;
        Ok(())
    }

    /// Step to the next Host request or the end of the run.
    pub(super) fn advance(
        &mut self,
        limits: super::RunLimits,
    ) -> Result<Outcome<Result<Value, crate::vm::Fault>>, RunError> {
        loop {
            match self.next_stop(limits)? {
                Stop::Request(request) => return Ok(Outcome::Request(request)),
                Stop::Done(result) => return Ok(Outcome::Done(result)),
                Stop::Before(_) | Stop::After(..) => {}
            }
        }
    }
}

/// The bound binding lookup a step pays before it runs: a refusal after
/// the step would lose the Request it emits.
fn lookup(
    meter: &RunMeter,
    hosts: usize,
    deferred: usize,
) -> Result<(), RunError> {
    let count = |items: usize| {
        u64::try_from(items).map_err(|_| meter.refuse(super::RunBound::Work))
    };
    meter.work(count(hosts)?)?;
    meter.work(count(deferred)?)?;
    meter.edges(deferred)?;
    Ok(())
}

/// One direct call site of an admitted Host declaration in an external run.
struct ExternalSite {
    /// The IR node of the call terminator.
    node: usize,
    declaration: usize,
    selector: usize,
    /// The body of the block and the terminator's destination local, whose
    /// type is the call's result type.
    body: usize,
    dest: usize,
}

/// Each block of `program` whose terminator calls an admitted Host
/// declaration directly.
fn external_sites(
    program: &crate::mir::Program,
    hosts: &[(usize, usize)],
    meter: &RunMeter,
) -> Result<Vec<ExternalSite>, RunError> {
    let mut sites = Vec::new();
    let blocks = program.bodies.iter().enumerate().flat_map(|(body, code)| {
        code.blocks.iter().map(move |block| (body, block))
    });
    for (body, block) in blocks {
        meter.work(1)?;
        let crate::mir::Terminator::Call {
            callee:
                crate::mir::Callee::Host(declaration)
                | crate::mir::Callee::Native(declaration),
            dest,
            ..
        } = &block.terminator
        else {
            continue;
        };
        let Some(node) = block.nodes.last() else {
            continue;
        };
        meter.work(
            u64::try_from(hosts.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if let Some((_, selector)) =
            hosts.iter().find(|(admitted, _)| admitted == declaration)
        {
            meter.edges(1)?;
            sites.push(ExternalSite {
                node: *node,
                declaration: *declaration,
                selector: *selector,
                body,
                dest: *dest,
            });
        }
    }
    Ok(sites)
}

/// What an accepted reply adds to the current run's bindings.
struct ReplyPlan {
    hosts: Vec<(usize, usize)>,
    deferred: Vec<Deferred>,
    natives: Option<(Vec<usize>, Rc<crate::vm::Natives>)>,
    /// The reply value and its owed result type, kept as a live root.
    root: (Value, crate::ir::Type),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TransportPlace {
    Parameter(usize),
    Result,
}
struct DeferredTransport<'trace> {
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only tests read which trace call an obligation borrows"
        )
    )]
    call: &'trace super::graph::Call,
    place: TransportPlace,
    declaration: usize,
    required: usize,
}
struct Bindings<'trace> {
    hosts: Vec<(usize, usize)>,
    natives: Vec<usize>,
    // These borrow the actual proof owner; they are not a run permission.
    deferred: Vec<DeferredTransport<'trace>>,
}
impl<'binding, H, R> CheckedMachine<'binding, H, R> {
    #[allow(
        clippy::too_many_lines,
        reason = "one metered pass over traced calls with an arm per call kind"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn prove_calls<'trace>(
        profile: &Profile<'binding, H, R>,
        prepared: &crate::vm::admission::PreparedProgram,
        trace: &'trace super::graph::Trace<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<Bindings<'trace>, RunError> {
        let program = prepared.program();
        let tables = program.tables.borrow();
        meter.nodes(3)?;
        let mut result = Bindings {
            hosts: Vec::new(),
            natives: Vec::new(),
            deferred: Vec::new(),
        };
        let count = trace
            .calls
            .len()
            .checked_add(trace.default_operations())
            .ok_or_else(|| meter.refuse(super::RunBound::Work))?;
        for operation in 0..count {
            meter.work(1)?;
            let (call_index, selected) = if operation < trace.calls.len() {
                (operation, None)
            } else {
                let Some((call, declaration, shape)) = trace
                    .default_operation(operation - trace.calls.len(), meter)?
                else {
                    continue;
                };
                (call, Some((declaration, shape)))
            };
            let call = &trace.calls[call_index];
            let shape = selected
                .map_or_else(|| call.shape.as_ref(), |(_, shape)| shape);
            let at = Locator {
                body: Some(call.site.0),
                block: Some(call.site.1),
                ..Locator::default()
            };
            let invalid = || RunError::InvalidContract { at };
            let block = program
                .bodies
                .get(call.site.0)
                .and_then(|body| body.blocks.get(call.site.1))
                .ok_or_else(invalid)?;
            let crate::mir::Terminator::Call { callee, .. } = &block.terminator
            else {
                return Err(invalid());
            };
            let (declaration, catalog) = match callee {
                crate::mir::Callee::Host(declaration)
                | crate::mir::Callee::Native(declaration)
                    if selected.is_none() =>
                {
                    (
                        *declaration,
                        prepared
                            .owners()
                            .get(call.site.0)
                            .ok_or_else(invalid)?
                            .as_ref(),
                    )
                }
                crate::mir::Callee::Derived {
                    kind: crate::ir::Derived::Default,
                    ..
                } => {
                    let Some((declaration, _)) = selected else {
                        continue;
                    };
                    (declaration, prepared.target_catalog())
                }
                // A `Self.x` row the VM selects by its witness meaning runs
                // its native; install it like a direct native call.
                crate::mir::Callee::Dispatch { .. } if selected.is_none() => {
                    let Some(declaration) =
                        trace.meaning_intrinsic(program, call_index, meter)?
                    else {
                        continue;
                    };
                    (declaration, prepared.target_catalog())
                }
                _ => continue,
            };
            let original =
                tables.declarations.get(declaration).ok_or_else(invalid)?;
            let intrinsic =
                Some(original.namespace) == tables.prelude_namespace;
            if intrinsic {
                catalog.prove_intrinsic(
                    declaration,
                    prepared.intrinsics(),
                    meter,
                    at,
                )?;
                meter.work(
                    u64::try_from(result.natives.len())
                        .map_err(|_| meter.refuse(super::RunBound::Work))?,
                )?;
                if !result.natives.contains(&declaration) {
                    meter.edges(1)?;
                    result.natives.push(declaration);
                }
                continue;
            }
            let required = if selected.is_some() {
                let mut selector = None;
                for target in &tables.host_targets {
                    meter.work(1)?;
                    if !matches!(target.target, crate::ir::Implementation::Declared(index) if index == declaration)
                    {
                        continue;
                    }
                    for (index, candidate) in
                        catalog.interface.members().iter().enumerate()
                    {
                        meter.work(1)?;
                        if candidate.member.declaration == target.site
                            && same_origin(
                                &candidate.member.origin,
                                &target.origin,
                                meter,
                            )?
                        {
                            if selector.is_some_and(|prior| prior != index) {
                                return Err(invalid());
                            }
                            selector = Some(index);
                        }
                    }
                }
                selector.ok_or_else(invalid)?
            } else {
                let (_, source) = crate::vm::admission::call_contract(
                    program, call.site, meter,
                )?
                .ok_or_else(invalid)?;
                let mut authentic = false;
                for target in &tables.host_targets {
                    meter.work(1)?;
                    if target.site == source.member.declaration
                        && same_origin(
                            &target.origin,
                            &source.member.origin,
                            meter,
                        )?
                    {
                        if !matches!(target.target, crate::ir::Implementation::Declared(index) if index == declaration)
                        {
                            return Err(invalid());
                        }
                        authentic = true;
                    }
                }
                if !authentic {
                    return Err(invalid());
                }
                source_selector(&catalog.interface, source, meter, at)?
            };
            let target = profile.interface();
            let selector = crate::infer::interface::corresponding(
                target,
                &catalog.interface,
                required,
                super::Limits {
                    modules: usize::MAX,
                    members: usize::MAX,
                    nodes: usize::MAX,
                    work: u64::MAX,
                },
                Rc::clone(meter),
            )
            .map_err(|error| {
                if let Some(bound) = meter.exhausted() {
                    return RunError::LimitExceeded { bound, at };
                }
                match error {
                    super::Error::MissingMember { .. } => {
                        RunError::MissingMember { required, at }
                    }
                    super::Error::IncompatibleInterface { .. } => {
                        RunError::IncompatibleInterface { required, at }
                    }
                    _ => invalid(),
                }
            })?;
            let entry = profile
                .entry(selector, meter)?
                .ok_or(RunError::MissingMember { required, at })?;
            if entry.transport() == super::profile::Transport::Scalar {
                for (position, ty) in shape
                    .parameters()
                    .iter()
                    .chain(core::iter::once(shape.result()))
                    .enumerate()
                {
                    meter.nodes(1)?;
                    meter.work(1)?;
                    let prelude = prepared.prelude();
                    if matches!(
                        ty,
                        crate::ir::Type::Parameter(_)
                            | crate::ir::Type::Session(_)
                    ) {
                        meter.nodes(1)?;
                        meter.edges(1)?;
                        let place = if position == shape.parameters().len() {
                            TransportPlace::Result
                        } else {
                            TransportPlace::Parameter(position)
                        };
                        result.deferred.push(DeferredTransport {
                            call,
                            place,
                            declaration,
                            required,
                        });
                    } else if !matches!(ty, crate::ir::Type::Unit)
                        && !matches!(ty, crate::ir::Type::Meaning {index, arguments}
                            if arguments.is_empty() && [prelude.bool, prelude.integer, prelude.f32, prelude.f64, prelude.string].contains(&Some(*index)))
                    {
                        return Err(RunError::UnsupportedTransport {
                            required,
                            at,
                        });
                    }
                }
            }
            meter.work(
                u64::try_from(result.hosts.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            if let Some((_, prior)) = result
                .hosts
                .iter()
                .find(|(original, _)| *original == declaration)
            {
                if *prior != selector {
                    return Err(invalid());
                }
            } else {
                meter.edges(1)?;
                result.hosts.push((declaration, selector));
            }
        }
        Self::valid_natives(
            prepared,
            trace,
            &tables,
            &mut result.natives,
            meter,
        )?;
        Ok(result)
    }

    /// Add every other valid Prelude native to the traced ones. A walk by
    /// tag (a packed payload's `show`, `eq` or `cmp`) selects a primitive
    /// row at run time by whether its native is installed, so the install
    /// cannot depend on which calls the trace saw. A declaration that fails
    /// correspondence or names no native stays uninstalled; a traced use of
    /// one was already refused above. When it is a row of a member some
    /// traced call walks by tag, that walk would route to it and fault, so
    /// the run is refused here, at that call, with its typed error.
    fn valid_natives(
        prepared: &crate::vm::admission::PreparedProgram,
        trace: &super::graph::Trace<'_>,
        tables: &crate::ir::Tables,
        natives: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.nodes(tables.declarations.len())?;
        let mut installed = alloc::vec![false; tables.declarations.len()];
        for &declaration in natives.iter() {
            meter.work(1)?;
            if let Some(seen) = installed.get_mut(declaration) {
                *seen = true;
            }
        }
        let mut skipped = Vec::new();
        for (declaration, original) in tables.declarations.iter().enumerate() {
            meter.work(1)?;
            if installed[declaration]
                || Some(original.namespace) != tables.prelude_namespace
            {
                continue;
            }
            let proved = prepared.target_catalog().prove_intrinsic(
                declaration,
                prepared.intrinsics(),
                meter,
                Locator::default(),
            );
            if let Err(error) = proved {
                if meter.exhausted().is_some() {
                    return Err(error);
                }
                meter.edges(1)?;
                skipped.push(declaration);
                continue;
            }
            let valid = crate::vm::admission::has_checked_native(
                tables,
                declaration,
                meter,
            )?;
            meter.edges(1)?;
            if valid {
                natives.push(declaration);
            } else {
                skipped.push(declaration);
            }
        }
        if skipped.is_empty() {
            return Ok(());
        }
        for (declaration, at) in
            Self::routed_rows(prepared.program(), trace, tables, meter)?
        {
            meter.work(
                u64::try_from(skipped.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            if skipped.contains(&declaration) {
                prepared.target_catalog().prove_intrinsic(
                    declaration,
                    prepared.intrinsics(),
                    meter,
                    at,
                )?;
                return Err(RunError::MissingIntrinsic { declaration, at });
            }
        }
        Ok(())
    }

    /// The declared rows of the members the traced calls walk by tag, each
    /// with the first such call: per member, not per walked type.
    fn routed_rows(
        program: &crate::mir::Program,
        trace: &super::graph::Trace<'_>,
        tables: &crate::ir::Tables,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<(usize, Locator)>, RunError> {
        let members = crate::vm::admission::routed_members(tables, meter)?;
        let mut reached = [None; 8];
        for call in &trace.calls {
            meter.work(1)?;
            let at = Locator {
                body: Some(call.site.0),
                block: Some(call.site.1),
                ..Locator::default()
            };
            let Some(crate::mir::Terminator::Call { callee, .. }) = program
                .bodies
                .get(call.site.0)
                .and_then(|body| body.blocks.get(call.site.1))
                .map(|block| &block.terminator)
            else {
                return Err(RunError::InvalidContract { at });
            };
            let labels = crate::vm::admission::walked_labels(
                program,
                callee,
                &call.shape,
                meter,
            )?;
            for (slot, member) in reached.iter_mut().zip(members) {
                meter.work(1)?;
                let Some(member) = member else { continue };
                let dispatch = tables
                    .dispatch
                    .get(member)
                    .ok_or(RunError::InvalidContract { at })?;
                if slot.is_none()
                    && (matches!(callee, crate::mir::Callee::Dispatch { member: own, .. } if *own == member)
                        || labels.contains(&dispatch.label.as_str()))
                {
                    *slot = Some(at);
                }
            }
        }
        let mut rows = Vec::new();
        for (at, member) in reached.into_iter().zip(members) {
            let (Some(at), Some(member)) = (at, member) else {
                continue;
            };
            for row in &tables.dispatch[member].rows {
                meter.work(1)?;
                if let crate::ir::Implementation::Declared(declaration) =
                    row.target
                {
                    meter.edges(1)?;
                    rows.push((declaration, at));
                }
            }
        }
        Ok(rows)
    }
}

fn same_origin(
    left: &crate::resolve::Origin,
    right: &crate::resolve::Origin,
    meter: &RunMeter,
) -> Result<bool, RunError> {
    const fn bytes(origin: &crate::resolve::Origin) -> usize {
        match origin {
            crate::resolve::Origin::Host(name)
            | crate::resolve::Origin::File(name) => name.len(),
            _ => 0,
        }
    }
    let length = bytes(left)
        .checked_add(bytes(right))
        .ok_or_else(|| meter.refuse(super::RunBound::Work))?;
    meter.work(
        u64::try_from(length)
            .map_err(|_| meter.refuse(super::RunBound::Work))?,
    )?;
    Ok(left == right)
}

fn source_selector(
    interface: &super::Interface,
    source: &super::SourceContract,
    meter: &RunMeter,
    at: Locator,
) -> Result<usize, RunError> {
    let mut selected = None;
    for (index, candidate) in interface.members().iter().enumerate() {
        meter.work(1)?;
        if candidate.member.declaration == source.member.declaration
            && same_origin(
                &candidate.member.origin,
                &source.member.origin,
                meter,
            )?
            && selected.replace(index).is_some()
        {
            return Err(RunError::InvalidContract { at });
        }
    }
    selected.ok_or(RunError::InvalidContract { at })
}

/// A captured global stays current while its own definition and every
/// code reference of its value keep, in `latest`, the generation they had
/// in `origin`: an unset, withdrawn or regenerated one is stale.
fn current_global(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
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
    crate::vm::admission::transfer_value_generations(
        program, shapes, value, origin, latest, meter,
    )
}

/// Original Joining deduplicates only overlapping populated indexed entries.
/// Authenticate those identities before it can reuse their physical body map.
fn validate_join_keys(
    kept: &crate::mir::Program,
    incoming: &crate::mir::Program,
    origin: &Catalog,
    target: &Catalog,
    meter: &RunMeter,
) -> Result<(), RunError> {
    use super::producer::Space;
    for (space, old, new) in [
        (
            Space::Definition,
            kept.definitions.as_slice(),
            incoming.definitions.as_slice(),
        ),
        (
            Space::Definition,
            kept.globals.as_slice(),
            incoming.globals.as_slice(),
        ),
        (
            Space::Test,
            kept.tests.as_slice(),
            incoming.tests.as_slice(),
        ),
    ] {
        for (index, (old, new)) in old.iter().zip(new).enumerate() {
            meter.work(1)?;
            if let (Some(old), Some(new)) = (old, new) {
                if *old >= kept.bodies.len() || *new >= incoming.bodies.len() {
                    return Err(RunError::InvalidReference {
                        at: Locator::default(),
                    });
                }
                let original = origin.generations.get(space, index);
                if original.is_none()
                    || original != target.generations.get(space, index)
                {
                    return Err(RunError::StaleContext {
                        at: Locator::default(),
                    });
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod bounds_tests;
#[cfg(test)]
mod caller_tests;
#[cfg(test)]
mod checkpoint_tests;
#[cfg(test)]
mod dispatch_tests;
#[cfg(test)]
mod external_tests;
#[cfg(test)]
mod replace_tests;
#[cfg(test)]
mod reply_tests;
#[cfg(test)]
mod run_tests;
#[cfg(test)]
mod test_host;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod withdraw_tests;

#[cfg(test)]
mod authority_tests;

#[cfg(test)]
mod value_proof_tests;

#[cfg(test)]
mod reply_metadata_tests;

#[cfg(test)]
mod entry_fact_tests;
