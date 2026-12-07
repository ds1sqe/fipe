//! Native callbacks: the callee views a collection native enters with its
//! collection's sources, and which argument holds that collection.
use super::super::machine;
use super::apply::{Application, CallSite};
use super::data_only::primitive_type;
use super::native_outputs::{MapLayout, NativeOutputKind};
use super::source_run::SourceWork;
use super::{
    AggregateKind, ArgumentSource, CallResult, OperandUse, Trace, ValueSource,
};
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::structural::DefaultLeaf;
use crate::value::{typework, Value};
use crate::vm::natives::Callback;
use alloc::rc::Rc;
use alloc::vec::Vec;

/// The argument holding a callback native's original collection, as the VM
/// natives read it (`fold init f items`, `sort by desc items`).
pub(super) const fn collection_parameter(callback: Callback) -> usize {
    match callback {
        Callback::Fold | Callback::Sort => 2,
        _ => 1,
    }
}

impl<'a> Trace<'a> {
    #[expect(
        clippy::too_many_lines,
        reason = "one native callback model; its outputs share the same input walk"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn native_callback_application(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        at: CallSite<'_>,
        callback: Callback,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        use crate::mir::{Rvalue, Statement};
        let CallSite {
            context,
            site,
            args,
            shape,
        } = at;
        let sequence = matches!(
            callback,
            Callback::Map | Callback::Filter | Callback::Fold | Callback::Sort
        );
        let payload = matches!(callback, Callback::Map | Callback::Then);
        // Filter and Sort return whole original elements; their callback
        // returns only select or order them.
        let selects = matches!(callback, Callback::Filter | Callback::Sort);
        let selection = |input_extent| {
            if callback == Callback::Sort {
                NativeOutputKind::SortSequence { input_extent }
            } else {
                NativeOutputKind::FilterSequence { input_extent }
            }
        };
        let input = collection_parameter(callback);
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let function = *args.get(callback.parameter()).ok_or_else(invalid)?;
        let collection = *args.get(input).ok_or_else(invalid)?;
        let query = |operand| OperandUse {
            default: None,
            context,
            block: site.0,
            before: site.1,
            operand,
            fields: Vec::new(),
        };
        let (functions, functions_ready) =
            self.sources(program, references, query(function), meter)?;
        let (collections, mut ready) =
            self.sources(program, references, query(collection), meter)?;
        meter.nodes(2)?;
        let invocation = Rc::new(machine::native_callback_shape(
            program, shape, callback, meter,
        )?);
        // Each element is the callback's last argument (after Fold's accumulator).
        let element = callback.arity() - 1;
        let primitive = primitive_type(
            invocation.parameters().get(element).ok_or_else(invalid)?,
            &self.prelude,
        );
        let mut inputs = Vec::new();
        meter.nodes(1)?;
        let mut passthrough = Vec::new();
        meter.nodes(1)?;
        let mut mapped = Vec::new();
        meter.nodes(1)?;
        let mut filtered = Vec::new();
        let mut data = false;
        for source in collections {
            let original = source;
            let source = self.native_base(source, meter)?;
            meter.work(1)?;
            match source {
                ValueSource::Value(value) => {
                    let items: &[Value] = match value {
                        Value::Seq(items) if sequence => items,
                        Value::Record(record)
                            if payload && record.constructor == 0 =>
                        {
                            record.fields.get(..1).ok_or_else(invalid)?
                        }
                        Value::Record(record)
                            if payload && record.constructor != 0 =>
                        {
                            meter.edges(1)?;
                            passthrough.push(original);
                            &[]
                        }
                        _ => &[],
                    };
                    if selects {
                        if let Value::Seq(items) = value {
                            let extent = u64::try_from(items.len())
                                .map_err(|_| meter.refuse(RunBound::Edges))?;
                            if let Some(output) = self.insert_filtered_output(
                                call,
                                original,
                                selection(extent),
                                &invocation,
                                program,
                                meter,
                            )? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {
                                ready = false;
                            }
                        } else {
                            ready = false;
                        }
                    }
                    let output = if callback == Callback::Map {
                        let layout = match value {
                            Value::Seq(items) => Some(MapLayout::Sequence(
                                u64::try_from(items.len()).map_err(|_| {
                                    meter.refuse(RunBound::Edges)
                                })?,
                            )),
                            Value::Record(record)
                                if record.constructor == 0 =>
                            {
                                Some(MapLayout::Record {
                                    meaning: record.meaning,
                                    constructor: record.constructor,
                                })
                            }
                            _ => None,
                        };
                        if let Some(layout) = layout {
                            let output = self.create_mapped_output(
                                call,
                                original,
                                layout,
                                &invocation,
                                program,
                                meter,
                            )?;
                            if let Some(output) = output {
                                meter.edges(1)?;
                                mapped.push(output);
                            } else {
                                ready = false;
                            }
                            output
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if primitive {
                        if !items.is_empty() {
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, None)),
                                None,
                            ));
                        }
                    } else {
                        for (index, item) in items.iter().enumerate() {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.edges(2)?;
                            inputs.push((
                                output.map(|output| (output, Some(index))),
                                Some(ArgumentSource::Sources(alloc::vec![
                                    ValueSource::Value(item)
                                ])),
                            ));
                        }
                    }
                }
                ValueSource::Aggregate {
                    kind,
                    context: creator,
                    block,
                    statement,
                } => {
                    let owner =
                        self.contexts.get(creator).ok_or_else(invalid)?;
                    let Some(Statement::Assign(_, value)) = program
                        .bodies
                        .get(owner.body)
                        .and_then(|body| body.blocks.get(block))
                        .and_then(|block| block.statements.get(statement))
                    else {
                        return Err(invalid());
                    };
                    if AggregateKind::of(value) != Some(kind) {
                        return Err(invalid());
                    }
                    let (mut operands, known) = machine::aggregate_operands(
                        value,
                        &owner.meanings.0,
                        meter,
                    )?;
                    match value {
                        Rvalue::Array(_) | Rvalue::Repeat { .. }
                            if sequence => {}
                        Rvalue::Construct { constructor: 0, .. }
                        | Rvalue::Wrap { constructor: 0, .. }
                            if payload =>
                        {
                            operands = operands.get(..1).ok_or_else(invalid)?;
                        }
                        Rvalue::Construct { constructor, .. }
                        | Rvalue::Wrap { constructor, .. }
                            if payload && *constructor != 0 =>
                        {
                            meter.edges(1)?;
                            passthrough.push(original);
                            continue;
                        }
                        _ => continue,
                    }
                    ready &= known;
                    if !known {
                        continue;
                    }
                    let repeated = matches!(value, Rvalue::Repeat { .. });
                    let layout = match value {
                        Rvalue::Array(parts) => Some(MapLayout::Sequence(
                            u64::try_from(parts.len())
                                .map_err(|_| meter.refuse(RunBound::Edges))?,
                        )),
                        Rvalue::Repeat { length, .. } => {
                            machine::repeat_length(
                                length,
                                &owner.meanings.0,
                                meter,
                            )?
                            .map(MapLayout::Sequence)
                        }
                        Rvalue::Construct {
                            meaning,
                            constructor,
                            ..
                        }
                        | Rvalue::Wrap {
                            meaning,
                            constructor,
                            ..
                        } => Some(MapLayout::Record {
                            meaning: *meaning,
                            constructor: *constructor,
                        }),
                        _ => None,
                    };
                    if selects {
                        if let Some(MapLayout::Sequence(extent)) = layout {
                            if let Some(output) = self.insert_filtered_output(
                                call,
                                original,
                                selection(extent),
                                &invocation,
                                program,
                                meter,
                            )? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {
                                ready = false;
                            }
                        } else {
                            ready = false;
                        }
                    }
                    let output = if callback == Callback::Map {
                        if let Some(layout) = layout {
                            let output = self.create_mapped_output(
                                call,
                                original,
                                layout,
                                &invocation,
                                program,
                                meter,
                            )?;
                            if let Some(output) = output {
                                meter.edges(1)?;
                                mapped.push(output);
                            } else {
                                ready = false;
                            }
                            output
                        } else {
                            ready = false;
                            None
                        }
                    } else {
                        None
                    };
                    if primitive {
                        if !operands.is_empty() {
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, None)),
                                None,
                            ));
                        }
                    } else {
                        for (index, operand) in operands.iter().enumerate() {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| {
                                    (output, (!repeated).then_some(index))
                                }),
                                Some(ArgumentSource::Operand(OperandUse {
                                    default: None,
                                    context: creator,
                                    block,
                                    before: statement,
                                    operand: *operand,
                                    fields: Vec::new(),
                                })),
                            ));
                        }
                    }
                }
                ValueSource::MappedOutput(index) => {
                    let prior =
                        self.mapped_outputs.get(index).ok_or_else(invalid)?;
                    let previous =
                        self.calls.get(prior.call).ok_or_else(invalid)?;
                    if !typework::types_equal(
                        previous.shape.result(),
                        shape.parameters().get(input).ok_or_else(invalid)?,
                        meter,
                    )? {
                        return Err(invalid());
                    }
                    ready &= previous.complete;
                    let layout = prior.layout;
                    let count = match layout {
                        MapLayout::Sequence(count)
                        | MapLayout::SequenceSelection(count)
                            if sequence =>
                        {
                            count
                        }
                        MapLayout::Record { constructor: 0, .. } if payload => {
                            1
                        }
                        _ => {
                            ready = false;
                            continue;
                        }
                    };
                    meter.nodes(1)?;
                    meter.edges(prior.elements.len())?;
                    meter.work(
                        u64::try_from(prior.elements.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    let positions = prior
                        .elements
                        .iter()
                        .map(|element| element.index)
                        .collect::<Vec<_>>();
                    if selects {
                        if let Some(output) = self.insert_filtered_output(
                            call,
                            original,
                            selection(count),
                            &invocation,
                            program,
                            meter,
                        )? {
                            meter.edges(1)?;
                            filtered.push(output);
                        } else {
                            ready = false;
                        }
                    }
                    let output = if callback == Callback::Map {
                        let output = self.create_mapped_output(
                            call,
                            original,
                            layout,
                            &invocation,
                            program,
                            meter,
                        )?;
                        if let Some(output) = output {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {
                            ready = false;
                        }
                        output
                    } else {
                        None
                    };
                    if count == 0 {
                        continue;
                    }
                    if primitive {
                        meter.edges(1)?;
                        inputs
                            .push((output.map(|output| (output, None)), None));
                    } else {
                        if positions.is_empty() {
                            ready = false;
                        }
                        for position in positions {
                            let field = position.unwrap_or(0);
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            let projected = self.source_work(
                                program,
                                references,
                                SourceWork::Emit {
                                    source: original,
                                    fields: alloc::vec![field],
                                    goal: 0,
                                },
                                meter,
                            )?;
                            ready &= projected.complete;
                            if projected.values.is_empty() {
                                ready = false;
                                continue;
                            }
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, position)),
                                Some(ArgumentSource::Sources(projected.values)),
                            ));
                        }
                    }
                }
                ValueSource::DefaultLeaf(source) => {
                    let (producer_type, producer_ready) =
                        self.default_leaf_schema(source, meter)?;
                    ready &= producer_ready;
                    let current_input =
                        shape.parameters().get(input).ok_or_else(invalid)?;
                    let original_input =
                        if let ValueSource::NativeOutput(index) = original {
                            let prior =
                                self.outputs.get(index).ok_or_else(invalid)?;
                            let owner = self
                                .calls
                                .get(prior.call)
                                .ok_or_else(invalid)?;
                            ready &= owner.complete;
                            if !typework::types_equal(
                                owner.shape.result(),
                                current_input,
                                meter,
                            )? {
                                return Err(invalid());
                            }
                            self.calls
                                .get(prior.origin)
                                .and_then(|call| call.shape.parameters().get(1))
                                .ok_or_else(invalid)?
                        } else {
                            current_input
                        };
                    if !typework::types_equal(
                        producer_type,
                        original_input,
                        meter,
                    )? {
                        return Err(invalid());
                    }
                    if matches!(source.evidence.leaf,
                        DefaultLeaf::Record {constructor, ..} if constructor != 0)
                        && payload
                    {
                        meter.edges(1)?;
                        passthrough.push(original);
                    } else if source.evidence.leaf == DefaultLeaf::Sequence
                        && callback == Callback::Map
                    {
                        if let Some(output) = self.create_mapped_output(
                            call,
                            original,
                            MapLayout::Sequence(0),
                            &invocation,
                            program,
                            meter,
                        )? {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {
                            ready = false;
                        }
                    } else if source.evidence.leaf == DefaultLeaf::Sequence
                        && callback == Callback::Fold
                    {
                        // An empty default runs no callback.
                    } else if source.evidence.leaf == DefaultLeaf::Sequence
                        && selects
                    {
                        if let Some(output) = self.insert_filtered_output(
                            call,
                            original,
                            selection(0),
                            &invocation,
                            program,
                            meter,
                        )? {
                            meter.edges(1)?;
                            filtered.push(output);
                        } else {
                            ready = false;
                        }
                    } else {
                        ready = false;
                    }
                }
                ValueSource::NativeOutput(index) => {
                    let prior = self.outputs.get(index).ok_or_else(invalid)?;
                    let Some(input_extent) = prior.kind.selection() else {
                        return Err(invalid());
                    };
                    let producer =
                        self.calls.get(prior.call).ok_or_else(invalid)?;
                    if !sequence {
                        ready = false;
                        continue;
                    }
                    if !typework::types_equal(
                        producer.shape.result(),
                        shape.parameters().get(input).ok_or_else(invalid)?,
                        meter,
                    )? {
                        return Err(invalid());
                    }
                    ready &= producer.complete;
                    let output = if callback == Callback::Map {
                        let output = self.create_mapped_output(
                            call,
                            original,
                            MapLayout::SequenceSelection(input_extent),
                            &invocation,
                            program,
                            meter,
                        )?;
                        if let Some(output) = output {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {
                            ready = false;
                        }
                        output
                    } else {
                        if selects {
                            if let Some(output) = self.insert_filtered_output(
                                call,
                                original,
                                selection(input_extent),
                                &invocation,
                                program,
                                meter,
                            )? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {
                                ready = false;
                            }
                        }
                        None
                    };
                    if input_extent == 0 {
                        continue;
                    }
                    if primitive {
                        meter.edges(1)?;
                        inputs
                            .push((output.map(|output| (output, None)), None));
                    } else {
                        for index in 0..input_extent {
                            meter.work(1)?;
                            let position = usize::try_from(index)
                                .map_err(|_| meter.refuse(RunBound::Work))?;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            let projected = self.source_work(
                                program,
                                references,
                                SourceWork::Emit {
                                    source: original,
                                    fields: alloc::vec![position],
                                    goal: 0,
                                },
                                meter,
                            )?;
                            ready &= projected.complete;
                            if projected.values.is_empty() {
                                ready = false;
                                continue;
                            }
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, Some(position))),
                                Some(ArgumentSource::Sources(projected.values)),
                            ));
                        }
                    }
                }
                ValueSource::DefaultPart(_) => ready = false,
                ValueSource::Data => data = true,
                _ => (),
            }
        }
        meter.nodes(2)?;
        let mut targets = Vec::new();
        let mut completed = Vec::new();
        // Data-only elements the graph does not enumerate: the callback is
        // entered once with a `Data` element, which holds no callable.
        // Filter and Sort return original (data-only) elements. A Map or
        // Then result made of its returns is data-only too, or unknown, as
        // those returns are not placed in an output.
        let elements =
            invocation.parameters().get(element).ok_or_else(invalid)?;
        // A collection of a written meaning is folded through its `Items`
        // implementation.
        if data
            && (!self.data_only(program, elements, meter)?
                || !Self::prelude_arguments(
                    program,
                    shape.parameters(),
                    meter,
                )?)
        {
            ready = false;
        } else if data {
            if selects
                || (payload
                    && self.data_only(program, shape.result(), meter)?)
            {
                meter.edges(1)?;
                completed.push(CallResult::Data);
            } else if payload {
                ready = false;
            }
            meter.nodes(1)?;
            meter.edges(2)?;
            inputs.push((
                None,
                Some(ArgumentSource::Sources(alloc::vec![ValueSource::Data])),
            ));
        }
        // Fold threads one accumulator: its initial value, then each actual
        // callback return. Both are read back through this call's own
        // result, which also holds the initial value for an empty input.
        let accumulator = if callback == Callback::Fold {
            let init = *args.first().ok_or_else(invalid)?;
            let (initial, initial_ready) =
                self.sources(program, references, query(init), meter)?;
            ready &= initial_ready;
            for source in initial {
                let output = self.insert_fold_initial(call, source, meter)?;
                meter.edges(1)?;
                completed.push(CallResult::NativeOutput(output));
            }
            let owner = self.contexts.get(context).ok_or_else(invalid)?;
            let Some(crate::mir::Terminator::Call { dest, target, .. }) =
                program
                    .bodies
                    .get(owner.body)
                    .and_then(|body| body.blocks.get(site.0))
                    .map(|block| &block.terminator)
            else {
                return Err(invalid());
            };
            // A primitive scalar accumulator carries no callable
            // provenance, so its place needs no source.
            let accumulator =
                invocation.parameters().first().ok_or_else(invalid)?;
            let scalar = primitive_type(accumulator, &self.prelude)
                || self.data_only(program, accumulator, meter)?;
            meter.nodes(1)?;
            Some((!scalar).then(|| {
                ArgumentSource::Operand(OperandUse {
                    default: None,
                    context,
                    block: *target,
                    before: 0,
                    operand: crate::mir::Operand::Local(*dest),
                    fields: Vec::new(),
                })
            }))
        } else {
            None
        };
        for source in passthrough {
            let output =
                self.insert_native_output(call, source, program, meter)?;
            meter.edges(1)?;
            completed.push(CallResult::NativeOutput(output));
        }
        // The merge compares keys only when some input holds two elements;
        // an unknown extent has already left the call incomplete.
        let compares = data
            || filtered.is_empty()
            || filtered.iter().any(|output| {
                self.outputs
                    .get(*output)
                    .and_then(|output| output.kind.selection())
                    .is_none_or(|extent| extent > 1)
            });
        for output in filtered {
            meter.edges(1)?;
            completed.push(CallResult::NativeOutput(output));
        }
        for output in mapped {
            meter.edges(1)?;
            completed.push(CallResult::MappedOutput(output));
        }
        let mut keys = Vec::new();
        for (output, input) in inputs {
            meter.nodes(1)?;
            meter.edges(functions.len())?;
            meter.work(
                u64::try_from(functions.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let mut supplied = Vec::with_capacity(2);
            if let Some(accumulator) = &accumulator {
                meter.edges(1)?;
                supplied.push(
                    accumulator
                        .as_ref()
                        .map(|source| source.copied(meter))
                        .transpose()?,
                );
            }
            supplied.push(input);
            let (entered, callback_results, complete) = self.apply_sources(
                program,
                references,
                context,
                Application {
                    shape: &invocation,
                    supplied: &supplied,
                },
                functions.clone(),
                meter,
            )?;
            if let Some((output, index)) = output {
                self.mapped_results(output, index, &callback_results, meter)?;
            }
            if matches!(callback, Callback::Then | Callback::Fold) {
                meter.edges(callback_results.len())?;
                meter.work(
                    u64::try_from(callback_results.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                completed.extend(callback_results);
            } else if callback == Callback::Sort {
                meter.edges(callback_results.len())?;
                keys.extend(callback_results);
            }
            // Filter's selection provenance remains distinct from callback returns.
            ready &= complete && functions_ready && !functions.is_empty();
            meter.edges(entered.len())?;
            meter.work(
                u64::try_from(entered.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            targets.extend(entered);
        }
        if callback == Callback::Sort
            && compares
            && !primitive_type(invocation.result(), &self.prelude)
        {
            let (entered, complete) = self.sort_comparisons(
                program,
                references,
                &invocation,
                keys,
                meter,
            )?;
            ready &= complete;
            meter.edges(entered.len())?;
            targets.extend(entered);
        }
        Ok((targets, completed, ready))
    }
}
