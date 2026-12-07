//! Outputs of collection natives: filtered, sorted, mapped, record and fold-
//! initial outputs, and the original input each one refers to.
use super::super::machine;
use super::callbacks::collection_parameter;
use super::defaults::DefaultSource;
use super::roots::InputRoots;
use super::{AggregateKind, CallResult, Trace, ValueSource};
use crate::hir;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::structural::DefaultLeaf;
use crate::value::{typework, Value};
use crate::vm::natives::Callback;
use alloc::rc::Rc;
use alloc::vec::Vec;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum NativeOutputKind {
    RecordPassthrough,
    FilterSequence {
        input_extent: u64,
    },
    /// Sort returns a permutation: any position holds any original element.
    SortSequence {
        input_extent: u64,
    },
    /// Fold's initial accumulator, returned unchanged when no callback runs
    /// and threaded into the first callback entry.
    FoldInitial,
}
impl NativeOutputKind {
    /// The original input extent of a sequence of whole original elements.
    pub(super) const fn selection(self) -> Option<u64> {
        match self {
            Self::FilterSequence { input_extent }
            | Self::SortSequence { input_extent } => Some(input_extent),
            _ => None,
        }
    }
    /// The callback whose invocation owns a selection's element schema.
    pub(super) const fn selector(self) -> Callback {
        match self {
            Self::SortSequence { .. } => Callback::Sort,
            _ => Callback::Filter,
        }
    }
}

/// The native call owns its result schema and relation to the original input.
#[derive(Clone, Copy)]
pub(super) struct NativeOutput<'a> {
    pub(super) call: usize,
    pub(super) origin: usize,
    pub(super) source: ValueSource<'a>,
    pub(super) kind: NativeOutputKind,
}

// A Map result owns a physical layout, not the body it calls for each item.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum MapLayout {
    Sequence(u64),
    SequenceSelection(u64),
    Record { meaning: usize, constructor: usize },
}
pub(super) struct MappedElement {
    // None shares the same invocation over every position of a repeated input.
    pub(super) index: Option<usize>,
    pub(super) results: Vec<CallResult>,
}
pub(super) struct MappedOutput<'a> {
    pub(super) call: usize,
    pub(super) source: ValueSource<'a>,
    pub(super) layout: MapLayout,
    pub(super) elements: Vec<MappedElement>,
}

impl<'a> Trace<'a> {
    pub(super) fn mapped_facts(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let mut count = self.mapped_outputs.len();
        for output in &self.mapped_outputs {
            meter.work(1)?;
            count = count
                .checked_add(output.elements.len())
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            for element in &output.elements {
                meter.work(1)?;
                count = count
                    .checked_add(element.results.len())
                    .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            }
        }
        Ok(count)
    }

    /// Check an original map input source against the native's input type
    /// and `layout`; false when its readiness is not yet known.
    fn mapped_input_ready(
        &self,
        source: ValueSource<'a>,
        layout: MapLayout,
        input: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        match source {
            ValueSource::Value(value) => {
                let mut roots = InputRoots::collect(
                    value,
                    input,
                    &program.tables.borrow(),
                    &self.prelude,
                    meter,
                )?;
                roots.closure_parts(
                    program,
                    self.shapes,
                    &self.prelude,
                    meter,
                )?;
            }
            ValueSource::Aggregate {
                context,
                block,
                statement,
                ..
            } => {
                let creator = self.contexts.get(context).ok_or_else(invalid)?;
                let (_, _, ready, _) = machine::aggregate_schema(
                    program,
                    self.shapes,
                    (creator.body, block, statement),
                    &creator.meanings.0,
                    input,
                    &self.prelude,
                    meter,
                )?;
                if !ready {
                    return Ok(false);
                }
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, producer_ready) =
                    self.default_leaf_schema(source, meter)?;
                if source.evidence.leaf != DefaultLeaf::Sequence
                    || layout != MapLayout::Sequence(0)
                    || !typework::types_equal(producer_type, input, meter)?
                {
                    return Err(invalid());
                }
                if !producer_ready {
                    return Ok(false);
                }
            }
            ValueSource::NativeOutput(index) => {
                let prior = self.outputs.get(index).ok_or_else(invalid)?;
                let Some(input_extent) = prior.kind.selection() else {
                    return Ok(false);
                };
                let producer =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if layout != MapLayout::SequenceSelection(input_extent)
                    || !typework::types_equal(
                        producer.shape.result(),
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            ValueSource::MappedOutput(index) => {
                let prior =
                    self.mapped_outputs.get(index).ok_or_else(invalid)?;
                let previous =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if prior.layout != layout
                    || !typework::types_equal(
                        previous.shape.result(),
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    pub(super) fn create_mapped_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        layout: MapLayout,
        invocation: &crate::vm::shape::InvocationShape,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {
            self.native_base(source, meter)?
        } else {
            source
        };
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let owner = self.calls.get(call).ok_or_else(invalid)?;
        let input = owner.shape.parameters().get(1).ok_or_else(invalid)?;
        if !self.mapped_input_ready(source, layout, input, program, meter)? {
            return Ok(None);
        }
        if matches!(layout, MapLayout::SequenceSelection(_)) {
            meter.work(1)?;
            if !matches!(owner.shape.result(), hir::Type::Meaning {index, arguments}
                if [self.prelude.vec, self.prelude.deque].contains(&Some(*index)) && arguments.len() == 1)
            {
                return Err(invalid());
            }
        }
        let (record, length) = match layout {
            MapLayout::Sequence(length)
            | MapLayout::SequenceSelection(length) => (None, length),
            MapLayout::Record {
                meaning,
                constructor,
            } => (Some((meaning, constructor)), 1),
        };
        let fields = machine::mapped_output_fields(
            (input, owner.shape.result()),
            invocation,
            record,
            length,
            &self.prelude,
            &program.tables.borrow(),
            meter,
        )?;
        if fields.is_none() {
            return Ok(None);
        }
        self.mapped_output(call, source, layout, meter).map(Some)
    }

    fn mapped_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        layout: MapLayout,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        for (index, prior) in self.mapped_outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call && prior.source == source {
                if prior.layout != layout {
                    return Err(RunError::InvalidInputReference {
                        at: Locator::default(),
                    });
                }
                return Ok(index);
            }
        }
        meter.nodes(2)?;
        meter.edges(3)?;
        let index = self.mapped_outputs.len();
        self.mapped_outputs.push(MappedOutput {
            call,
            source,
            layout,
            elements: Vec::new(),
        });
        Ok(index)
    }

    pub(super) fn mapped_results(
        &mut self,
        output: usize,
        index: Option<usize>,
        results: &[CallResult],
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let output = self.mapped_outputs.get_mut(output).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        let mut selected = None;
        for (position, prior) in output.elements.iter().enumerate() {
            meter.work(1)?;
            if prior.index == index {
                selected = Some(position);
                break;
            }
        }
        let selected = if let Some(selected) = selected {
            selected
        } else {
            meter.nodes(2)?;
            meter.edges(1)?;
            output.elements.push(MappedElement {
                index,
                results: Vec::new(),
            });
            output.elements.len() - 1
        };
        let element = &mut output.elements[selected];
        for result in results {
            meter.work(1)?;
            meter.work(
                u64::try_from(element.results.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !element.results.contains(result) {
                meter.edges(1)?;
                element.results.push(*result);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn mapped_snapshot(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<MappedOutput<'a>>, RunError> {
        meter.nodes(1)?;
        meter.edges(self.mapped_outputs.len())?;
        let mut outputs = Vec::new();
        for output in &self.mapped_outputs {
            meter.work(1)?;
            meter.nodes(2)?;
            meter.edges(output.elements.len())?;
            let mut elements = Vec::new();
            for element in &output.elements {
                meter.nodes(2)?;
                meter.edges(element.results.len())?;
                meter.work(
                    u64::try_from(element.results.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                elements.push(MappedElement {
                    index: element.index,
                    results: element.results.clone(),
                });
            }
            outputs.push(MappedOutput {
                call: output.call,
                source: output.source,
                layout: output.layout,
                elements,
            });
        }
        Ok(outputs)
    }

    pub(super) fn native_base(
        &self,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<ValueSource<'a>, RunError> {
        meter.work(1)?;
        let source = if let ValueSource::NativeOutput(index) = source {
            let output = self.outputs.get(index).ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator::default(),
                }
            })?;
            if output.kind.selection().is_some() {
                return Ok(source);
            }
            if matches!(output.source, ValueSource::NativeOutput(_)) {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            output.source
        } else {
            source
        };
        if let ValueSource::DefaultPart(index) = source {
            let part = self.defaults.get(index).ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator::default(),
                }
            })?;
            let leaf = match part.kind {
                machine::DefaultPartKind::Leaf(leaf) => Some(leaf),
                machine::DefaultPartKind::Array(0) => {
                    Some(DefaultLeaf::Sequence)
                }
                _ => None,
            };
            if let Some(leaf) = leaf {
                return Ok(ValueSource::DefaultLeaf(DefaultSource {
                    call: part.call,
                    part: Some(index),
                    evidence: machine::DefaultLeafEvidence {
                        leaf,
                        selected: part
                            .selected
                            .as_ref()
                            .map(|selected| (selected.0, selected.1.row)),
                        intrinsic: part.intrinsic,
                    },
                }));
            }
        }
        Ok(source)
    }

    /// Filter and Sort outputs hold only whole original input elements.
    /// Check an original filter or sort input source against the native's
    /// input type and extent; false when its readiness is not yet known.
    fn filtered_input_ready(
        &self,
        source: ValueSource<'a>,
        input_extent: u64,
        input: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        match source {
            ValueSource::Value(value @ Value::Seq(values)) => {
                if u64::try_from(values.len())
                    .map_err(|_| meter.refuse(RunBound::Edges))?
                    != input_extent
                {
                    return Err(invalid());
                }
                let mut roots = InputRoots::collect(
                    value,
                    input,
                    &program.tables.borrow(),
                    &self.prelude,
                    meter,
                )?;
                roots.closure_parts(
                    program,
                    self.shapes,
                    &self.prelude,
                    meter,
                )?;
            }
            ValueSource::Aggregate {
                context,
                block,
                statement,
                kind: AggregateKind::Array | AggregateKind::Repeat,
            } => {
                let creator = self.contexts.get(context).ok_or_else(invalid)?;
                let (_, _, ready, _) = machine::aggregate_schema(
                    program,
                    self.shapes,
                    (creator.body, block, statement),
                    &creator.meanings.0,
                    input,
                    &self.prelude,
                    meter,
                )?;
                if !ready {
                    return Ok(false);
                }
            }
            ValueSource::NativeOutput(index) => {
                let prior = self.outputs.get(index).ok_or_else(invalid)?;
                if prior.kind.selection() != Some(input_extent) {
                    return Ok(false);
                }
                let producer =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if !typework::types_equal(
                    producer.shape.result(),
                    input,
                    meter,
                )? {
                    return Err(invalid());
                }
            }
            ValueSource::MappedOutput(index) => {
                let prior =
                    self.mapped_outputs.get(index).ok_or_else(invalid)?;
                let producer =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if !matches!(prior.layout, MapLayout::Sequence(extent) | MapLayout::SequenceSelection(extent) if extent == input_extent)
                    || !typework::types_equal(
                        producer.shape.result(),
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, _) =
                    self.default_leaf_schema(source, meter)?;
                if source.evidence.leaf != DefaultLeaf::Sequence
                    || input_extent != 0
                    || !typework::types_equal(producer_type, input, meter)?
                {
                    return Err(invalid());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    pub(super) fn insert_filtered_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        kind: NativeOutputKind,
        predicate: &crate::vm::shape::InvocationShape,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {
            self.native_base(source, meter)?
        } else {
            source
        };
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let input_extent = kind.selection().ok_or_else(invalid)?;
        let owner = self.calls.get(call).ok_or_else(invalid)?;
        let input = owner
            .shape
            .parameters()
            .get(collection_parameter(kind.selector()))
            .ok_or_else(invalid)?;
        if !self.filtered_input_ready(
            source,
            input_extent,
            input,
            program,
            meter,
        )? {
            return Ok(None);
        }
        if machine::filtered_output_element(
            (input, owner.shape.result()),
            predicate,
            kind.selector(),
            input_extent,
            &self.prelude,
            &program.tables.borrow(),
            meter,
        )?
        .is_none()
        {
            return Ok(None);
        }
        for (index, prior) in self.outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call
                && prior.source == source
                && prior.kind == kind
            {
                return Ok(Some(index));
            }
        }
        meter.nodes(1)?;
        meter.edges(4)?;
        let index = self.outputs.len();
        self.outputs.push(NativeOutput {
            call,
            origin: call,
            source,
            kind,
        });
        Ok(Some(index))
    }

    /// Check that an original record passthrough source fits both the
    /// native's input and its result.
    fn check_record_output(
        &self,
        source: ValueSource<'a>,
        input: &hir::Type,
        result: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        match source {
            ValueSource::Value(value) => {
                // Relation checking never substitutes for actual value domains.
                for expected in [input, result] {
                    let mut roots = InputRoots::collect(
                        value,
                        expected,
                        &program.tables.borrow(),
                        &self.prelude,
                        meter,
                    )?;
                    roots.closure_parts(
                        program,
                        self.shapes,
                        &self.prelude,
                        meter,
                    )?;
                }
                machine::native_record_output_value(
                    value,
                    input,
                    result,
                    &program.tables.borrow(),
                    meter,
                )?;
            }
            ValueSource::Aggregate {
                kind: AggregateKind::Record,
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or_else(invalid)?;
                let _fields = machine::native_record_output_fields(
                    program,
                    self.shapes,
                    (creator.body, block, statement),
                    &creator.meanings.0,
                    input,
                    result,
                    meter,
                )?;
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, _) =
                    self.default_leaf_schema(source, meter)?;
                if !typework::types_equal(producer_type, input, meter)? {
                    return Err(invalid());
                }
                machine::native_record_output_leaf(
                    source.evidence.leaf,
                    input,
                    result,
                    &program.tables.borrow(),
                    meter,
                )?;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
    pub(super) fn insert_native_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {
            self.native_base(source, meter)?
        } else {
            source
        };
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let current = self.calls.get(call).ok_or_else(invalid)?;
        let input = current.shape.parameters().get(1).ok_or_else(invalid)?;
        let (origin, source) = if let ValueSource::NativeOutput(index) = source
        {
            meter.work(1)?;
            let prior = self.outputs.get(index).ok_or_else(invalid)?;
            let owner = self.calls.get(prior.call).ok_or_else(invalid)?;
            if prior.kind != NativeOutputKind::RecordPassthrough {
                return Err(invalid());
            }
            if !typework::types_equal(owner.shape.result(), input, meter)? {
                return Err(invalid());
            }
            (prior.origin, prior.source)
        } else {
            (call, source)
        };
        if matches!(source, ValueSource::NativeOutput(_)) {
            return Err(invalid());
        }
        for (index, prior) in self.outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call
                && prior.origin == origin
                && prior.source == source
                && prior.kind == NativeOutputKind::RecordPassthrough
            {
                return Ok(index);
            }
        }
        let first = self.calls.get(origin).ok_or_else(invalid)?;
        let input = first.shape.parameters().get(1).ok_or_else(invalid)?;
        self.check_record_output(
            source,
            input,
            current.shape.result(),
            program,
            meter,
        )?;
        meter.nodes(1)?;
        meter.edges(4)?;
        let index = self.outputs.len();
        self.outputs.push(NativeOutput {
            call,
            origin,
            source,
            kind: NativeOutputKind::RecordPassthrough,
        });
        Ok(index)
    }

    pub(super) fn insert_fold_initial(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        for (index, prior) in self.outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call
                && prior.source == source
                && prior.kind == NativeOutputKind::FoldInitial
            {
                return Ok(index);
            }
        }
        meter.nodes(1)?;
        meter.edges(4)?;
        let index = self.outputs.len();
        self.outputs.push(NativeOutput {
            call,
            origin: call,
            source,
            kind: NativeOutputKind::FoldInitial,
        });
        Ok(index)
    }
}
