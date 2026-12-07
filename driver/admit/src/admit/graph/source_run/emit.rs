use super::super::native_outputs::{MapLayout, NativeOutputKind};
use super::super::{AggregateKind, Value};
use super::super::{CallResult, Trace};
use super::invalid;
use super::{
    Demand, RunBound, RunError, SourceResult, SourceRun, SourceWork,
    ValueSource,
};
use crate::meter::{Locator, RunMeter};
use crate::mir::{Operand, Rvalue, Statement};
use alloc::rc::Rc;
use alloc::vec::Vec;

impl<'a> SourceRun<'a, '_> {
    pub(in super::super) fn emit(
        &mut self,
        source: ValueSource<'a>,
        mut fields: Vec<usize>,
        goal: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        if self.emit_default_part(source, &mut fields, goal)? {
            return Ok(());
        }
        // Every part of a data-only value is data-only.
        if source == ValueSource::Data {
            fields.clear();
        }
        let input = match source {
            ValueSource::MappedOutput(index) => Some(
                self.trace
                    .mapped_outputs
                    .get(index)
                    .ok_or_else(invalid)?
                    .source,
            ),
            ValueSource::NativeOutput(index) if fields.is_empty() => {
                let output =
                    self.trace.outputs.get(index).ok_or_else(invalid)?;
                output.kind.selection().is_some().then_some(output.source)
            }
            _ => None,
        };
        if let Some(source) = input {
            self.schedule_input_readiness(source, goal)?;
        }
        if let ValueSource::NativeOutput(index) = source {
            let output = self.trace.outputs.get(index).ok_or_else(invalid)?;
            self.results[goal].complete &= self
                .trace
                .calls
                .get(output.call)
                .ok_or_else(invalid)?
                .complete;
        }
        if let ValueSource::DefaultLeaf(source) = source {
            self.results[goal].complete &=
                self.trace.default_leaf_schema(source, meter)?.1;
            if !fields.is_empty() {
                self.results[goal].complete = false;
                return Ok(());
            }
        }
        if self.emit_mapped_output(source, &mut fields, goal)? {
            return Ok(());
        }
        if !fields.is_empty() {
            if let ValueSource::NativeOutput(index) = source {
                return self.emit_native_fields(index, &mut fields, goal);
            }
        }
        if self.emit_outcome_fields(source, &fields, goal)? {
            return Ok(());
        }
        if self.emit_aggregate_fields(source, &fields, goal)? {
            return Ok(());
        }
        if !fields.is_empty()
            && matches!(
                source,
                ValueSource::View(_)
                    | ValueSource::Closure { .. }
                    | ValueSource::Dispatch { .. }
            )
        {
            self.results[goal].complete = false;
            return Ok(());
        }
        self.finish_emission(source, &fields, goal)
    }

    fn emit_default_part(
        &mut self,
        source: ValueSource<'a>,
        fields: &mut Vec<usize>,
        goal: usize,
    ) -> Result<bool, RunError> {
        let trace = &mut *self.trace;
        let meter = self.meter;
        if let ValueSource::DefaultPart(index) = source {
            use crate::admit::machine::DefaultPartKind as Kind;
            let part = trace.defaults.get(index).ok_or_else(invalid)?;
            self.results[goal].complete &= part.complete
                && part.source_complete
                && trace.calls[part.call].complete;
            if matches!(part.kind, Kind::Written) && part.function.is_none() {
                if part.values.is_empty() {
                    self.results[goal].complete = false;
                }
                for value in &part.values {
                    SourceWork::emit(
                        &mut self.pending,
                        *value,
                        fields,
                        goal,
                        meter,
                    )?;
                }
                return Ok(true);
            }
            if let Some(field) = fields.pop() {
                let child = match part.kind {
                    Kind::Array(length) if field < length => {
                        part.children.first().copied()
                    }
                    Kind::Tuple | Kind::Record { .. } => {
                        part.children.get(field).copied()
                    }
                    _ => None,
                };
                if let Some(child) = child {
                    SourceWork::emit(
                        &mut self.pending,
                        ValueSource::DefaultPart(child),
                        fields,
                        goal,
                        meter,
                    )?;
                } else {
                    self.results[goal].complete = false;
                }
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn emit_mapped_output(
        &mut self,
        source: ValueSource<'a>,
        fields: &mut Vec<usize>,
        goal: usize,
    ) -> Result<bool, RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if let ValueSource::MappedOutput(index) = source {
            let output = trace.mapped_outputs.get(index).ok_or_else(invalid)?;
            self.results[goal].complete &=
                trace.calls.get(output.call).ok_or_else(invalid)?.complete;
            if let Some(field) = fields.pop() {
                let valid = match output.layout {
                    MapLayout::Sequence(length)
                    | MapLayout::SequenceSelection(length) => {
                        u64::try_from(field).is_ok_and(|field| field < length)
                    }
                    MapLayout::Record { .. } => field == 0,
                };
                if !valid {
                    self.results[goal].complete = false;
                    return Ok(true);
                }
                let mut found = false;
                for element in &output.elements {
                    meter.work(1)?;
                    if element.index.is_some_and(|index| index != field) {
                        continue;
                    }
                    for result in &element.results {
                        found = true;
                        self.results[goal].complete &= trace.emit_completed(
                            *result,
                            Demand { fields, goal },
                            &mut self.pending,
                            program,
                            self.references,
                            meter,
                        )?;
                    }
                }
                if !found {
                    self.results[goal].complete = false;
                }
                return Ok(true);
            }
            // Publishing the known layout does not certify unknown
            // callback returns; resolve their original result sources.
            meter.nodes(2)?;
            let ready = self.results.len();
            let empty = matches!(
                output.layout,
                MapLayout::Sequence(0) | MapLayout::SequenceSelection(0)
            );
            self.results.push(SourceResult {
                values: Vec::new(),
                complete: empty || !output.elements.is_empty(),
                done: false,
            });
            SourceWork::reserve(0, meter)?;
            self.pending
                .push(SourceWork::Readiness { goal, prior: ready });
            SourceWork::reserve(0, meter)?;
            self.pending.push(SourceWork::Done { goal: ready });
            for element in &output.elements {
                meter.work(1)?;
                if element.results.is_empty() {
                    self.results[ready].complete = false;
                }
                for result in &element.results {
                    self.results[ready].complete &= trace.emit_completed(
                        *result,
                        Demand {
                            fields: &[],
                            goal: ready,
                        },
                        &mut self.pending,
                        program,
                        self.references,
                        meter,
                    )?;
                }
            }
        }
        Ok(false)
    }

    fn emit_native_fields(
        &mut self,
        index: usize,
        fields: &mut Vec<usize>,
        goal: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let meter = self.meter;
        let output = trace.outputs.get(index).ok_or_else(invalid)?;
        if let Some(input_extent) = output.kind.selection() {
            let field = u64::try_from(fields.pop().ok_or_else(invalid)?)
                .map_err(|_| meter.refuse(RunBound::Work))?;
            // Filter compacts later elements forward; Sort
            // may move any original element to any position.
            let first =
                if matches!(output.kind, NativeOutputKind::SortSequence { .. })
                {
                    0
                } else {
                    field
                };
            if field >= input_extent {
                self.results[goal].complete = false;
            } else {
                for index in first..input_extent {
                    meter.work(1)?;
                    fields.push(
                        usize::try_from(index)
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    );
                    SourceWork::emit(
                        &mut self.pending,
                        output.source,
                        fields,
                        goal,
                        meter,
                    )?;
                    fields.pop();
                }
            }
        } else {
            SourceWork::emit(
                &mut self.pending,
                output.source,
                fields,
                goal,
                meter,
            )?;
        }
        Ok(())
    }

    fn emit_outcome_fields(
        &mut self,
        source: ValueSource<'a>,
        fields: &[usize],
        goal: usize,
    ) -> Result<bool, RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if let ValueSource::Outcome {
            context,
            block,
            statement,
            ..
        } = source
        {
            if !fields.is_empty() {
                let parent = trace.contexts.get(context).ok_or_else(invalid)?;
                let Some(Statement::Assign(_, Rvalue::Use(operand))) = program
                    .bodies
                    .get(parent.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(invalid());
                };
                SourceWork::read(
                    &mut self.pending,
                    context,
                    (block, statement),
                    *operand,
                    Demand { fields, goal },
                    None,
                    meter,
                )?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn emit_aggregate_fields(
        &mut self,
        source: ValueSource<'a>,
        fields: &[usize],
        goal: usize,
    ) -> Result<bool, RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if let ValueSource::Aggregate {
            kind,
            context,
            block,
            statement,
        } = source
        {
            if !fields.is_empty() {
                let parent = trace.contexts.get(context).ok_or_else(invalid)?;
                let Some(Statement::Assign(local, value)) = program
                    .bodies
                    .get(parent.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(invalid());
                };
                if AggregateKind::of(value) != Some(kind) {
                    return Err(invalid());
                }
                SourceWork::read(
                    &mut self.pending,
                    context,
                    (block, statement + 1),
                    Operand::Local(*local),
                    Demand { fields, goal },
                    None,
                    meter,
                )?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn schedule_input_readiness(
        &mut self,
        source: ValueSource<'a>,
        goal: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        meter.nodes(2)?;
        let input = self.results.len();
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        SourceWork::reserve(0, meter)?;
        self.pending
            .push(SourceWork::Readiness { goal, prior: input });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: input });
        SourceWork::emit(&mut self.pending, source, &[], input, meter)?;
        Ok(())
    }

    fn finish_emission(
        &mut self,
        mut source: ValueSource<'a>,
        fields: &[usize],
        goal: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        if let ValueSource::Value(mut value) = source {
            for field in fields.iter().rev() {
                meter.work(1)?;
                let next = match value {
                    Value::Record(record) => record.fields.get(*field),
                    Value::Tuple(parts) | Value::Seq(parts) => {
                        parts.get(*field)
                    }
                    Value::Packed(packed) => Some(packed.value()),
                    Value::Text(_) => {
                        self.results[goal].complete = false;
                        None
                    }
                    _ => None,
                };
                let Some(next) = next else {
                    self.results[goal].complete = false;
                    return Ok(());
                };
                value = next;
            }
            source = ValueSource::Value(value);
        } else if !fields.is_empty() {
            return Ok(());
        }
        meter.work(
            u64::try_from(self.results[goal].values.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if !self.results[goal].values.contains(&source) {
            meter.edges(1)?;
            self.results[goal].values.push(source);
        }
        Ok(())
    }
}

impl<'a> Trace<'a> {
    pub(in super::super) fn emit_completed(
        &self,
        result: CallResult,
        demand: Demand<'_>,
        pending: &mut Vec<SourceWork<'a>>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let source = match result {
            CallResult::Body(_) => None,
            CallResult::View(index) => Some(ValueSource::View(index)),
            CallResult::NativeOutput(index) => {
                let output = self.outputs.get(index).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                // The initial accumulator is the original value itself.
                Some(if output.kind == NativeOutputKind::FoldInitial {
                    output.source
                } else {
                    ValueSource::NativeOutput(index)
                })
            }
            CallResult::MappedOutput(index) => {
                Some(ValueSource::MappedOutput(index))
            }
            CallResult::DefaultLeaf(source) => {
                Some(ValueSource::DefaultLeaf(source))
            }
            CallResult::DefaultPart(part) => {
                Some(ValueSource::DefaultPart(part))
            }
            CallResult::Data => Some(ValueSource::Data),
        };
        let CallResult::Body(target) = result else {
            let source = source.expect("every other result is a source");
            SourceWork::emit(
                pending,
                source,
                demand.fields,
                demand.goal,
                meter,
            )?;
            return Ok(true);
        };
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let entered = self.contexts.get(target).ok_or_else(invalid)?;
        let mut found = false;
        for &(body, block) in references {
            meter.work(1)?;
            if body != entered.body || !entered.feasible.block(block) {
                continue;
            }
            let block_value = program
                .bodies
                .get(body)
                .and_then(|body| body.blocks.get(block))
                .ok_or_else(invalid)?;
            if matches!(block_value.terminator, crate::mir::Terminator::Return)
            {
                found = true;
                SourceWork::read(
                    pending,
                    target,
                    (block, block_value.statements.len()),
                    crate::mir::Operand::Local(0),
                    demand,
                    None,
                    meter,
                )?;
            }
        }
        Ok(found)
    }
}
