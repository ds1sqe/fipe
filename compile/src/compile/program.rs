//! Full-unit lowering and final assembly of all reachable bodies.
use super::{stored, Capture, Lowered, Lowering, Pending};
use crate::{hir, mir};
use alloc::{rc::Rc, vec::Vec};

pub(super) fn lower(
    unit: &hir::Unit,
    capture: Option<Capture>,
) -> mir::Program {
    (|| -> Lowered<mir::Program> {
        let tables = unit.tables();
        let mut lowering =
            Lowering::new(&tables, stored(&tables, false, None)?, None)?;
        let main = lowering.main(&unit.main)?;
        lowering.deliver_written(
            unit.written_members.as_deref().map_or(&[], Vec::as_slice),
        )?;
        let inits = (0..tables.modules.len())
            .map(|module| {
                lowering
                    .lines(&tables.modules[module].lines)
                    .map(|body| (module, body))
            })
            .collect::<Result<Vec<_>, _>>()?;
        lowering.program(unit, inits, main, unit.input, capture)
    })()
    .expect("ordinary compiler has no admission quota")
}

impl Lowering<'_> {
    /// Lower the pending bodies and assemble the program.
    pub(super) fn program(
        &mut self,
        unit: &hir::Unit,
        inits: Vec<(usize, usize)>,
        main: usize,
        input: Option<usize>,
        capture: Option<Capture>,
    ) -> Lowered<mir::Program> {
        Ok({
            if let Some(entry) = input {
                let tables = self.tables;
                self.reach_predicate(&tables.entries[entry].predicate)?;
            }
            loop {
                while let Some(pending) = self.pending.pop() {
                    match pending {
                        Pending::Definition(definition, body) => {
                            self.definition(definition, body)?;
                        }
                        Pending::Test(test, body) => self.test(test, body)?,
                        Pending::Global(definition, body) => {
                            self.global(definition, body)?;
                        }
                    }
                }
                self.complete_receiver_adapters()?;
                if self.pending.is_empty() {
                    break;
                }
            }
            mir::Program {
                host_contracts: match capture {
                    Some(capture) => Some(capture(
                        self.tables,
                        &self.host_bodies,
                        self.admission_meter.as_ref(),
                    )?),
                    None => None,
                },
                tables: Rc::clone(&unit.tables),
                bodies: core::mem::take(&mut self.bodies),
                receiver_adapters: core::mem::take(&mut self.receiver_adapters),
                receiver_contexts: core::mem::take(&mut self.receiver_contexts),
                constants: core::mem::take(&mut self.constants),
                definitions: core::mem::take(&mut self.definitions),
                tests: core::mem::take(&mut self.tests),
                globals: core::mem::take(&mut self.globals),
                inits,
                main,
                input,
            }
        })
    }
}
