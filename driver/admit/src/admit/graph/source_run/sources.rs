use super::super::super::machine;
use super::super::guards::GuardRoot;
use super::super::native_outputs::MapLayout;
use super::super::Trace;
use super::invalid;
use super::{RunBound, RunError, SourceRun, SourceWork, ValueSource};
use crate::meter::{Locator, RunMeter};
use crate::mir::Terminator;
use crate::value::structural::DefaultLeaf;
use alloc::rc::Rc;

impl SourceRun<'_, '_> {
    pub(in super::super) fn outcome_sources(
        &mut self,
        sources: usize,
        goal: usize,
        context: usize,
        block: usize,
        statement: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let mut complete = self.results[goal].complete
            && self.results[sources].done
            && self.results[sources].complete;
        for source in &self.results[sources].values {
            meter.work(1)?;
            let original = trace.native_base(*source, meter)?;
            if original == ValueSource::Data {
                SourceWork::emit(
                    &mut self.pending,
                    ValueSource::Data,
                    &[],
                    goal,
                    meter,
                )?;
            } else if let Some(key) =
                trace.switch_source_key(original, program, meter)?
            {
                SourceWork::emit(
                    &mut self.pending,
                    ValueSource::Outcome {
                        context,
                        block,
                        statement,
                        key,
                    },
                    &[],
                    goal,
                    meter,
                )?;
            } else {
                complete = false;
            }
        }
        self.results[goal].complete = complete;
        Ok(())
    }

    pub(in super::super) fn switch_sources(
        &mut self,
        sources: usize,
        goal: usize,
        context: usize,
        (block, target): (usize, usize),
        fields: &[usize],
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let mut complete = self.results[goal].complete
            && self.results[sources].done
            && self.results[sources].complete;
        let parent = trace.contexts.get(context).ok_or_else(invalid)?;
        let Some(Terminator::Switch {
            cases, otherwise, ..
        }) = program
            .bodies
            .get(parent.body)
            .and_then(|body| body.blocks.get(block))
            .map(|block| &block.terminator)
        else {
            return Err(invalid());
        };
        for source in &self.results[sources].values {
            meter.work(1)?;
            let physical = trace.native_base(*source, meter)?;
            // Data-only values may take any case; every part
            // of them is data-only.
            if physical == ValueSource::Data {
                SourceWork::emit(
                    &mut self.pending,
                    ValueSource::Data,
                    &[],
                    goal,
                    meter,
                )?;
                continue;
            }
            let key = trace.switch_source_key(physical, program, meter)?;
            if let Some(key) = key {
                meter.work(
                    u64::try_from(cases.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                let selected = cases
                    .iter()
                    .find(|(case, _)| *case == key)
                    .map(|(_, block)| *block)
                    .or(*otherwise);
                if selected != Some(target) {
                    continue;
                }
            } else {
                complete = false;
            }
            SourceWork::emit(&mut self.pending, *source, fields, goal, meter)?;
        }
        self.results[goal].complete = complete;
        Ok(())
    }

    pub(in super::super) fn preflight_sources(
        &mut self,
        sources: usize,
        goal: usize,
        allow_empty: bool,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        if self.results[sources].values.is_empty() && !allow_empty {
            self.results[goal].complete = false;
        }
        self.results[goal].complete &=
            self.results[sources].done && self.results[sources].complete;
        for source in &self.results[sources].values {
            SourceWork::reserve(0, meter)?;
            self.pending.push(SourceWork::Preflight {
                source: *source,
                goal,
            });
        }
        Ok(())
    }

    pub(in super::super) fn finish_entry(
        &mut self,
        goal: usize,
        sources: usize,
        context: usize,
        entry: usize,
        fields: &[usize],
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if !self.results[sources].done || !self.results[sources].complete {
            self.results[goal].complete = false;
        }
        for index in 0..self.results[sources].values.len() {
            meter.work(1)?;
            let source = self.results[sources].values[index];
            if let Some(mut view) =
                trace.view_state(source, program, trace.shapes, meter)?
            {
                trace.append_guards(
                    &mut view,
                    GuardRoot::Entry { context, entry },
                    &[],
                    program,
                    meter,
                )?;
                let view = trace.insert_view(view, meter)?;
                SourceWork::emit(
                    &mut self.pending,
                    ValueSource::View(view),
                    fields,
                    goal,
                    meter,
                )?;
            } else {
                SourceWork::emit(
                    &mut self.pending,
                    source,
                    fields,
                    goal,
                    meter,
                )?;
            }
        }
        Ok(())
    }
}

impl<'a> Trace<'a> {
    fn switch_source_key(
        &self,
        source: ValueSource<'a>,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        Ok(match source {
            ValueSource::Value(value) => machine::switch_value_key(value),
            ValueSource::DefaultPart(index) => {
                use machine::DefaultPartKind as Kind;
                match self.defaults.get(index).ok_or_else(invalid)?.kind {
                    Kind::Record { constructor, .. }
                    | Kind::Leaf(DefaultLeaf::Record { constructor, .. }) => {
                        Some(constructor)
                    }
                    Kind::Leaf(DefaultLeaf::Integer) => Some(0),
                    _ => None,
                }
            }
            ValueSource::DefaultLeaf(source) => match source.evidence.leaf {
                DefaultLeaf::Record { constructor, .. } => Some(constructor),
                DefaultLeaf::Integer => Some(0),
                _ => None,
            },
            ValueSource::MappedOutput(index) => {
                let output =
                    self.mapped_outputs.get(index).ok_or_else(invalid)?;
                match output.layout {
                    MapLayout::Sequence(_)
                    | MapLayout::SequenceSelection(_) => None,
                    MapLayout::Record { constructor, .. } => Some(constructor),
                }
            }
            ValueSource::Aggregate {
                context,
                block,
                statement,
                ..
            } => {
                let parent = self.contexts.get(context).ok_or_else(invalid)?;
                machine::switch_aggregate_key(
                    program,
                    self.shapes,
                    (parent.body, block, statement),
                    &parent.meanings.0,
                    meter,
                )?
            }
            ValueSource::Outcome { key, .. } => Some(key),
            _ => None,
        })
    }
}
