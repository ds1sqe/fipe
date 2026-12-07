//! Contexts: interning a context, recording what entered it and passing entry
//! along call and guard edges, and its cached outcome-copy schemas.
use super::super::machine;
use super::flow::Feasible;
use super::{ArgumentSource, Context, EnteredBy, Trace, ValueSource};
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::typework;
use alloc::rc::Rc;
use alloc::vec::Vec;

impl<'a> Trace<'a> {
    /// Activation is monotone and independent of context canonicalization. An
    /// existing retained context must still progress when a real edge enters it.
    pub(super) fn enter(
        &mut self,
        context: usize,
        by: EnteredBy,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let owner = self.contexts.get_mut(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        if owner.entered_by.is_some() {
            return Ok(false);
        }
        meter.edges(1)?;
        owner.entered_by = Some(by);
        Ok(true)
    }

    pub(super) fn enter_call_targets(
        &mut self,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let owner =
            self.calls
                .get(call)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                })?;
        if self.contexts[owner.context].entered_by.is_none() {
            return Ok(false);
        }
        let mut progress = false;
        for index in 0..self.calls[call].targets.len() {
            meter.work(1)?;
            let target = self.calls[call].targets[index];
            progress |= self.enter(target, EnteredBy::Call(call), meter)?;
        }
        Ok(progress)
    }

    pub(super) fn record_guard_entry(
        &mut self,
        context: usize,
        target: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for edge in &self.guard_entries {
            meter.work(1)?;
            if *edge == (context, target) {
                return Ok(());
            }
        }
        meter.nodes(1)?;
        meter.edges(2)?;
        self.guard_entries.push((context, target));
        Ok(())
    }
    pub(super) fn enter_guard_targets(
        &mut self,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = false;
        for index in 0..self.guard_entries.len() {
            meter.work(1)?;
            let (context, target) = self.guard_entries[index];
            if self.contexts[context].entered_by.is_some() {
                progress |=
                    self.enter(target, EnteredBy::Predicate(context), meter)?;
            }
        }
        Ok(progress)
    }

    pub(super) fn insert(
        &mut self,
        body: usize,
        meanings: Rc<Forest>,
        origin: Option<ValueSource<'a>>,
        arguments: Vec<Option<ArgumentSource<'a>>>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        for (index, prior) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if prior.body != body
                || prior.origin != origin
                || prior.meanings.0.len() != meanings.0.len()
                || prior.arguments.len() != arguments.len()
            {
                continue;
            }
            let mut equal = true;
            for (a, b) in prior.arguments.iter().zip(&arguments) {
                let same = ArgumentSource::same(a.as_ref(), b.as_ref(), meter)?;
                if !same {
                    equal = false;
                    break;
                }
            }
            if !equal {
                continue;
            }
            for (a, b) in prior.meanings.0.iter().zip(&meanings.0) {
                if !typework::types_equal(a, b, meter)? {
                    equal = false;
                    break;
                }
            }
            if equal {
                return Ok(index);
            }
        }
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.nodes(1)?;
        let feasible = Rc::new(Feasible::build(
            self.program,
            self.shapes,
            &meanings.0,
            body,
            self.facts
                .as_deref()
                .filter(|_| origin.is_none() && arguments.is_empty()),
            meter,
        )?);
        self.contexts.push(Context {
            feasible,
            entered_by: None,
            returned_complete: false,
            outcome_copies: core::cell::RefCell::default(),
            body,
            meanings,
            origin,
            arguments,
        });
        Ok(self.contexts.len() - 1)
    }

    pub(super) fn outcome_schema(
        &self,
        context: usize,
        block: usize,
        statement: usize,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Rc<Forest>, RunError> {
        let parent = &self.contexts[context];
        let mut copies = parent.outcome_copies.borrow_mut();
        meter.work(
            u64::try_from(copies.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some((_, _, schema)) =
            copies.iter().find(|(prior_block, prior_statement, _)| {
                (*prior_block, *prior_statement) == (block, statement)
            })
        {
            return Ok(Rc::clone(schema));
        }
        let schema = machine::outcome_copy_schema(
            program,
            self.shapes,
            (parent.body, block, statement),
            &parent.meanings.0,
            meter,
        )?;
        meter.nodes(1 + usize::from(copies.is_empty()))?;
        meter.edges(3)?;
        let schema = Rc::new(schema);
        copies.push((block, statement, Rc::clone(&schema)));
        Ok(schema)
    }
}
