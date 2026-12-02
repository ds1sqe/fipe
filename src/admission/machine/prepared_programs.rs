use super::{
    checked_native_table, checked_prelude, hir, initial_body_context, Forest,
    Rc, RunBound, RunMeter, Space, Type,
};
use crate::vm::retained::RetainedCall;
use crate::vm::shape::InvocationShape;

struct KeptProgram {
    program: Option<Rc<crate::mir::Program>>,
    catalog: Rc<crate::admission::producer::Catalog>,
}
impl Drop for KeptProgram {
    fn drop(&mut self) {
        super::release_program(&mut self.program);
    }
}

/// Scratch code and its authentic owners. This is private preparation, not an
/// execution permit: the runtime owner still proves lineage and graph/profile gates.
pub struct PreparedProgram {
    kept: Option<KeptProgram>,
    joined: PreparedJoin,
    shapes: alloc::vec::Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    owners: alloc::vec::Vec<Rc<crate::admission::producer::Catalog>>,
    pub(super) code: crate::admission::producer::Executable,
    prelude: Rc<crate::value::Prelude>,
    retained_catalog: Option<Rc<crate::admission::producer::Catalog>>,
    retained_modules: Option<alloc::vec::Vec<bool>>,
}
#[expect(
    clippy::large_enum_variant,
    reason = "keep ordinary scratch preparation inline without adding allocations or admission charges"
)]
enum PreparedJoin {
    Compiled(super::merge::Prepared),
    Retained(Rc<crate::mir::Program>),
}
impl PreparedJoin {
    fn program(&self) -> &crate::mir::Program {
        match self {
            Self::Compiled(joined) => joined.program(),
            Self::Retained(program) => program,
        }
    }
    const fn fresh(&self) -> bool {
        match self {
            Self::Compiled(joined) => joined.fresh,
            Self::Retained(_) => false,
        }
    }
    fn install(self) -> (Rc<crate::mir::Program>, bool) {
        match self {
            Self::Compiled(joined) => {
                let (program, _, fresh) = joined.into_parts();
                (program, fresh)
            }
            Self::Retained(program) => (program, false),
        }
    }
}
pub struct ReadyProgram {
    pub(super) prepared: PreparedProgram,
    natives: Rc<super::Natives>,
}
impl PreparedProgram {
    pub(crate) fn same_producer(
        &self,
        code: &crate::admission::Executable,
    ) -> bool {
        Rc::ptr_eq(&self.code.0.owner, &code.0.owner)
    }
    pub(crate) const fn retained(&self) -> bool {
        self.retained_catalog.is_some()
    }
    pub(crate) fn program(&self) -> &crate::mir::Program {
        self.joined.program()
    }
    pub(crate) fn shapes(
        &self,
    ) -> &[Option<Rc<crate::compile::admission::BodyShape>>] {
        &self.shapes
    }
    pub(crate) fn owners(&self) -> &[Rc<crate::admission::producer::Catalog>] {
        &self.owners
    }
    pub(crate) fn prelude(&self) -> &crate::value::Prelude {
        &self.prelude
    }
    pub(crate) fn target_catalog(
        &self,
    ) -> &crate::admission::producer::Catalog {
        self.retained_catalog
            .as_deref()
            .unwrap_or(&self.code.0.catalog)
    }
    pub(crate) fn intrinsics(&self) -> &crate::admission::Interface {
        &self.code.0.owner.intrinsics
    }
    pub(crate) fn retained_prelude(
        &self,
        meter: &RunMeter,
    ) -> Result<Rc<crate::value::Prelude>, crate::admission::RunError> {
        meter.edges(1)?;
        Ok(Rc::clone(&self.prelude))
    }
    fn validate_machine(
        &self,
        machine: &super::Machine,
        meter: &RunMeter,
    ) -> Result<(), crate::admission::RunError> {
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
                return Err(crate::admission::RunError::StaleContext {
                    at: crate::admission::Locator::default(),
                });
            }
        }
        Ok(())
    }
    pub(crate) fn visit_entries(
        &self,
        machine: &super::Machine,
        meter: &Rc<RunMeter>,
        mut visit: impl FnMut(
            usize,
            Forest,
        ) -> Result<(), crate::admission::RunError>,
    ) -> Result<(), crate::admission::RunError> {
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
    ) -> Result<bool, crate::admission::RunError> {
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
    ) -> Result<Option<(usize, Forest)>, crate::admission::RunError> {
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
        mut visit: impl FnMut(
            usize,
            Forest,
        ) -> Result<(), crate::admission::RunError>,
    ) -> Result<(), crate::admission::RunError> {
        use crate::admission::{Locator, RunError};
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
    ) -> Result<Option<&'a crate::value::Value>, crate::admission::RunError>
    {
        use crate::admission::{Locator, RunError};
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
        Ok(machine.globals.get(definition).and_then(Option::as_ref))
    }
    pub(crate) fn finish(
        self,
        selected: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<ReadyProgram, crate::admission::RunError> {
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
    /// Commit the exact scratch join after every caller gate accepted. No join,
    /// selection, quota check or unchecked cache construction occurs here.
    pub(crate) fn install(
        self,
        machine: &mut super::Machine,
    ) -> (
        Rc<crate::mir::Program>,
        alloc::vec::Vec<Rc<crate::admission::producer::Catalog>>,
        crate::admission::producer::Executable,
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
        } = self.prepared;
        let (program, fresh) = joined.install();
        if fresh {
            machine.truncate_globals(0);
            machine.initialized.clear();
        }
        super::release_program(&mut machine.program);
        machine.program = Some(Rc::clone(&program));
        machine.natives =
            Some((program.tables.borrow().declarations.len(), self.natives));
        machine.prelude =
            Some((program.tables.borrow().meanings.len(), prelude));
        machine.ordinary_resources = false;
        machine.admission_shapes = shapes;
        machine.admission_meter = None;
        machine.prepare(&program);
        machine.reset_run();
        (program, owners, code)
    }
}
#[expect(
    clippy::too_many_lines,
    reason = "one ordered admission pass: each check guards the state the next step installs"
)]
pub fn prepare_program(
    machine: &super::Machine,
    code: &crate::admission::producer::Executable,
    kept_owners: &[Rc<crate::admission::producer::Catalog>],
    kept_catalog: Option<&Rc<crate::admission::producer::Catalog>>,
    fresh: bool,
    meter: &Rc<RunMeter>,
) -> Result<PreparedProgram, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidReference {
        at: Locator::default(),
    };
    let kept = if fresh {
        0
    } else {
        machine.program.as_ref().ok_or_else(invalid)?.bodies.len()
    };
    if !fresh
        && (machine.admission_shapes.len() != kept || kept_owners.len() != kept)
    {
        return Err(RunError::StaleContext {
            at: Locator::default(),
        });
    }
    let kept_program = if fresh {
        None
    } else {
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
        Some(KeptProgram {
            program: Some(Rc::clone(program)),
            catalog: Rc::clone(catalog),
        })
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
    meter.work(
        u64::try_from(joined.mapping.len())
            .map_err(|_| meter.refuse(RunBound::Work))?,
    )?;
    for (source, target) in joined.mapping.iter().enumerate() {
        if let Some(target) = target {
            let body = program.bodies.get(*target).ok_or_else(invalid)?;
            let shape = &code.0.shapes[source];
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
    })
}

/// Prepare the installed physical body map without joining or replaying main.
/// This remains scratch evidence; the runtime must prove every root and call.
pub fn prepare_root(
    machine: &super::Machine,
    code: &crate::admission::Executable,
    owners: &[Rc<crate::admission::producer::Catalog>],
    catalog: &Rc<crate::admission::producer::Catalog>,
    modules: &[bool],
    meter: &Rc<RunMeter>,
) -> Result<PreparedProgram, crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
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
        shape,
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
    machine.retained_entry = Some(call);
    machine.stepping = true;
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
    visit: impl FnOnce(&Type, &hir::Tables) -> Result<T, crate::admission::RunError>,
) -> Result<T, crate::admission::RunError> {
    meter.work(1)?;
    let tables = program.tables.borrow();
    let spot =
        super::borrowed_input_spot(program, &tables).map_err(|error| {
            crate::admission::RunError::InputArity { spots: error.spots }
        })?;
    visit(spot, &tables)
}
