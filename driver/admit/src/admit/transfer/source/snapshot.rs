//! A run snapshot: the run it holds (program, globals, coverage, catalog
//! and code), freezing it, and the checks a thawed one must pass.
use super::export::freeze_graph;
use super::{Export, Import, Local, Owner, Product, Result, Snapshot};
use crate::codec::{Codec, DecodeError, Reader, Result as Decoded, Writer};
use crate::meter::transfer::{invalid, TransferBound, TransferMeter};
use alloc::{rc::Rc, vec::Vec};

#[derive(Default)]
pub struct Coverage {
    pub bodies: Vec<bool>,
    pub constants: Vec<bool>,
    pub globals: Vec<bool>,
    pub modules: Vec<bool>,
}
product_struct!(FrozenCoverage, Coverage, {
    bodies: Vec<bool>, constants: Vec<bool>, globals: Vec<bool>, modules: Vec<bool>,
});

pub enum Global {
    Unavailable,
    Unset,
    Completed(crate::value::Value),
}
product_enum!(FrozenGlobal, Global, {}, { Completed(value: crate::value::Value) }, { Unavailable, Unset });

pub struct Run {
    pub program: Rc<crate::mir::Program>,
    pub shapes: Vec<Option<Rc<crate::mir::shape::BodyShape>>>,
    pub owners: Vec<Rc<crate::admit::producer::Catalog>>,
    pub root: crate::value::Value,
    pub globals: Vec<Global>,
    pub initialized: Vec<bool>,
    pub coverage: Coverage,
    pub catalog: Rc<crate::admit::producer::Catalog>,
    // Keep source-only Executable input outside the packet's type graph.
    // Code's producer releases the metadata arena last.
    pub code: Rc<crate::admit::producer::Code>,
}
product_struct!(FrozenRun, Run, {
    program: Rc<crate::mir::Program>,
    shapes: Vec<Option<Rc<crate::mir::shape::BodyShape>>>,
    owners: Vec<Rc<crate::admit::producer::Catalog>>,
    root: crate::value::Value, globals: Vec<Global>, initialized: Vec<bool>, coverage: Coverage,
    catalog: Rc<crate::admit::producer::Catalog>,
    code: Rc<crate::admit::producer::Code>,
});

impl Snapshot {
    pub fn freeze(run: &Run, meter: &mut TransferMeter) -> Result<Self> {
        meter.payload::<Run>(1)?;
        meter.work(run.coverage.constants.len())?;
        meter.work(run.coverage.globals.len())?;
        meter.add(
            TransferBound::Roots,
            run.coverage
                .constants
                .iter()
                .filter(|covered| **covered)
                .count()
                .checked_add(
                    run.coverage
                        .globals
                        .iter()
                        .filter(|covered| **covered)
                        .count(),
                )
                .ok_or_else(invalid)?,
        )?;
        crate::admit::transfer::copy::value_depth(meter, &run.root)?;
        for global in &run.globals {
            if let Global::Completed(value) = global {
                crate::admit::transfer::copy::value_depth(meter, value)?;
            }
        }
        for value in &run.program.constants {
            crate::admit::transfer::copy::value_depth(meter, value)?;
        }
        freeze_graph(run, meter)
    }
}

impl Snapshot {
    pub fn thaw(&mut self, meter: &mut TransferMeter) -> Result<Run> {
        meter.payload::<Run>(1)?;
        let mut input = self.import(meter)?;
        let mut run = Owner::new(Run::thaw(&mut self.root, &mut input)?);
        let value = run.0.as_ref().expect("staged run");
        crate::admit::transfer::copy::value_depth(input.meter, &value.root)?;
        for global in &value.globals {
            if let Global::Completed(value) = global {
                crate::admit::transfer::copy::value_depth(input.meter, value)?;
            }
        }
        for value in &value.program.constants {
            crate::admit::transfer::copy::value_depth(input.meter, value)?;
        }
        let program = &value.program;
        let tables = program.tables.borrow();
        if value.shapes.len() != program.bodies.len()
            || !Rc::ptr_eq(&program.tables, &value.catalog.tables)
            || value.owners.len() != program.bodies.len()
            || value.globals.len() != tables.definitions.len()
            || value.initialized.len() != tables.modules.len()
            || value.coverage.globals.len() != value.globals.len()
            || value.coverage.bodies.len() != program.bodies.len()
            || value.coverage.constants.len() != program.constants.len()
            || value.coverage.modules.len() != tables.modules.len()
        {
            return Err(invalid());
        }
        drop(tables);
        input.meter.work(value.coverage.constants.len())?;
        input.meter.work(value.coverage.globals.len())?;
        input.meter.add(
            TransferBound::Roots,
            value
                .coverage
                .constants
                .iter()
                .filter(|covered| **covered)
                .count()
                .checked_add(
                    value
                        .coverage
                        .globals
                        .iter()
                        .filter(|covered| **covered)
                        .count(),
                )
                .ok_or_else(invalid)?,
        )?;
        for (state, covered) in
            value.globals.iter().zip(&value.coverage.globals)
        {
            input.meter.work(1)?;
            if !matches!(
                (state, covered),
                (Global::Unavailable, false)
                    | (Global::Unset | Global::Completed(_), true)
            ) {
                return Err(invalid());
            }
        }
        for local in &input.locals {
            input.meter.work(1)?;
            // The host input's and each host reply's entry must name an
            // entry of its tables before compile or a run indexes it.
            if let Local::Program(program) = local {
                check_program_indices(program, input.meter)?;
            }
            if let Local::Tables(table) = local {
                let table = table.borrow();
                input.meter.work(table.declarations.len())?;
                if table.declarations.iter().any(|declaration| {
                    declaration
                        .reply
                        .is_some_and(|entry| entry >= table.entries.len())
                }) {
                    return Err(invalid());
                }
                // Validate private nominal-cache coordinates before any staged
                // source owner or machine can be published.
                drop(input.meter.inspect(|meter| {
                    table
                        .resource_cache
                        .transfer_snapshot(table.meanings.len(), meter)
                })?);
            }
        }
        input.attach(&value.code.owner)?;
        Ok(run.take())
    }
}

/// Refuses a program whose host input names no entry of its tables, or
/// whose main, init, global, definition or test names no body of its own,
/// or whose init names no module of its tables.
pub(super) fn check_program_indices(
    program: &crate::mir::Program,
    meter: &TransferMeter,
) -> Result<()> {
    let tables = program.tables.borrow();
    if program
        .input
        .is_some_and(|entry| entry >= tables.entries.len())
    {
        return Err(invalid());
    }
    meter.work(
        1 + program.inits.len()
            + program.globals.len()
            + program.definitions.len()
            + program.tests.len(),
    )?;
    let body = |index: usize| index < program.bodies.len();
    if !body(program.main)
        || !program
            .inits
            .iter()
            .all(|&(module, init)| module < tables.modules.len() && body(init))
        || !program
            .globals
            .iter()
            .chain(&program.definitions)
            .chain(&program.tests)
            .flatten()
            .all(|&index| body(index))
    {
        return Err(invalid());
    }
    Ok(())
}
