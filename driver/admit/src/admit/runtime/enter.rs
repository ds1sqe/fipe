//! Preparing code, checking inputs and installing ordinary and retained runs.

use super::machine::{
    begin_retained_call, prepare_root, queue_retained_data, root_application,
    transfer_shapes, transfer_value_generations, PreparedProgram, ReadyProgram,
    SharedProgram,
};
use super::{
    external::external_sites,
    proof::{joined_or_apart, Proved, RetainedProof},
    Catalog, CheckedMachine, Deferred, Executable, ExternalSite, Installed,
    RetainedEntry, RunError, RunMeter, Value,
};
use crate::{
    admit::{AcquireError, InputDescriptor},
    hir::Ingress,
    meter::Locator,
    vm::shape::InvocationShape,
};
use alloc::{rc::Rc, vec::Vec};

/// What the gate proved for one entry, ready to be installed.
pub(super) struct Entered {
    ready: ReadyProgram,
    facts: Rc<super::graph::EntryFacts>,
    hosts: Vec<(usize, usize)>,
    natives: Vec<usize>,
    deferred: Vec<Deferred>,
    external: Option<Vec<ExternalSite>>,
    ordinary: bool,
    coverage: Option<Rc<super::super::transfer::source::Coverage>>,
}

/// What the gate proved for a retained root: its shape if it is applied, the
/// modules it may start, its calls and the program.
type EnteredRoot = (Option<InvocationShape>, Vec<bool>, Proved, ReadyProgram);

/// An entry proved for a fresh machine, kept to install in many.
pub(super) struct SharedEntry {
    program: SharedProgram,
    hosts: Vec<(usize, usize)>,
    natives: Vec<usize>,
    deferred: Vec<Deferred>,
    ordinary: bool,
}
impl Entered {
    /// Keep an entry proved on a machine with no run, begun as no external
    /// run, so that a new machine installs the same proof.
    pub(super) fn shared(self) -> SharedEntry {
        debug_assert!(self.external.is_none() && self.coverage.is_none());
        SharedEntry {
            program: self.ready.shared(),
            hosts: self.hosts,
            natives: self.natives,
            deferred: self.deferred,
            ordinary: self.ordinary,
        }
    }
}
impl SharedEntry {
    pub(super) const fn program(&self) -> &SharedProgram {
        &self.program
    }
    pub(super) fn entered(&self) -> Entered {
        Entered {
            ready: self.program.ready(),
            // The machine of an admission has no globals, so its facts are
            // empty (`EntryFacts::collect`): nothing to keep.
            facts: Rc::new(super::graph::EntryFacts::default()),
            hosts: self.hosts.clone(),
            natives: self.natives.clone(),
            deferred: self.deferred.clone(),
            external: None,
            ordinary: self.ordinary,
            coverage: None,
        }
    }
}

impl<'handler, H, R> CheckedMachine<'handler, H, R> {
    /// Authenticate source and index reuse before the original scratch join.
    /// Installation still requires the graph, offers and event checks to pass.
    /// [`Executable::to_run`] selects the catalog of a new run.
    pub(super) fn prepare_code(
        &self,
        code: &Executable,
        meter: &Rc<RunMeter>,
    ) -> Result<super::machine::PreparedProgram, RunError> {
        // The numbers of two producers' catalogs say nothing of each other.
        let installed = self
            .installed
            .as_ref()
            .filter(|old| Rc::ptr_eq(&old.code.0.owner, &code.0.owner))
            .map(|old| &old.catalog);
        let code = code.to_run(installed, meter)?;
        Ok(self
            .prepare_in_catalog(&code, meter)?
            .starting(&self.machine))
    }

    /// The paused run's own code in the catalog it was admitted with: a
    /// source revision published meanwhile never edits active code.
    pub(super) fn prepare_installed(
        &self,
        installed: &Installed<'handler, H, R>,
        meter: &Rc<RunMeter>,
    ) -> Result<super::machine::PreparedProgram, RunError> {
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
            return super::machine::prepare_root(
                &self.machine,
                &installed.code,
                &installed.bodies,
                &installed.catalog,
                modules.unwrap_or(&all_modules),
                meter,
            );
        }
        // The same charge as `to_run` for code in its own catalog.
        meter.work(1)?;
        meter.edges(2)?;
        self.prepare_in_catalog(&installed.code, meter)
    }

    fn prepare_in_catalog(
        &self,
        code: &Executable,
        meter: &Rc<RunMeter>,
    ) -> Result<super::machine::PreparedProgram, RunError> {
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
        super::machine::prepare_program(
            &self.machine,
            code,
            kept.map_or(&[], |installed| installed.bodies.as_slice()),
            kept.map(|installed| &installed.catalog),
            kept.is_none(),
            meter,
        )
    }

    pub(in super::super) fn enter_root(
        &mut self,
        owner: &Rc<()>,
        root: &Value,
        origin: Option<&Executable>,
        input: Option<Value>,
        limits: super::RunLimits,
    ) -> Result<(), RunError> {
        let mut input = input.map(RetainedEntry);
        let entered = joined_or_apart(|joining| {
            self.prove_root(
                owner,
                root,
                origin,
                input.as_ref(),
                limits,
                joining,
            )
        })?;
        let Some((shape, modules, proved, ready)) = entered else {
            self.enter_data_root(root);
            return Ok(());
        };
        let (hosts, natives, deferred) = proved;
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;
        let catalog = Rc::clone(&installed.catalog);
        let coverage = installed.coverage.as_ref().map(Rc::clone);
        let epoch = installed.epoch
            + u64::from(!Rc::ptr_eq(&installed.offers, &self.offers));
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
            offers: Rc::clone(&self.offers),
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
            begin_retained_call(
                &mut self.machine,
                root.clone(),
                input.as_mut().map(RetainedEntry::take),
                shape,
                modules,
            );
        } else {
            queue_retained_data(&mut self.machine, root.clone());
        }
        Ok(())
    }

    /// The part of `enter_root` that proves, up to its last charge: `None`
    /// for data, which needs no proof. Nothing of the Machine changes.
    fn prove_root(
        &self,
        owner: &Rc<()>,
        root: &Value,
        origin: Option<&Executable>,
        input: Option<&RetainedEntry>,
        limits: super::RunLimits,
        joining: bool,
    ) -> Result<Option<EnteredRoot>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        meter.work(1)?;
        if !Rc::ptr_eq(owner, &self.identity) {
            return Err(RunError::InvalidCall);
        }

        let source = root_needs_source(root, &meter)?;
        if !source {
            if input.is_some() {
                return Err(RunError::InputArity { spots: 0 });
            }
            meter.nodes(1)?;
            meter.edges(1)?;
            self.spent(&meter);
            return Ok(None);
        }
        let origin = origin.ok_or(RunError::InvalidCall)?;
        let installed = self.installed.as_ref().ok_or(RunError::InvalidCall)?;

        let (latest, shape) = self.retained_application(
            installed,
            origin,
            root,
            input.is_some(),
            &meter,
        )?;
        let modules = retained_modules(installed, shape.is_some(), &meter)?;
        let prepared = prepare_root(
            &self.machine,
            &installed.code,
            &installed.bodies,
            &installed.catalog,
            &modules,
            &meter,
        )?
        .starting(&self.machine);

        let roots =
            retained_roots(root, input, shape.as_ref(), &prepared, &meter)?;
        let proved = self.prove_retained(
            &self.offers,
            &prepared,
            roots,
            shape.as_ref().map(|_| (root, input.map(|input| &input.0))),
            RetainedProof {
                coverage: installed.coverage.as_deref(),
                target: &latest,
                joining,
            },
            &meter,
        )?;
        meter.edges(6 + usize::from(input.is_some()))?;
        let ready = prepared.finish(&proved.1, &meter)?;
        self.spent(&meter);
        Ok(Some((shape, modules, proved, ready)))
    }

    fn enter_data_root(&mut self, root: &Value) {
        if let Some(installed) = &mut self.installed {
            installed.clear_values();
        }
        self.runs += 1;
        self.terminal = None;
        self.owed = None;
        self.data_entry = true;
        queue_retained_data(&mut self.machine, root.clone());
    }

    fn retained_application(
        &self,
        installed: &Installed<'handler, H, R>,
        origin: &Executable,
        root: &Value,
        has_input: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<(Rc<Catalog>, Option<InvocationShape>), RunError> {
        if !Rc::ptr_eq(&origin.0.owner, &installed.code.0.owner) {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        let latest = origin
            .0
            .owner
            .latest(meter)?
            .ok_or(RunError::MissingProducer)?;
        let program = self.machine.program().ok_or(RunError::InvalidCall)?;
        transfer_value_generations(
            program,
            transfer_shapes(&self.machine),
            root,
            &origin.0.catalog,
            &latest,
            meter,
        )?;
        let shape = root_application(
            program,
            transfer_shapes(&self.machine),
            root,
            has_input,
            meter,
        )?;
        Ok((latest, shape))
    }

    /// Begin a stepped run of `code` after the complete admission gate.
    ///
    /// A line refused here stays published in its [`CheckedSession`]:
    /// admission refuses execution, not the source. A caller that will not
    /// run the line again withdraws it with [`CheckedSession::withdraw`].
    ///
    /// [`CheckedSession`]: super::super::CheckedSession
    /// [`CheckedSession::withdraw`]: super::super::CheckedSession::withdraw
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
    pub(super) fn enter(
        &mut self,
        code: &Executable,
        input: Option<crate::value::Value>,
        limits: super::RunLimits,
        external_run: bool,
    ) -> Result<(), RunError> {
        let mut input = input.map(RetainedEntry);
        let value = input.as_ref().map(|input| &input.0);
        let entered = self.prove_entry(code, value, limits, external_run)?;
        let value = input.as_mut().map(RetainedEntry::take);
        self.install_entry(entered, value, external_run);
        Ok(())
    }

    /// The part of `enter` that proves: prepare the code, check the input
    /// against its spot, collect the entry facts and prove the graph, up to
    /// the last charge of the entry. Nothing of the Machine changes.
    pub(super) fn prove_entry(
        &self,
        code: &Executable,
        input: Option<&crate::value::Value>,
        limits: super::RunLimits,
        external_run: bool,
    ) -> Result<Entered, RunError> {
        joined_or_apart(|joining| {
            self.prove_entry_using(code, input, limits, external_run, joining)
        })
    }

    fn prove_entry_using(
        &self,
        code: &Executable,
        input: Option<&crate::value::Value>,
        limits: super::RunLimits,
        external_run: bool,
        joining: bool,
    ) -> Result<Entered, RunError> {
        // C9: each execution-entry attempt pays a fresh, independent meter.
        let meter = Rc::new(RunMeter::new(limits));
        let prepared = self.prepare_code(code, &meter)?;
        let program = prepared.program();
        let roots = match input {
            Some(value) => {
                super::machine::input_spot(program, &meter, |spot, tables| {
                    super::graph::InputRoots::collect(
                        value,
                        spot,
                        tables,
                        prepared.prelude(),
                        &meter,
                    )
                })?
            }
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
            &self.offers,
            &prepared,
            roots,
            (input, Some(&facts)),
            joining,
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
                // The lower price needs every offer the run can reach. The
                // reply of each data offer is still checked to be data.
                Some(Ingress::Data) => {
                    !self.at_call
                        && self.offers.data_handlers(&hosts, &meter)?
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
        Ok(Entered {
            ready,
            facts,
            hosts,
            natives,
            deferred,
            external,
            ordinary,
            coverage,
        })
    }

    /// The part of `enter` that installs what `prove_entry` proved and
    /// begins the run (unless it is external).
    pub(super) fn install_entry(
        &mut self,
        entered: Entered,
        input: Option<crate::value::Value>,
        external_run: bool,
    ) {
        let Entered {
            ready,
            facts,
            hosts,
            natives,
            deferred,
            external,
            ordinary,
            coverage,
        } = entered;
        let (_program, bodies, code) = ready.install(&mut self.machine);
        self.machine.ordinary_resources = ordinary;
        let epoch = match &self.installed {
            Some(old) if Rc::ptr_eq(&old.offers, &self.offers) => old.epoch,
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
            offers: Rc::clone(&self.offers),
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
            super::machine::begin_installed_with_input(
                &mut self.machine,
                input,
            );
        }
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

    /// The pure gate before any input is read: code, then arity, then the
    /// graph. For a text or bytes spot the graph includes main's result
    /// applied to an empty input of that kind; otherwise it covers what the
    /// run reaches before that application. `None` when the last line
    /// takes no input.
    pub(super) fn input_gate(
        &self,
        code: &Executable,
        limits: super::RunLimits,
    ) -> Result<Option<InputDescriptor>, RunError> {
        joined_or_apart(|joining| self.input_gate_using(code, limits, joining))
    }

    fn input_gate_using(
        &self,
        code: &Executable,
        limits: super::RunLimits,
        joining: bool,
    ) -> Result<Option<InputDescriptor>, RunError> {
        let meter = Rc::new(RunMeter::new(limits));
        let prepared = self.prepare_code(code, &meter)?;
        let descriptor = super::machine::input_spot(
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
        // Text and bytes carry no code, so an empty one lets the graph it is
        // applied to be traced before the reader runs. It is a stand-in for
        // an early refusal only: the value that is read is proved again, and
        // may reach members this trace did not (a callback over its items).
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
            &self.offers,
            &prepared,
            roots,
            (placeholder.as_ref(), Some(&facts)),
            joining,
            &meter,
        )?;
        self.spent(&meter);
        Ok(Some(descriptor))
    }
}

fn root_needs_source(
    root: &Value,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunError> {
    let mut source = false;
    crate::vm::retained::visit_values(root, meter, |value| {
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
    Ok(source)
}

fn retained_modules<H, R>(
    installed: &Installed<'_, H, R>,
    callable: bool,
    meter: &RunMeter,
) -> Result<Vec<bool>, RunError> {
    let module_count = installed.catalog.tables.borrow().modules.len();
    meter.edges(module_count)?;
    let mut modules = Vec::new();
    if callable {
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
    Ok(modules)
}

fn retained_roots<'a>(
    root: &'a Value,
    input: Option<&'a RetainedEntry>,
    shape: Option<&InvocationShape>,
    prepared: &PreparedProgram,
    meter: &Rc<RunMeter>,
) -> Result<super::graph::InputRoots<'a>, RunError> {
    let mut roots = if let Some(input) = input {
        super::graph::InputRoots::collect(
            &input.0,
            &shape.ok_or(RunError::InvalidCall)?.parameters()[0],
            &prepared.program().tables.borrow(),
            prepared.prelude(),
            meter,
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
            meter,
        )?
        .callables,
    );
    Ok(roots)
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
    // The machine keeps what it stored for a definition, also for one that
    // the code does not reach. In a session that went back, or withdrew a
    // line and did not tell the machine, that place can be another line's.
    if ![Space::Definition, Space::Module, Space::Test]
        .into_iter()
        .all(|space| target.generations.follows(&origin.generations, space))
    {
        return Err(RunError::StaleContext {
            at: Locator::default(),
        });
    }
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
