use super::super::{AggregateKind, MapLayout, NativeOutputKind, Value};
use super::{
    Demand, RunBound, RunError, SourceResult, SourceRun, SourceWork,
    ValueSource,
};
use crate::mir::{Operand, Rvalue, Statement};
use alloc::vec::Vec;

impl<'a> SourceRun<'a, '_> {
    #[expect(
        clippy::too_many_lines,
        reason = "the source interpreter: emit the requested fields of each source"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(in super::super) fn emit(
        &mut self,
        mut source: ValueSource<'a>,
        mut fields: Vec<usize>,
        goal: usize,
        invalid: &impl Fn() -> RunError,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if let ValueSource::DefaultPart(index) = source {
            use crate::vm::admission::DefaultPartKind as Kind;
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
                        &fields,
                        goal,
                        meter,
                    )?;
                }
                return Ok(());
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
                        &fields,
                        goal,
                        meter,
                    )?;
                } else {
                    self.results[goal].complete = false;
                }
                return Ok(());
            }
        }
        // Every part of a data-only value is data-only.
        if source == ValueSource::Data {
            fields.clear();
        }
        let input = match source {
            ValueSource::MappedOutput(index) => Some(
                trace.mapped_outputs.get(index).ok_or_else(invalid)?.source,
            ),
            ValueSource::NativeOutput(index) if fields.is_empty() => {
                let output = trace.outputs.get(index).ok_or_else(invalid)?;
                output.kind.selection().is_some().then_some(output.source)
            }
            _ => None,
        };
        if let Some(source) = input {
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
        }
        if let ValueSource::NativeOutput(index) = source {
            let output = trace.outputs.get(index).ok_or_else(invalid)?;
            self.results[goal].complete &=
                trace.calls.get(output.call).ok_or_else(invalid)?.complete;
        }
        if let ValueSource::DefaultLeaf(source) = source {
            self.results[goal].complete &=
                trace.default_leaf_schema(source, meter)?.1;
            if !fields.is_empty() {
                self.results[goal].complete = false;
                return Ok(());
            }
        }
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
                    return Ok(());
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
                            Demand {
                                fields: &fields,
                                goal,
                            },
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
                return Ok(());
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
        if !fields.is_empty() {
            if let ValueSource::NativeOutput(index) = source {
                let output = trace.outputs.get(index).ok_or_else(invalid)?;
                if let Some(input_extent) = output.kind.selection() {
                    let field =
                        u64::try_from(fields.pop().ok_or_else(invalid)?)
                            .map_err(|_| meter.refuse(RunBound::Work))?;
                    // Filter compacts later elements forward; Sort
                    // may move any original element to any position.
                    let first = if matches!(
                        output.kind,
                        NativeOutputKind::SortSequence { .. }
                    ) {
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
                                usize::try_from(index).map_err(|_| {
                                    meter.refuse(RunBound::Work)
                                })?,
                            );
                            SourceWork::emit(
                                &mut self.pending,
                                output.source,
                                &fields,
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
                        &fields,
                        goal,
                        meter,
                    )?;
                }
                return Ok(());
            }
        }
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
                    Demand {
                        fields: &fields,
                        goal,
                    },
                    None,
                    meter,
                )?;
                return Ok(());
            }
        }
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
                    Demand {
                        fields: &fields,
                        goal,
                    },
                    None,
                    meter,
                )?;
                return Ok(());
            }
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
