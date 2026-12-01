use super::{
    GenerationReferences, Rc, ReferenceOrigins, References, RunMeter, Space,
    TransferMeter,
};
use crate::value::typework;
use crate::vm::retained::visit_values;

/// Live slots describe a new body's entry only between runs.
pub const fn idle(machine: &super::Machine) -> bool {
    machine.stage.is_none()
}

/// A snapshot never captures a continuation or unconsumed stepping state.
pub fn transfer_idle(machine: &super::Machine) -> bool {
    machine.stage.is_none()
        && machine.frames.is_empty()
        && machine.waiting.is_none()
        && machine.environment.is_empty()
        && machine.input.is_none()
        && machine.stops.is_empty()
}

pub struct TransferState {
    pub(crate) program: Rc<crate::mir::Program>,
    pub(crate) shapes:
        alloc::vec::Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    pub(crate) globals:
        alloc::vec::Vec<crate::admission::transfer::source::Global>,
    pub(crate) initialized: alloc::vec::Vec<bool>,
}

/// Borrow only a quiescent checked owner. No active environment, input, frames,
/// owed request or stepping state is part of the returned private copy.
pub fn transfer_state(
    machine: &super::Machine,
    coverage: &crate::admission::transfer::source::Coverage,
    meter: &mut TransferMeter,
) -> Result<TransferState, crate::admission::TransferError> {
    use crate::admission::{transfer::source::Global, RunError};
    if !transfer_idle(machine) {
        return Err(RunError::RunPaused.into());
    }
    let program = machine.program.as_ref().ok_or(RunError::InvalidCall)?;
    let tables = program.tables.borrow();
    let definitions = tables.definitions.len();
    if coverage.globals.len() != definitions
        || coverage.modules.len() != tables.modules.len()
        || coverage.bodies.len() != program.bodies.len()
        || coverage.constants.len() != program.constants.len()
    {
        return Err(crate::admission::TransferError::InvalidPacket {
            at: crate::admission::Locator::default(),
        });
    }
    meter.edges(1)?;
    let mut shapes = alloc::vec::Vec::new();
    meter.grow(&mut shapes, machine.admission_shapes.len())?;
    for shape in &machine.admission_shapes {
        meter.edges(1)?;
        shapes.push(shape.as_ref().map(Rc::clone));
    }
    let mut globals = alloc::vec::Vec::new();
    meter.grow(&mut globals, coverage.globals.len())?;
    for (index, covered) in coverage.globals.iter().enumerate() {
        meter.work(1)?;
        globals.push(if *covered {
            machine
                .globals
                .get(index)
                .and_then(Option::as_ref)
                .map_or(Global::Unset, |value| Global::Completed(value.clone()))
        } else {
            Global::Unavailable
        });
    }
    let mut initialized = alloc::vec::Vec::new();
    meter.grow(&mut initialized, tables.modules.len())?;
    for index in 0..tables.modules.len() {
        meter.work(1)?;
        initialized
            .push(machine.initialized.get(index).copied().unwrap_or(false));
    }
    Ok(TransferState {
        program: Rc::clone(program),
        shapes,
        globals,
        initialized,
    })
}

/// Stage a private decoded environment in a fresh, unpublished VM. This grants
/// no native table, host binding, continuation or permission to run main.
pub fn transfer_install(
    machine: &mut super::Machine,
    run: &crate::admission::transfer::source::Run,
    meter: &mut TransferMeter,
) -> Result<(), crate::admission::TransferError> {
    use crate::admission::transfer::source::Global;
    let mut globals = alloc::vec::Vec::new();
    meter.grow(&mut globals, run.globals.len())?;
    for state in &run.globals {
        meter.edges(1)?;
        globals.push(match state {
            Global::Completed(value) => Some(value.clone()),
            Global::Unavailable | Global::Unset => None,
        });
    }
    let mut shapes = alloc::vec::Vec::new();
    meter.grow(&mut shapes, run.shapes.len())?;
    for shape in &run.shapes {
        meter.edges(1)?;
        shapes.push(shape.as_ref().map(Rc::clone));
    }
    let initialized = meter.scalars(&run.initialized)?;
    meter.edges(1)?;
    machine.program = Some(Rc::clone(&run.program));
    machine.globals = globals;
    machine.initialized = initialized;
    machine.admission_shapes = shapes;
    Ok(())
}

pub fn transfer_global(
    machine: &super::Machine,
    index: usize,
) -> Option<&crate::value::Value> {
    machine.globals.get(index).and_then(Option::as_ref)
}

/// An unset read needs its existing lazy initializer or the still-pending
/// module body that stores it. A write alone does not require initialization.
/// The compiler emits module bindings as Store statements in that init body.
pub fn transfer_pending_initializers(
    machine: &super::Machine,
    sites: &[(usize, usize)],
    meter: &mut TransferMeter,
) -> Result<alloc::vec::Vec<(usize, usize)>, crate::admission::TransferError> {
    use crate::admission::{Locator, RunError};
    let invalid = || RunError::InvalidReference {
        at: Locator::default(),
    };
    let program = machine.program.as_ref().ok_or_else(invalid)?;
    let mut reads = alloc::vec::Vec::new();
    let definitions = program.tables.borrow().definitions.len();
    meter.grow(&mut reads, definitions)?;
    meter.work(definitions)?;
    reads.resize(definitions, false);
    for (body, block) in sites {
        meter.work(1)?;
        let block = program
            .bodies
            .get(*body)
            .and_then(|body| body.blocks.get(*block))
            .ok_or_else(invalid)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                if let crate::mir::Operand::Global(index) = operand {
                    *reads.get_mut(*index).ok_or_else(invalid)? = machine
                        .globals
                        .get(*index)
                        .and_then(Option::as_ref)
                        .is_none();
                }
                Ok::<_, crate::admission::TransferError>(None)
            })();
            result.map_err(|error| {
                failure = Some(error);
                crate::value::Reason::Budget
            })
        };
        let result = (|| {
            for statement in &block.statements {
                super::globals::in_statement(statement, &mut operand)?;
            }
            super::globals::in_terminator(&block.terminator, &mut operand)?;
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| failure.unwrap_or_else(|| invalid().into()))?;
    }
    // Lazy bodies are already followed by program_generation_references.
    for (definition, needed) in reads.iter_mut().enumerate() {
        meter.work(1)?;
        if program.globals.get(definition).is_some_and(Option::is_some) {
            *needed = false;
        }
    }
    let mut selected = alloc::vec::Vec::new();
    for (module, body) in &program.inits {
        meter.work(1)?;
        if machine.initialized.get(*module).copied().unwrap_or(false) {
            continue;
        }
        let mut needed = false;
        let init = program.bodies.get(*body).ok_or_else(invalid)?;
        for block in &init.blocks {
            meter.work(1)?;
            for statement in &block.statements {
                meter.work(1)?;
                if let crate::mir::Statement::Store { definition, .. } =
                    statement
                {
                    if *reads.get(*definition).ok_or_else(invalid)? {
                        needed = true;
                    }
                }
            }
        }
        if needed {
            meter.grow(&mut selected, 1)?;
            selected.push((*module, *body));
            for block in &init.blocks {
                meter.work(1)?;
                for statement in &block.statements {
                    meter.work(1)?;
                    if let crate::mir::Statement::Store { definition, .. } =
                        statement
                    {
                        reads[*definition] = false;
                    }
                }
            }
        }
    }
    for needed in reads {
        meter.work(1)?;
        if needed {
            return Err(invalid().into());
        }
    }
    Ok(selected)
}

pub fn transfer_shapes(
    machine: &super::Machine,
) -> &[Option<Rc<crate::compile::admission::BodyShape>>] {
    &machine.admission_shapes
}

pub fn transfer_check_coverage(
    program: &crate::mir::Program,
    sites: &[(usize, usize)],
    coverage: &crate::admission::transfer::source::Coverage,
    meter: &RunMeter,
) -> Result<(), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    for (body, block) in sites {
        let at = Locator {
            body: Some(*body),
            block: Some(*block),
            ..Locator::default()
        };
        let invalid = || RunError::InvalidReference { at };
        meter.work(1)?;
        if coverage.bodies.get(*body) != Some(&true) {
            return Err(invalid());
        }
        let block = program
            .bodies
            .get(*body)
            .and_then(|body| body.blocks.get(*block))
            .ok_or_else(invalid)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                let present = match operand {
                    crate::mir::Operand::Const(index) => {
                        coverage.constants.get(*index) == Some(&true)
                    }
                    crate::mir::Operand::Global(index) => {
                        coverage.globals.get(*index) == Some(&true)
                    }
                    _ => true,
                };
                if present {
                    Ok(())
                } else {
                    Err(invalid())
                }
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
        result.map_err(|_| failure.unwrap_or_else(invalid))?;
        for statement in &block.statements {
            meter.work(1)?;
            if let crate::mir::Statement::Store { definition, .. } = statement {
                if coverage.globals.get(*definition) != Some(&true) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(())
}

/// Project data requirements from the same validated body/block references
/// used by the checked graph. Store destinations count as requirements too.
pub fn transfer_dependencies(
    program: &crate::mir::Program,
    sites: &[(usize, usize)],
    meter: &mut TransferMeter,
) -> Result<
    crate::admission::transfer::source::Coverage,
    crate::admission::TransferError,
> {
    use crate::admission::transfer::source::Coverage;
    let invalid = || crate::admission::TransferError::InvalidPacket {
        at: crate::admission::Locator::default(),
    };
    let tables = program.tables.borrow();
    let mut flags = |length| {
        let mut flags = alloc::vec::Vec::new();
        meter.grow(&mut flags, length)?;
        flags.resize(length, false);
        Ok::<_, crate::admission::TransferError>(flags)
    };
    let mut coverage = Coverage {
        bodies: flags(program.bodies.len())?,
        constants: flags(program.constants.len())?,
        globals: flags(tables.definitions.len())?,
        modules: flags(tables.modules.len())?,
    };
    drop(tables);
    for (body, block) in sites {
        meter.work(1)?;
        *coverage.bodies.get_mut(*body).ok_or_else(invalid)? = true;
        let block = program
            .bodies
            .get(*body)
            .and_then(|body| body.blocks.get(*block))
            .ok_or_else(invalid)?;
        let mut failure = None;
        let mut operand = |operand: &crate::mir::Operand| {
            let result = (|| {
                meter.work(1)?;
                match operand {
                    crate::mir::Operand::Const(index) => {
                        *coverage
                            .constants
                            .get_mut(*index)
                            .ok_or_else(invalid)? = true;
                    }
                    crate::mir::Operand::Global(index) => {
                        *coverage
                            .globals
                            .get_mut(*index)
                            .ok_or_else(invalid)? = true;
                    }
                    _ => (),
                }
                Ok::<_, crate::admission::TransferError>(())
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
        result.map_err(|_| failure.take().unwrap_or_else(invalid))?;
        for statement in &block.statements {
            meter.work(1)?;
            if let crate::mir::Statement::Store { definition, .. } = statement {
                *coverage.globals.get_mut(*definition).ok_or_else(invalid)? =
                    true;
            }
        }
    }
    for (module, body) in &program.inits {
        meter.work(1)?;
        if coverage.bodies.get(*body) == Some(&true) {
            *coverage.modules.get_mut(*module).ok_or_else(invalid)? = true;
        }
    }
    Ok(coverage)
}

pub fn transfer_value_generations(
    program: &crate::mir::Program,
    shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
    value: &crate::value::Value,
    origin: &crate::admission::producer::Catalog,
    target: &crate::admission::producer::Catalog,
    meter: &Rc<RunMeter>,
) -> Result<(), crate::admission::RunError> {
    let work = typework::Work::bounded(Rc::clone(meter));
    let scan = References {
        program,
        shapes,
        work: &work,
        at: crate::admission::Locator::default(),
        pending: alloc::vec::Vec::new(),
        seen: alloc::vec::Vec::new(),
        constants: alloc::vec::Vec::new(),
        generations: Some(GenerationReferences {
            origins: ReferenceOrigins::Uniform(origin),
            target,
        }),
        stale: core::cell::Cell::new(false),
    };
    visit_values(value, meter, |value| {
        let result = (|| {
            let tables = program.tables.borrow();
            scan.constant(0, value, &tables)?;
            if let crate::value::Value::Function(function) = value {
                let shape = shapes
                    .get(function.body)
                    .and_then(Option::as_ref)
                    .ok_or_else(References::invalid)?;
                scan.check(0, Space::Node, shape.source_node)?;
                for ty in &function.meanings {
                    scan.ty(0, ty, &tables)?;
                }
                for guard in &function.guards {
                    scan.check(0, Space::Entry, guard.entry)?;
                    scan.predicate(0, &guard.predicate, &tables)?;
                    for (_, meaning) in guard.witnesses.iter() {
                        scan.ty(0, meaning.as_type(), &tables)?;
                    }
                }
            }
            Ok::<_, crate::value::Reason>(())
        })();
        result.map_err(|_| {
            meter.exhausted().map_or_else(
                || {
                    if scan.stale.get() {
                        crate::admission::RunError::StaleContext { at: scan.at }
                    } else {
                        crate::admission::RunError::InvalidReference {
                            at: scan.at,
                        }
                    }
                },
                Into::into,
            )
        })
    })
}
