//! The code a block runs besides its call: guard test bodies entered, admits
//! settled, unmodeled forms refused at their site.
use super::super::machine;
use super::{ArgumentSource, OperandUse, Trace};
use crate::hir;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use alloc::rc::Rc;
use alloc::vec::Vec;

/// Where statement `index` of a block is (its terminator past the last).
pub(super) fn site_locator(
    program: &crate::mir::Program,
    (body, block, index): (usize, usize, usize),
) -> Locator {
    let tables = program.tables.borrow();
    let node = program
        .bodies
        .get(body)
        .and_then(|body| body.blocks.get(block))
        .and_then(|block| block.nodes.get(index))
        .copied();
    Locator {
        body: Some(body),
        block: Some(block),
        node,
        span: node
            .and_then(|node| tables.nodes.get(node))
            .map(|node| node.span)
            .unwrap_or_default(),
        ..Locator::default()
    }
}

impl<'a> Trace<'a> {
    /// The code a referenced block runs besides its call, by `site_code`
    /// of every statement and the terminator: test bodies are entered as
    /// predicate contexts of `context`, an admitted spot's guards through
    /// the admitted callee, and an unmodeled form refuses at its site.
    pub(super) fn site_code(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        (body, block): (usize, usize),
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use machine::SiteCode;
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(body),
                block: Some(block),
                ..Locator::default()
            },
        };
        let current = program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .ok_or_else(invalid)?;
        let mut progress = false;
        for index in 0..=current.statements.len() {
            meter.work(1)?;
            let code = current.statements.get(index).map_or_else(
                || machine::terminator_code(&current.terminator),
                machine::statement_code,
            );
            match code {
                SiteCode::Nothing | SiteCode::Call => {}
                SiteCode::Entry { entry, value } => {
                    let tables = program.tables.borrow();
                    let entered =
                        tables.entries.get(entry).ok_or_else(invalid)?;
                    // A component the path reaches has no operand source.
                    let value = entered.path.is_empty().then_some(value);
                    progress |= self.enter_tests(
                        program,
                        context,
                        (block, index),
                        (Some(entry), &entered.predicate, value),
                        meter,
                    )?;
                }
                SiteCode::Test { predicate, value } => {
                    progress |= self.enter_tests(
                        program,
                        context,
                        (block, index),
                        (None, predicate, Some(value)),
                        meter,
                    )?;
                }
                SiteCode::Admit { dest } => {
                    // Reading the admitted callee admits the spot as the VM
                    // does here, entering its guards (`guard_argument`), even
                    // when no call reads it later.
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    let (_, complete) = self.sources(
                        program,
                        references,
                        OperandUse {
                            default: None,
                            context,
                            block,
                            before: index + 1,
                            operand: crate::mir::Operand::Local(dest),
                            fields: alloc::vec![0],
                        },
                        meter,
                    )?;
                    // The callee may be the result of a call a later pass
                    // completes, so this answer holds for this pass only.
                    self.settle_admit(
                        context,
                        (body, block, index),
                        complete,
                        meter,
                    )?;
                }
                SiteCode::Unmodeled => {
                    self.refuse_site(
                        program,
                        context,
                        (body, block, index),
                        meter,
                    )?;
                }
            }
        }
        Ok(progress)
    }
    /// Enter the test bodies a predicate runs on `value` at a site of
    /// `context` (`predicate_test_contexts`, as `guard_argument` does).
    pub(super) fn enter_tests(
        &mut self,
        program: &'a crate::mir::Program,
        context: usize,
        (block, before): (usize, usize),
        (entry, predicate, value): (
            Option<usize>,
            &hir::Predicate,
            Option<crate::mir::Operand>,
        ),
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let owner = self.contexts.get(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        let witnesses = machine::site_witnesses(
            program,
            owner.body,
            &owner.meanings.0,
            predicate,
            meter,
        )?;
        let mut tests = Vec::new();
        machine::predicate_test_contexts(
            program,
            self.shapes,
            (entry, predicate, &witnesses),
            machine::TestReach::Value,
            meter,
            |body, meanings, _| {
                meter.nodes(1)?;
                meter.edges(1)?;
                tests.push((body, Rc::new(meanings)));
                Ok(())
            },
        )?;
        let known = self.guard_entries.len();
        for (body, meanings) in tests {
            let mut arguments = Vec::new();
            if let Some(operand) = value {
                meter.nodes(1)?;
                meter.edges(1)?;
                arguments.push(Some(ArgumentSource::Operand(OperandUse {
                    default: None,
                    context,
                    block,
                    before,
                    operand,
                    fields: Vec::new(),
                })));
            }
            let target = self.insert(body, meanings, None, arguments, meter)?;
            self.record_guard_entry(context, target, meter)?;
        }
        Ok(self.guard_entries.len() != known)
    }
    fn refuse_site(
        &mut self,
        program: &crate::mir::Program,
        context: usize,
        site: (usize, usize, usize),
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let at = site_locator(program, site);
        meter.work(
            u64::try_from(self.unmodeled.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !self.unmodeled.contains(&(context, at)) {
            meter.nodes(1)?;
            meter.edges(1)?;
            self.unmodeled.push((context, at));
        }
        Ok(())
    }
    /// Record this pass's answer for the `Admit` at `site` of `context`:
    /// open while its callee has no complete source, closed once it has.
    fn settle_admit(
        &mut self,
        context: usize,
        site: (usize, usize, usize),
        complete: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.unadmitted.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some(known) = self
            .unadmitted
            .iter_mut()
            .find(|known| known.0 == context && known.1 == site)
        {
            known.2 = !complete;
        } else if !complete {
            meter.nodes(1)?;
            meter.edges(1)?;
            self.unadmitted.push((context, site, true));
        }
        Ok(())
    }
}
