//! The elements each kind of collection source yields to a native callback
//! (a value, an aggregate, a mapped output, a default leaf, a selection
//! output), and the shared steps that select, map or emit an element.
use super::super::super::machine;
use super::super::defaults::DefaultSource;
use super::super::native_outputs::MapLayout;
use super::super::source_run::SourceWork;
use super::super::{
    invalid, AggregateKind, ArgumentSource, Context, OperandUse, Trace,
    ValueSource,
};
use super::CallbackApplication;
use crate::hir;
use crate::meter::{RunBound, RunError, RunMeter};
use crate::value::structural::DefaultLeaf;
use crate::value::{typework, Value};
use crate::vm::natives::Callback;
use alloc::rc::Rc;
use alloc::vec::Vec;

impl CallbackApplication<'_, '_> {
    /// Enter the callback once for a collection of primitive elements,
    /// filling the mapped output `output` as a whole.
    fn primitive_input(
        &mut self,
        output: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.edges(1)?;
        self.inputs
            .push((output.map(|output| (output, None)), None));
        Ok(())
    }

    /// Check that `produced`, a prior call's result, is the type of this
    /// call's collection parameter.
    fn check_input_type(
        &self,
        produced: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        if !typework::types_equal(
            produced,
            self.at
                .shape
                .parameters()
                .get(self.input())
                .ok_or_else(invalid)?,
            meter,
        )? {
            return Err(invalid());
        }
        Ok(())
    }
}

/// The map layout of an actual collection: a sequence of its length, or a
/// record of constructor 0.
fn value_layout(
    value: &Value,
    meter: &RunMeter,
) -> Result<Option<MapLayout>, RunError> {
    let layout = match value {
        Value::Seq(items) => Some(MapLayout::Sequence(
            u64::try_from(items.len())
                .map_err(|_| meter.refuse(RunBound::Edges))?,
        )),
        Value::Record(record) if record.constructor == 0 => {
            Some(MapLayout::Record {
                meaning: record.meaning,
                constructor: record.constructor,
            })
        }
        _ => None,
    };
    Ok(layout)
}

/// The map layout of a constructed collection: a sequence of its known
/// length, or a record.
fn aggregate_layout(
    value: &crate::mir::Rvalue,
    meanings: &[hir::Type],
    meter: &RunMeter,
) -> Result<Option<MapLayout>, RunError> {
    use crate::mir::Rvalue;
    let layout = match value {
        Rvalue::Array(parts) => Some(MapLayout::Sequence(
            u64::try_from(parts.len())
                .map_err(|_| meter.refuse(RunBound::Edges))?,
        )),
        Rvalue::Repeat { length, .. } => {
            machine::repeat_length(length, meanings, meter)?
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
    Ok(layout)
}

impl<'a> Trace<'a> {
    /// Classify one collection source by its kind into the call's inputs,
    /// passthrough, mapped and filtered outputs.
    pub(super) fn collect_source(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let source = self.native_base(original, meter)?;
        meter.work(1)?;
        match source {
            ValueSource::Value(value) => {
                self.value_elements(app, original, value, program, meter)
            }
            ValueSource::Aggregate {
                kind,
                context: creator,
                block,
                statement,
            } => self.aggregate_elements(
                app,
                original,
                (kind, creator, block, statement),
                program,
                meter,
            ),
            ValueSource::MappedOutput(index) => {
                self.mapped_elements(app, original, index, program, meter)
            }
            ValueSource::DefaultLeaf(source) => self
                .default_leaf_elements(app, original, source, program, meter),
            ValueSource::NativeOutput(index) => {
                self.selection_elements(app, original, index, program, meter)
            }
            ValueSource::DefaultPart(_) => {
                app.ready = false;
                Ok(())
            }
            ValueSource::Data => {
                app.data = true;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// An actual collection value: a sequence's items, or a record's
    /// payload.
    fn value_elements(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        value: &'a Value,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let items: &[Value] = match value {
            Value::Seq(items) if app.sequence() => items,
            Value::Record(record)
                if app.payload() && record.constructor == 0 =>
            {
                record.fields.get(..1).ok_or_else(invalid)?
            }
            Value::Record(record)
                if app.payload() && record.constructor != 0 =>
            {
                meter.edges(1)?;
                app.passthrough.push(original);
                &[]
            }
            _ => &[],
        };
        if app.selects() {
            if let Value::Seq(items) = value {
                let extent = u64::try_from(items.len())
                    .map_err(|_| meter.refuse(RunBound::Edges))?;
                self.select_collection(app, original, extent, program, meter)?;
            } else {
                app.ready = false;
            }
        }
        let output = if app.callback == Callback::Map {
            let layout = value_layout(value, meter)?;
            if let Some(layout) = layout {
                self.map_collection(app, original, layout, program, meter)?
            } else {
                None
            }
        } else {
            None
        };
        if app.primitive {
            if !items.is_empty() {
                app.primitive_input(output, meter)?;
            }
        } else {
            for (index, item) in items.iter().enumerate() {
                meter.work(1)?;
                meter.nodes(1)?;
                meter.edges(2)?;
                app.inputs.push((
                    output.map(|output| (output, Some(index))),
                    Some(ArgumentSource::Sources(alloc::vec![
                        ValueSource::Value(item)
                    ])),
                ));
            }
        }
        Ok(())
    }

    /// A collection constructed at a statement: its operands are the
    /// elements.
    fn aggregate_elements(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        aggregate: (AggregateKind, usize, usize, usize),
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        use crate::mir::Rvalue;
        let (_, creator, block, statement) = aggregate;
        let (value, owner) = self.constructed_rvalue(aggregate, program)?;
        let (mut operands, known) =
            machine::aggregate_operands(value, &owner.meanings.0, meter)?;
        match value {
            Rvalue::Array(_) | Rvalue::Repeat { .. } if app.sequence() => {}
            Rvalue::Construct { constructor: 0, .. }
            | Rvalue::Wrap { constructor: 0, .. }
                if app.payload() =>
            {
                operands = operands.get(..1).ok_or_else(invalid)?;
            }
            Rvalue::Construct { constructor, .. }
            | Rvalue::Wrap { constructor, .. }
                if app.payload() && *constructor != 0 =>
            {
                meter.edges(1)?;
                app.passthrough.push(original);
                return Ok(());
            }
            _ => return Ok(()),
        }
        app.ready &= known;
        if !known {
            return Ok(());
        }
        let repeated = matches!(value, Rvalue::Repeat { .. });
        let layout = aggregate_layout(value, &owner.meanings.0, meter)?;
        if app.selects() {
            if let Some(MapLayout::Sequence(extent)) = layout {
                self.select_collection(app, original, extent, program, meter)?;
            } else {
                app.ready = false;
            }
        }
        let output = if app.callback == Callback::Map {
            if let Some(layout) = layout {
                self.map_collection(app, original, layout, program, meter)?
            } else {
                app.ready = false;
                None
            }
        } else {
            None
        };
        if app.primitive {
            if !operands.is_empty() {
                app.primitive_input(output, meter)?;
            }
        } else {
            for (index, operand) in operands.iter().enumerate() {
                meter.work(1)?;
                meter.nodes(1)?;
                meter.edges(1)?;
                app.inputs.push((
                    output.map(|output| (output, (!repeated).then_some(index))),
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
        Ok(())
    }

    /// The constructed value an aggregate source names (its kind, creating
    /// context, block and statement), with the context that built it.
    fn constructed_rvalue(
        &self,
        (kind, creator, block, statement): (AggregateKind, usize, usize, usize),
        program: &'a crate::mir::Program,
    ) -> Result<(&'a crate::mir::Rvalue, &Context<'a>), RunError> {
        use crate::mir::Statement;
        let owner = self.contexts.get(creator).ok_or_else(invalid)?;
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
        Ok((value, owner))
    }

    /// A prior Map's output: its elements are read by position.
    fn mapped_elements(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        index: usize,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let prior = self.mapped_outputs.get(index).ok_or_else(invalid)?;
        let previous = self.calls.get(prior.call).ok_or_else(invalid)?;
        app.check_input_type(previous.shape.result(), meter)?;
        app.ready &= previous.complete;
        let layout = prior.layout;
        let count = match layout {
            MapLayout::Sequence(count)
            | MapLayout::SequenceSelection(count)
                if app.sequence() =>
            {
                count
            }
            MapLayout::Record { constructor: 0, .. } if app.payload() => 1,
            _ => {
                app.ready = false;
                return Ok(());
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
        if app.selects() {
            self.select_collection(app, original, count, program, meter)?;
        }
        let output = if app.callback == Callback::Map {
            self.map_collection(app, original, layout, program, meter)?
        } else {
            None
        };
        if count == 0 {
            return Ok(());
        }
        if app.primitive {
            app.primitive_input(output, meter)?;
        } else {
            if positions.is_empty() {
                app.ready = false;
            }
            for position in positions {
                let field = position.unwrap_or(0);
                self.emitted_element(
                    app,
                    original,
                    field,
                    output.map(|output| (output, position)),
                    program,
                    meter,
                )?;
            }
        }
        Ok(())
    }

    /// A default leaf: a record without payload passes through; an empty
    /// sequence maps, folds or selects to nothing.
    fn default_leaf_elements(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        source: DefaultSource,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let (producer_type, producer_ready) =
            self.default_leaf_schema(source, meter)?;
        app.ready &= producer_ready;
        let current_input = app
            .at
            .shape
            .parameters()
            .get(app.input())
            .ok_or_else(invalid)?;
        let original_input = if let ValueSource::NativeOutput(index) = original
        {
            let prior = self.outputs.get(index).ok_or_else(invalid)?;
            let owner = self.calls.get(prior.call).ok_or_else(invalid)?;
            app.ready &= owner.complete;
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
        if !typework::types_equal(producer_type, original_input, meter)? {
            return Err(invalid());
        }
        if matches!(source.evidence.leaf,
            DefaultLeaf::Record {constructor, ..} if constructor != 0)
            && app.payload()
        {
            meter.edges(1)?;
            app.passthrough.push(original);
        } else if source.evidence.leaf == DefaultLeaf::Sequence
            && app.callback == Callback::Map
        {
            self.map_collection(
                app,
                original,
                MapLayout::Sequence(0),
                program,
                meter,
            )?;
        } else if source.evidence.leaf == DefaultLeaf::Sequence
            && app.callback == Callback::Fold
        {
            // An empty default runs no callback.
        } else if source.evidence.leaf == DefaultLeaf::Sequence && app.selects()
        {
            self.select_collection(app, original, 0, program, meter)?;
        } else {
            app.ready = false;
        }
        Ok(())
    }

    /// A prior Filter's or Sort's output: its elements are read by
    /// position.
    fn selection_elements(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        index: usize,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let prior = self.outputs.get(index).ok_or_else(invalid)?;
        let Some(input_extent) = prior.kind.selection() else {
            return Err(invalid());
        };
        let producer = self.calls.get(prior.call).ok_or_else(invalid)?;
        if !app.sequence() {
            app.ready = false;
            return Ok(());
        }
        app.check_input_type(producer.shape.result(), meter)?;
        app.ready &= producer.complete;
        let output = if app.callback == Callback::Map {
            self.map_collection(
                app,
                original,
                MapLayout::SequenceSelection(input_extent),
                program,
                meter,
            )?
        } else {
            if app.selects() {
                self.select_collection(
                    app,
                    original,
                    input_extent,
                    program,
                    meter,
                )?;
            }
            None
        };
        if input_extent == 0 {
            return Ok(());
        }
        if app.primitive {
            app.primitive_input(output, meter)?;
        } else {
            for index in 0..input_extent {
                meter.work(1)?;
                let position = usize::try_from(index)
                    .map_err(|_| meter.refuse(RunBound::Work))?;
                self.emitted_element(
                    app,
                    original,
                    position,
                    output.map(|output| (output, Some(position))),
                    program,
                    meter,
                )?;
            }
        }
        Ok(())
    }

    /// Insert the filtered or sorted output of one collection of `extent`
    /// elements, or leave the call incomplete.
    fn select_collection(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        extent: u64,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        if let Some(output) = self.insert_filtered_output(
            app.call,
            original,
            app.selection(extent),
            &app.invocation,
            program,
            meter,
        )? {
            meter.edges(1)?;
            app.filtered.push(output);
        } else {
            app.ready = false;
        }
        Ok(())
    }

    /// Create the mapped output of one collection, or leave the call
    /// incomplete.
    fn map_collection(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        layout: MapLayout,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let output = self.create_mapped_output(
            app.call,
            original,
            layout,
            &app.invocation,
            program,
            meter,
        )?;
        if let Some(output) = output {
            meter.edges(1)?;
            app.mapped.push(output);
        } else {
            app.ready = false;
        }
        Ok(output)
    }

    /// Enter the callback with the element of `original` at `field`,
    /// filling `slot` of a mapped output; an element with no source
    /// leaves the call incomplete.
    fn emitted_element(
        &mut self,
        app: &mut CallbackApplication<'_, 'a>,
        original: ValueSource<'a>,
        field: usize,
        slot: Option<(usize, Option<usize>)>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.nodes(1)?;
        meter.edges(1)?;
        let projected = self.source_work(
            program,
            app.references,
            SourceWork::Emit {
                source: original,
                fields: alloc::vec![field],
                goal: 0,
            },
            meter,
        )?;
        app.ready &= projected.complete;
        if projected.values.is_empty() {
            app.ready = false;
            return Ok(());
        }
        meter.edges(1)?;
        app.inputs
            .push((slot, Some(ArgumentSource::Sources(projected.values))));
        Ok(())
    }
}
