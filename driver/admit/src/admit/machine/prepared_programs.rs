use super::{
    checked_native_table, checked_prelude, hir, initial_body_context, Forest,
    Rc, RunBound, RunMeter, Space, Type,
};
use crate::vm::retained::RetainedCall;
use crate::vm::shape::InvocationShape;

struct KeptProgram {
    program: Option<Rc<crate::mir::Program>>,
    catalog: Rc<crate::admit::producer::Catalog>,
}
impl Drop for KeptProgram {
    fn drop(&mut self) {
        super::release_program(&mut self.program);
    }
}

/// Scratch code and its authentic owners. Before execution the runtime
/// owner must still verify lineage, check the graph and validate the
/// host's offers.
pub struct PreparedProgram {
    kept: Option<KeptProgram>,
    joined: PreparedJoin,
    shapes: alloc::vec::Vec<Option<Rc<crate::mir::shape::BodyShape>>>,
    owners: alloc::vec::Vec<Rc<crate::admit::producer::Catalog>>,
    pub(super) code: crate::admit::producer::Executable,
    prelude: Rc<crate::value::Prelude>,
    retained_catalog: Option<Rc<crate::admit::producer::Catalog>>,
    retained_modules: Option<alloc::vec::Vec<bool>>,
    /// For a run to start: the modules whose init has not ended, by
    /// namespace. The machine forgets their values as the run starts.
    unfinished: alloc::vec::Vec<usize>,
}
#[expect(
    clippy::large_enum_variant,
    reason = "keep ordinary scratch preparation inline without adding allocations or admission charges"
)]
enum PreparedJoin {
    Compiled(super::merge::Prepared),
    Retained(Rc<crate::mir::Program>),
    Shared(SharedJoin),
}
/// The joined program an admitted value hands to each machine it starts.
struct SharedJoin(Option<Rc<crate::mir::Program>>);
impl Drop for SharedJoin {
    fn drop(&mut self) {
        super::release_program(&mut self.0);
    }
}
impl PreparedJoin {
    fn program(&self) -> &crate::mir::Program {
        match self {
            Self::Compiled(joined) => joined.program(),
            Self::Retained(program) => program,
            Self::Shared(shared) => shared
                .0
                .as_deref()
                .expect("a shared program until installed"),
        }
    }
    const fn fresh(&self) -> bool {
        match self {
            Self::Compiled(joined) => joined.fresh,
            Self::Retained(_) => false,
            Self::Shared(_) => true,
        }
    }
    fn install(self) -> (Rc<crate::mir::Program>, bool) {
        match self {
            Self::Compiled(joined) => {
                let (program, _, fresh) = joined.into_parts();
                (program, fresh)
            }
            Self::Retained(program) => (program, false),
            Self::Shared(mut shared) => (
                shared.0.take().expect("a shared program until installed"),
                true,
            ),
        }
    }
}
pub struct ReadyProgram {
    pub(super) prepared: PreparedProgram,
    natives: Rc<super::Natives>,
}
/// A checked program of a fresh machine that is installed in any number of
/// machines in turn. Each install shares the one joined program.
pub struct SharedProgram {
    program: SharedJoin,
    shapes: alloc::vec::Vec<Option<Rc<crate::mir::shape::BodyShape>>>,
    owners: alloc::vec::Vec<Rc<crate::admit::producer::Catalog>>,
    code: crate::admit::producer::Executable,
    prelude: Rc<crate::value::Prelude>,
    natives: Rc<super::Natives>,
}
impl SharedProgram {
    pub(crate) const fn code(&self) -> &crate::admit::producer::Executable {
        &self.code
    }
    /// A program that installs as `self` did, in a fresh machine.
    pub(crate) fn ready(&self) -> ReadyProgram {
        ReadyProgram {
            prepared: PreparedProgram {
                kept: None,
                joined: PreparedJoin::Shared(SharedJoin(
                    self.program.0.as_ref().map(Rc::clone),
                )),
                shapes: self.shapes.clone(),
                owners: self.owners.clone(),
                code: self.code.clone(),
                prelude: Rc::clone(&self.prelude),
                retained_catalog: None,
                retained_modules: None,
                unfinished: alloc::vec::Vec::new(),
            },
            natives: Rc::clone(&self.natives),
        }
    }
}
impl PreparedProgram {
    pub(crate) fn same_producer(
        &self,
        code: &crate::admit::Executable,
    ) -> bool {
        Rc::ptr_eq(&self.code.0.owner, &code.0.owner)
    }
    /// This program, prepared to start a new run in `machine` and not to go
    /// on with the one it holds.
    pub(crate) fn starting(mut self, machine: &super::Machine) -> Self {
        self.unfinished = machine.unfinished_modules();
        self
    }
    pub(crate) const fn retained(&self) -> bool {
        self.retained_catalog.is_some()
    }
    pub(crate) fn program(&self) -> &crate::mir::Program {
        self.joined.program()
    }
    pub(crate) fn shapes(&self) -> &[Option<Rc<crate::mir::shape::BodyShape>>] {
        &self.shapes
    }
    pub(crate) fn owners(&self) -> &[Rc<crate::admit::producer::Catalog>] {
        &self.owners
    }
    pub(crate) fn prelude(&self) -> &crate::value::Prelude {
        &self.prelude
    }
    pub(crate) fn target_catalog(&self) -> &crate::admit::producer::Catalog {
        self.retained_catalog
            .as_deref()
            .unwrap_or(&self.code.0.catalog)
    }
    pub(crate) fn intrinsics(&self) -> &crate::admit::CheckedDeclarations {
        &self.code.0.owner.intrinsics
    }
    pub(crate) fn retained_prelude(
        &self,
        meter: &RunMeter,
    ) -> Result<Rc<crate::value::Prelude>, crate::admit::RunError> {
        meter.edges(1)?;
        Ok(Rc::clone(&self.prelude))
    }
    fn validate_machine(
        &self,
        machine: &super::Machine,
        meter: &RunMeter,
    ) -> Result<(), crate::admit::RunError> {
        if let Some(kept) = &self.kept {
            meter.work(1)?;
            if !machine
                .program
                .as_ref()
                .zip(kept.program.as_ref())
                .is_some_and(|(current, original)| {
                    Rc::ptr_eq(current, original)
                })
            {
                return Err(crate::admit::RunError::StaleContext {
                    at: crate::admit::Locator::default(),
                });
            }
        }
        Ok(())
    }
    pub(crate) fn visit_entries(
        &self,
        machine: &super::Machine,
        meter: &Rc<RunMeter>,
        mut visit: impl FnMut(usize, Forest) -> Result<(), crate::admit::RunError>,
    ) -> Result<(), crate::admit::RunError> {
        self.validate_machine(machine, meter)?;
        let program = self.program();
        for (module, body) in &program.inits {
            meter.work(1)?;
            if self
                .retained_modules
                .as_ref()
                .is_some_and(|modules| modules.get(*module) != Some(&true))
            {
                continue;
            }
            if self.joined.fresh()
                || !machine.initialized.get(*module).copied().unwrap_or(false)
            {
                visit(
                    *body,
                    initial_body_context(program, &self.shapes, *body, meter)?,
                )?;
            }
        }
        if self.retained_catalog.is_some() {
            return Ok(());
        }
        meter.work(1)?;
        visit(
            program.main,
            initial_body_context(program, &self.shapes, program.main, meter)?,
        )
    }
    /// Whether module initialization may still write slots before main.
    pub(crate) fn has_initializers(
        &self,
        machine: &super::Machine,
        meter: &RunMeter,
    ) -> Result<bool, crate::admit::RunError> {
        for (module, _) in &self.program().inits {
            meter.work(1)?;
            if self
                .retained_modules
                .as_ref()
                .is_some_and(|modules| modules.get(*module) != Some(&true))
            {
                continue;
            }
            if self.joined.fresh()
                || !machine.initialized.get(*module).copied().unwrap_or(false)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn global_context(
        &self,
        machine: &super::Machine,
        definition: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<(usize, Forest)>, crate::admit::RunError> {
        if self
            .known_global(machine, self.program(), definition, meter)?
            .is_some()
        {
            return Ok(None);
        }
        let Some(body) =
            self.program().globals.get(definition).copied().flatten()
        else {
            return Ok(None);
        };
        Ok(Some((
            body,
            initial_body_context(self.program(), &self.shapes, body, meter)?,
        )))
    }
    pub(crate) fn visit_global_entries(
        &self,
        machine: &super::Machine,
        site: (usize, usize),
        meter: &Rc<RunMeter>,
        mut visit: impl FnMut(usize, Forest) -> Result<(), crate::admit::RunError>,
    ) -> Result<(), crate::admit::RunError> {
        use crate::admit::{Locator, RunError};
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(site.0),
                block: Some(site.1),
                ..Locator::default()
            },
        };
        let block = self
            .program()
            .bodies
            .get(site.0)
            .and_then(|body| body.blocks.get(site.1))
            .ok_or_else(invalid)?;
        meter.work(
            u64::try_from(block.statements.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        meter.work(1)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                if let crate::mir::Operand::Global(definition) = operand {
                    if let Some((body, meanings)) =
                        self.global_context(machine, *definition, meter)?
                    {
                        visit(body, meanings)?;
                    }
                }
                Ok::<_, RunError>(())
            })();
            match result {
                Ok(()) => Ok(None),
                Err(error) => {
                    failure = Some(error);
                    Err(crate::value::Reason::Budget)
                }
            }
        };
        let result = (|| {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| failure.unwrap_or_else(invalid))
    }
    pub(crate) fn known_global<'a>(
        &self,
        machine: &'a super::Machine,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<&'a crate::value::Value>, crate::admit::RunError> {
        use crate::admit::{Locator, RunError};
        meter.work(1)?;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        if !core::ptr::eq(program, self.program()) {
            return Err(invalid());
        }
        if self
            .target_catalog()
            .generations
            .get(Space::Definition, definition)
            .is_none()
        {
            return Err(invalid());
        }
        let Some(kept) = &self.kept else {
            return Ok(None);
        };
        self.validate_machine(machine, meter)?;
        meter.work(1)?;
        let original =
            kept.catalog.generations.get(Space::Definition, definition);
        if original.is_none() {
            return Ok(None);
        }
        if original
            != self
                .target_catalog()
                .generations
                .get(Space::Definition, definition)
        {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        if !self.unfinished.is_empty() {
            meter.work(
                u64::try_from(self.unfinished.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let tables = program.tables.borrow();
            let of = tables.definitions.get(definition).ok_or_else(invalid)?;
            if self.unfinished.contains(&of.namespace) {
                return Ok(None);
            }
        }
        Ok(machine.globals.get(definition).and_then(Option::as_ref))
    }
    pub(crate) fn finish(
        self,
        selected: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<ReadyProgram, crate::admit::RunError> {
        let natives = checked_native_table(
            &self.program().tables.borrow(),
            selected,
            meter,
        )?;
        Ok(ReadyProgram {
            prepared: self,
            natives,
        })
    }
}
impl ReadyProgram {
    /// Keep the join of a program prepared for a fresh machine, to install
    /// in many machines.
    pub(crate) fn shared(self) -> SharedProgram {
        let PreparedProgram {
            kept,
            joined,
            shapes,
            owners,
            code,
            prelude,
            retained_catalog: _,
            retained_modules: _,
            unfinished: _,
        } = self.prepared;
        debug_assert!(kept.is_none() && joined.fresh());
        let (program, _) = joined.install();
        SharedProgram {
            program: SharedJoin(Some(program)),
            shapes,
            owners,
            code,
            prelude,
            natives: self.natives,
        }
    }
    /// Commit the exact scratch join after every caller gate accepted. No join,
    /// selection, quota check or unchecked cache construction occurs here.
    pub(crate) fn install(
        self,
        machine: &mut super::Machine,
    ) -> (
        Rc<crate::mir::Program>,
        alloc::vec::Vec<Rc<crate::admit::producer::Catalog>>,
        crate::admit::producer::Executable,
    ) {
        let PreparedProgram {
            kept: _kept,
            joined,
            shapes,
            owners,
            code,
            prelude,
            retained_catalog: _,
            retained_modules: _,
            unfinished: _,
        } = self.prepared;
        let (program, fresh) = joined.install();
        machine.install_prepared(
            &program,
            fresh,
            self.natives,
            prelude,
            shapes,
        );
        (program, owners, code)
    }
}
pub fn prepare_program(
    machine: &super::Machine,
    code: &crate::admit::producer::Executable,
    kept_owners: &[Rc<crate::admit::producer::Catalog>],
    kept_catalog: Option<&Rc<crate::admit::producer::Catalog>>,
    fresh: bool,
    meter: &Rc<RunMeter>,
) -> Result<PreparedProgram, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
    let invalid = || RunError::InvalidReference {
        at: Locator::default(),
    };
    let (kept, kept_program) = if fresh {
        (0, None)
    } else {
        let (kept, program) =
            KeptProgram::checked(machine, kept_owners, kept_catalog, meter)?;
        (kept, Some(program))
    };
    let joined = super::merge::prepare(
        machine.program.as_deref(),
        &code.0.program,
        fresh,
        meter,
    )?;
    let program = joined.program();
    if joined.mapping.len() != code.0.shapes.len() {
        return Err(invalid());
    }
    meter.edges(program.bodies.len())?;
    meter.edges(program.bodies.len())?;
    meter.work(
        u64::try_from(program.bodies.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    let mut shapes = alloc::vec::Vec::new();
    let mut owners = alloc::vec::Vec::new();
    let reused = kept.min(program.bodies.len());
    for (shape, owner) in machine
        .admission_shapes
        .iter()
        .zip(kept_owners)
        .take(reused)
    {
        shapes.push(Some(Rc::clone(shape.as_ref().ok_or_else(invalid)?)));
        owners.push(Rc::clone(owner));
    }
    shapes.resize(program.bodies.len(), None);
    owners.resize(program.bodies.len(), Rc::clone(&code.0.catalog));
    mapped_shapes(&mut shapes, &joined, &code.0.shapes, meter)?;
    let tables = program.tables.borrow();
    let globals = tables.definitions.len().saturating_sub(if fresh {
        0
    } else {
        machine.globals.len()
    });
    let initialized = tables.modules.len().saturating_sub(if fresh {
        0
    } else {
        machine.initialized.len()
    });
    meter.edges(
        globals
            .checked_add(initialized)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?,
    )?;
    if fresh {
        meter.work(
            u64::try_from(machine.initialized.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
    }
    let prelude = checked_prelude(&tables, meter)?;
    drop(tables);
    meter.edges(1)?;
    Ok(PreparedProgram {
        kept: kept_program,
        joined: PreparedJoin::Compiled(joined),
        shapes,
        owners,
        code: code.clone(),
        prelude,
        retained_catalog: None,
        retained_modules: None,
        unfinished: alloc::vec::Vec::new(),
    })
}

impl KeptProgram {
    /// The installed program a preparation keeps, with the catalog that owns
    /// it, and its body count. The machine's shapes and the kept owners must
    /// each have exactly one entry per kept body. The catalog must own the
    /// program's tables, and the machine must hold no more globals than the
    /// catalog has definitions. A mismatch makes the context stale.
    fn checked(
        machine: &super::Machine,
        kept_owners: &[Rc<crate::admit::producer::Catalog>],
        kept_catalog: Option<&Rc<crate::admit::producer::Catalog>>,
        meter: &RunMeter,
    ) -> Result<(usize, Self), crate::admit::RunError> {
        use crate::admit::{Locator, RunError};
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let kept = machine.program.as_ref().ok_or_else(invalid)?.bodies.len();
        if machine.admission_shapes.len() != kept || kept_owners.len() != kept {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        meter.work(1)?;
        meter.edges(2)?;
        let program = machine.program.as_ref().ok_or_else(invalid)?;
        let catalog = kept_catalog.ok_or_else(invalid)?;
        if !Rc::ptr_eq(&program.tables, &catalog.tables)
            || machine.globals.len() > catalog.tables.borrow().definitions.len()
        {
            return Err(RunError::StaleContext {
                at: Locator::default(),
            });
        }
        Ok((
            kept,
            Self {
                program: Some(Rc::clone(program)),
                catalog: Rc::clone(catalog),
            },
        ))
    }
}

/// Each joined body the compiled code maps to takes the code's shape, which
/// must name the body's node, as must a kept shape already there. Every body
/// then has a shape.
fn mapped_shapes(
    shapes: &mut [Option<Rc<crate::mir::shape::BodyShape>>],
    joined: &super::merge::Prepared,
    code_shapes: &[Rc<crate::mir::shape::BodyShape>],
    meter: &RunMeter,
) -> Result<(), crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
    let invalid = || RunError::InvalidReference {
        at: Locator::default(),
    };
    let program = joined.program();
    meter.work(
        u64::try_from(joined.mapping.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    for (source, target) in joined.mapping.iter().enumerate() {
        if let Some(target) = target {
            let body = program.bodies.get(*target).ok_or_else(invalid)?;
            let shape = &code_shapes[source];
            if shape.source_node != body.node {
                return Err(invalid());
            }
            if let Some(existing) = &shapes[*target] {
                if existing.source_node != body.node {
                    return Err(invalid());
                }
            } else {
                meter.edges(1)?;
                shapes[*target] = Some(Rc::clone(shape));
            }
        }
    }
    meter.work(
        u64::try_from(shapes.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    if shapes.iter().any(Option::is_none) {
        return Err(invalid());
    }
    Ok(())
}

/// Prepare the installed physical body map without joining or replaying main.
/// This remains scratch evidence; the runtime must prove every root and call.
pub fn prepare_root(
    machine: &super::Machine,
    code: &crate::admit::Executable,
    owners: &[Rc<crate::admit::producer::Catalog>],
    catalog: &Rc<crate::admit::producer::Catalog>,
    modules: &[bool],
    meter: &Rc<RunMeter>,
) -> Result<PreparedProgram, crate::admit::RunError> {
    use crate::admit::{Locator, RunError};
    let invalid = || RunError::StaleContext {
        at: Locator::default(),
    };
    let program = machine.program.as_ref().ok_or_else(invalid)?;
    if !Rc::ptr_eq(&program.tables, &catalog.tables)
        || owners.len() != program.bodies.len()
        || machine.admission_shapes.len() != program.bodies.len()
        || modules.len() != program.tables.borrow().modules.len()
    {
        return Err(invalid());
    }
    meter.edges(program.bodies.len().checked_mul(2).ok_or(RunBound::Edges)?)?;
    meter.edges(modules.len())?;
    meter.work(
        u64::try_from(program.bodies.len()).map_err(|_| RunBound::Work)?,
    )?;
    let mut shapes = alloc::vec::Vec::new();
    let mut retained_owners = alloc::vec::Vec::new();
    for (shape, owner) in machine.admission_shapes.iter().zip(owners) {
        shapes.push(Some(Rc::clone(shape.as_ref().ok_or_else(invalid)?)));
        retained_owners.push(Rc::clone(owner));
    }
    let prelude = checked_prelude(&program.tables.borrow(), meter)?;
    meter.edges(5)?;
    Ok(PreparedProgram {
        kept: Some(KeptProgram {
            program: Some(Rc::clone(program)),
            catalog: Rc::clone(catalog),
        }),
        joined: PreparedJoin::Retained(Rc::clone(program)),
        shapes,
        owners: retained_owners,
        code: code.clone(),
        prelude,
        retained_catalog: Some(Rc::clone(catalog)),
        retained_modules: Some(modules.to_vec()),
        unfinished: alloc::vec::Vec::new(),
    })
}

/// Only the checked root gate supplies this entry and its invocation shape.
pub fn begin_retained_call(
    machine: &mut super::Machine,
    root: crate::value::Value,
    input: Option<crate::value::Value>,
    shape: InvocationShape,
    modules: alloc::vec::Vec<bool>,
) {
    let call = RetainedCall {
        root,
        input,
        shape: Rc::new(shape),
        modules,
    };
    if let Some(input) = &call.input {
        let program = machine.joined();
        let work = machine.resource_work();
        let result = super::resource::Frozen::capture(
            &call.shape.parameters()[0],
            &program.tables.borrow(),
            machine.prelude(),
            &work,
        )
        .and_then(|expected| {
            if expected.fits(input, &program.tables.borrow(), &work)? {
                Ok(())
            } else {
                Err(expected.input_mismatch())
            }
        });
        if let Err(reason) = machine.pay(work.spent()).and(result) {
            let crate::value::Value::Function(function) = &call.root else {
                unreachable!("checked root callable")
            };
            let node = program.bodies[function.body].node;
            machine.end();
            machine.queue(Some(crate::embed::Outcome::Done(Err(
                super::Machine::fault(&program, node, reason),
            ))));
            return;
        }
    }
    machine.begin_retained(call);
}

/// Use the ordinary stop queue even when a data-only import has no Program.
pub fn queue_retained_data(
    machine: &mut super::Machine,
    value: crate::value::Value,
) {
    machine.reset_run();
    machine.stage = None;
    machine.queue(Some(crate::embed::Outcome::Done(Ok(value))));
}

pub fn take_retained_data(machine: &mut super::Machine) -> Option<super::Stop> {
    machine.stops.pop_front()
}

#[cfg(test)]
/// Continue only the program already installed by the accepted scratch owner.
pub fn run_installed(
    machine: &mut super::Machine,
) -> crate::embed::Outcome<Result<crate::value::Value, crate::vm::Fault>> {
    let program = machine.joined();
    machine.advance(&program)
}

#[cfg(test)]
pub const fn begin_installed(machine: &mut super::Machine) {
    machine.stepping = true;
}

/// Begin the installed run as legacy `begin_with_input` would. Its input fuel
/// is charged only here, after every admission gate accepted.
pub fn begin_installed_with_input(
    machine: &mut super::Machine,
    input: Option<crate::value::Value>,
) {
    machine.stepping = true;
    let Some(input) = input else { return };
    let program = machine.joined();
    let line = program.bodies[program.main].node;
    if let Err(reason) = machine.admit_input(&program, &input) {
        machine.end();
        machine.stepping = false;
        machine
            .stops
            .push_back(super::Stop::Done(Err(super::Machine::fault(
                &program, line, reason,
            ))));
        return;
    }
    machine.input = Some(super::Input::Owed { value: input, line });
}

/// The scratch main's input spot, with the legacy `borrowed_input_spot` arity
/// rule, before any supplied value is inspected.
pub fn input_spot<T>(
    program: &crate::mir::Program,
    meter: &RunMeter,
    visit: impl FnOnce(&Type, &hir::Tables) -> Result<T, crate::admit::RunError>,
) -> Result<T, crate::admit::RunError> {
    meter.work(1)?;
    let tables = program.tables.borrow();
    let spot =
        super::borrowed_input_spot(program, &tables).map_err(|error| {
            crate::admit::RunError::InputArity { spots: error.spots }
        })?;
    visit(spot, &tables)
}
