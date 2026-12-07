//! Callable parts of a type: retaining the callables that flow inside the
//! trace, those a context returns or an argument carries. Callables that come
//! from outside the trace (the input, replies, stored values) are retained by
//! `roots.rs`.
use super::super::machine;
use super::apply::CallSite;
use super::callbacks::collection_parameter;
use super::defaults::DefaultSource;
use super::native_outputs::{MapLayout, NativeOutput};
use super::source_run::SourceWork;
use super::{invalid, AggregateKind, Context, OperandUse, Trace, ValueSource};
use crate::hir;
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::{typework, Value};
use crate::vm::natives::Callback;
use alloc::rc::Rc;
use alloc::vec::Vec;

pub(super) enum CallableParts {
    Return(usize),
    Argument(OperandUse),
}

/// The worklist of `retain_callable_parts`: the references of the walk, the
/// parts still to follow (a part's type, its field path innermost first, and
/// the source it is read from, `None` for the root), the sources already
/// followed at a type, and whether every part followed so far is complete.
struct CallableWork<'r, 'a> {
    references: &'r [(usize, usize)],
    pending: Vec<(Forest, Vec<usize>, Option<ValueSource<'a>>)>,
    visited: Vec<(ValueSource<'a>, Forest)>,
    complete: bool,
}

impl<'a> CallableWork<'_, 'a> {
    /// Queue each part of a tuple, its field index put in front of the path.
    fn queue_tuple(
        &mut self,
        parts: &[hir::Type],
        fields: &[usize],
        anchor: Option<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for (field, ty) in parts.iter().enumerate() {
            let length = fields
                .len()
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.nodes(2)?;
            meter.edges(
                length
                    .checked_add(1)
                    .ok_or_else(|| meter.refuse(RunBound::Edges))?,
            )?;
            meter.work(
                u64::try_from(length)
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let mut path = Vec::with_capacity(length);
            path.push(field);
            path.extend_from_slice(fields);
            self.pending
                .push((typework::copy_type(ty, meter)?, path, anchor));
        }
        Ok(())
    }

    /// Record `source` as followed at type `expected`. Returns `false` when it
    /// already was.
    fn visit(
        &mut self,
        source: ValueSource<'a>,
        expected: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut known = false;
        for (prior, ty) in &self.visited {
            meter.work(1)?;
            if *prior == source
                && typework::types_equal(&ty.0[0], expected, meter)?
            {
                known = true;
                break;
            }
        }
        if known {
            return Ok(false);
        }
        meter.edges(1)?;
        self.visited
            .push((source, typework::copy_type(expected, meter)?));
        Ok(true)
    }
}

impl<'a> Trace<'a> {
    pub(super) fn retain_returned_functions(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let owner = self.contexts.get(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        let ty = machine::local_context(
            program,
            self.shapes,
            owner.body,
            0,
            &owner.meanings.0,
            meter,
        )?;
        self.retain_callable_parts(
            program,
            references,
            ty,
            &CallableParts::Return(context),
            meter,
        )
    }

    /// Retain the callable parts of each argument of a call against its
    /// parameter type. Returns whether every argument's parts are complete.
    pub(super) fn retain_argument_parts(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        site: CallSite<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let CallSite {
            context,
            site: (block, before),
            args,
            shape,
        } = site;
        let mut complete = true;
        for (operand, expected) in args.iter().zip(shape.parameters()) {
            meter.work(1)?;
            complete &= self.retain_callable_parts(
                program,
                references,
                typework::copy_type(expected, meter)?,
                &CallableParts::Argument(OperandUse {
                    default: None,
                    context,
                    block,
                    before,
                    operand: *operand,
                    fields: Vec::new(),
                }),
                meter,
            )?;
        }
        Ok(complete)
    }

    /// Retain the callables in the parts of `ty`, read from `root` (a
    /// context's return or a call's argument). Returns whether every part's
    /// sources are complete.
    pub(super) fn retain_callable_parts(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        ty: Forest,
        root: &CallableParts,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.nodes(2)?;
        meter.edges(1)?;
        let pending = alloc::vec![(ty, Vec::new(), None)];
        meter.nodes(1)?;
        let mut work = CallableWork {
            references,
            pending,
            visited: Vec::new(),
            complete: true,
        };
        while let Some((ty, fields, anchor)) = work.pending.pop() {
            meter.work(1)?;
            match &ty.0[0] {
                hir::Type::Tuple(parts) => {
                    work.queue_tuple(parts, &fields, anchor, meter)?;
                }
                expected => {
                    let (sources, ready) = self.part_sources(
                        root, anchor, &fields, program, &work, meter,
                    )?;
                    work.complete &= ready;
                    for source in sources {
                        self.retain_part_source(
                            &mut work, source, expected, program, meter,
                        )?;
                    }
                }
            }
        }
        Ok(work.complete)
    }

    /// The sources of a part: the values its anchor emits at the part's
    /// field path, or, with no anchor, the root's sources at that path.
    /// Returns them with whether they are complete.
    fn part_sources(
        &mut self,
        root: &CallableParts,
        anchor: Option<ValueSource<'a>>,
        fields: &[usize],
        program: &'a crate::mir::Program,
        work: &CallableWork<'_, 'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        if let Some(source) = anchor {
            meter.edges(fields.len())?;
            meter.work(
                u64::try_from(fields.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let result = self.source_work(
                program,
                work.references,
                SourceWork::Emit {
                    source,
                    fields: fields.to_vec(),
                    goal: 0,
                },
                meter,
            )?;
            Ok((result.values, result.complete))
        } else {
            match root {
                CallableParts::Return(context) => self.return_fields(
                    program,
                    work.references,
                    *context,
                    fields,
                    meter,
                ),
                CallableParts::Argument(query) => {
                    SourceWork::reserve(fields.len(), meter)?;
                    self.sources(
                        program,
                        work.references,
                        OperandUse {
                            default: None,
                            context: query.context,
                            block: query.block,
                            before: query.before,
                            operand: query.operand,
                            fields: fields.to_vec(),
                        },
                        meter,
                    )
                }
            }
        }
    }

    /// Follow one source of a part of type `expected`, by the source's
    /// family, in this order: data, outcome, default part, default leaf,
    /// mapped output, native output, function, aggregate, stored value.
    fn retain_part_source(
        &mut self,
        work: &mut CallableWork<'_, 'a>,
        source: ValueSource<'a>,
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(1)?;
        // `Data` holds no callable; at a part that is not
        // data-only the graph cannot follow it.
        if source == ValueSource::Data {
            work.complete &= self.data_only(program, expected, meter)?;
            return Ok(());
        }
        if !work.visit(source, expected, meter)? {
            return Ok(());
        }
        if let ValueSource::Outcome {
            context,
            block,
            statement,
            ..
        } = source
        {
            return self.outcome_part(
                work,
                (context, block, statement),
                expected,
                program,
                meter,
            );
        }
        if let ValueSource::DefaultPart(index) = source {
            if !self.queue_default_part(work, index, expected, meter)? {
                return Ok(());
            }
        }
        if let ValueSource::DefaultLeaf(source) = source {
            let (producer_type, ready) =
                self.default_leaf_schema(source, meter)?;
            check_part_type(producer_type, expected, meter)?;
            work.complete &= ready;
            return Ok(());
        }
        if let ValueSource::MappedOutput(index) = source {
            return self
                .mapped_part(work, source, index, expected, program, meter);
        }
        let native = if let ValueSource::NativeOutput(index) = source {
            Some(self.native_part(work, index, expected, meter)?)
        } else {
            None
        };
        if let Some(output) = native {
            if self
                .selected_part(work, source, output, expected, program, meter)?
            {
                return Ok(());
            }
        }
        let source = native.map_or(source, |output| output.source);
        if let (Some(native), ValueSource::DefaultLeaf(source)) =
            (native, source)
        {
            return self.native_leaf_part(
                work, native, source, expected, program, meter,
            );
        }
        if matches!(expected, hir::Type::Function { .. }) {
            self.function_part(source, expected, program, meter)?;
        } else if let ValueSource::Aggregate {
            kind,
            context: creator,
            block,
            statement,
        } = source
        {
            self.aggregate_part(
                work,
                native,
                (kind, creator, block, statement),
                expected,
                program,
                meter,
            )?;
        } else if let ValueSource::Value(value) = source {
            self.retain_stored_roots(value, expected, meter)?;
        }
        Ok(())
    }

    /// Queue the sources of the operand an outcome's statement assigns,
    /// typed by the outcome's value type.
    fn outcome_part(
        &mut self,
        work: &mut CallableWork<'_, 'a>,
        (context, block, statement): (usize, usize, usize),
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let schema =
            self.outcome_schema(context, block, statement, program, meter)?;
        check_part_type(&schema.0[1], expected, meter)?;
        let parent = &self.contexts[context];
        let Some(crate::mir::Statement::Assign(
            _,
            crate::mir::Rvalue::Use(operand),
        )) = program.bodies[parent.body].blocks[block]
            .statements
            .get(statement)
        else {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        };
        let (sources, ready) = self.sources(
            program,
            work.references,
            OperandUse {
                default: None,
                context,
                block,
                before: statement,
                operand: *operand,
                fields: Vec::new(),
            },
            meter,
        )?;
        work.complete &= ready;
        for original in sources {
            meter.nodes(1)?;
            work.pending.push((
                typework::copy_type(&schema.0[0], meter)?,
                Vec::new(),
                Some(original),
            ));
        }
        Ok(())
    }

    /// Queue a default part's children and values. Returns whether the part
    /// holds a function, which the function step then enters.
    fn queue_default_part(
        &self,
        work: &mut CallableWork<'_, 'a>,
        index: usize,
        expected: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let part = self.defaults.get(index).ok_or_else(invalid)?;
        check_part_type(&part.schema.0[0], expected, meter)?;
        work.complete &= part.complete
            && part.source_complete
            && self.calls[part.call].complete;
        for child in part.children.iter().filter(|_| {
            !matches!(
                part.kind,
                crate::admit::machine::DefaultPartKind::Array(0)
            )
        }) {
            meter.nodes(1)?;
            work.pending.push((
                typework::copy_type(&self.defaults[*child].schema.0[0], meter)?,
                Vec::new(),
                Some(ValueSource::DefaultPart(*child)),
            ));
        }
        for value in &part.values {
            meter.nodes(1)?;
            work.pending.push((
                typework::copy_type(expected, meter)?,
                Vec::new(),
                Some(*value),
            ));
        }
        Ok(part.function.is_some())
    }

    /// Queue the elements of a Map output, typed by the fields the Map's
    /// callback yields.
    fn mapped_part(
        &self,
        work: &mut CallableWork<'_, 'a>,
        source: ValueSource<'a>,
        index: usize,
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let output = self.mapped_outputs.get(index).ok_or_else(invalid)?;
        let owner = self.calls.get(output.call).ok_or_else(invalid)?;
        check_part_type(owner.shape.result(), expected, meter)?;
        work.complete &= owner.complete;
        let invocation = crate::admit::machine::native_callback_shape(
            program,
            &owner.shape,
            Callback::Map,
            meter,
        )?;
        let (record, length) = match output.layout {
            MapLayout::Sequence(length)
            | MapLayout::SequenceSelection(length) => (None, length),
            MapLayout::Record {
                meaning,
                constructor,
            } => (Some((meaning, constructor)), 1),
        };
        let fields = crate::admit::machine::mapped_output_fields(
            (
                owner.shape.parameters().get(1).ok_or_else(invalid)?,
                expected,
            ),
            &invocation,
            record,
            length,
            &self.prelude,
            &program.tables.borrow(),
            meter,
        )?;
        let Some(fields) = fields else {
            work.complete = false;
            return Ok(());
        };
        if length == 0 {
            return Ok(());
        }
        if output.elements.is_empty() {
            work.complete = false;
        }
        for element in &output.elements {
            meter.work(1)?;
            meter.nodes(2)?;
            meter.edges(2)?;
            work.pending.push((
                typework::copy_type(&fields.0[0], meter)?,
                alloc::vec![element.index.unwrap_or(0)],
                Some(source),
            ));
        }
        Ok(())
    }

    /// The native output at `index`, its call's result checked against the
    /// part's type.
    fn native_part(
        &self,
        work: &mut CallableWork<'_, 'a>,
        index: usize,
        expected: &hir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<NativeOutput<'a>, RunError> {
        meter.work(1)?;
        let output = *self.outputs.get(index).ok_or_else(invalid)?;
        let owner = self.calls.get(output.call).ok_or_else(invalid)?;
        check_part_type(owner.shape.result(), expected, meter)?;
        work.complete &= owner.complete;
        Ok(output)
    }

    /// Queue the element a Filter or Sort output selects from its input.
    /// Returns `false` when the output is not a Filter or Sort selection; the
    /// dispatch then goes on to the native's source.
    fn selected_part(
        &self,
        work: &mut CallableWork<'_, 'a>,
        source: ValueSource<'a>,
        output: NativeOutput<'a>,
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(input_extent) = output.kind.selection() else {
            return Ok(false);
        };
        let selector = output.kind.selector();
        let owner = self.calls.get(output.call).ok_or_else(invalid)?;
        let invocation = crate::admit::machine::native_callback_shape(
            program,
            &owner.shape,
            selector,
            meter,
        )?;
        let fields = crate::admit::machine::filtered_output_element(
            (
                owner
                    .shape
                    .parameters()
                    .get(collection_parameter(selector))
                    .ok_or_else(invalid)?,
                expected,
            ),
            &invocation,
            selector,
            input_extent,
            &self.prelude,
            &program.tables.borrow(),
            meter,
        )?;
        let Some(fields) = fields else {
            work.complete = false;
            return Ok(true);
        };
        if input_extent != 0 {
            meter.nodes(1)?;
            meter.edges(2)?;
            work.pending.push((fields, alloc::vec![0], Some(source)));
        }
        Ok(true)
    }

    /// Check a default leaf a native output passes on: its producer against
    /// the native's input, and the record leaf it reads at the part's type.
    fn native_leaf_part(
        &self,
        work: &mut CallableWork<'_, 'a>,
        native: NativeOutput<'a>,
        source: DefaultSource,
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let (producer_type, producer_ready) =
            self.default_leaf_schema(source, meter)?;
        let first = self.calls.get(native.origin).ok_or_else(invalid)?;
        let input = first.shape.parameters().get(1).ok_or_else(invalid)?;
        check_part_type(producer_type, input, meter)?;
        work.complete &= producer_ready;
        crate::admit::machine::native_record_output_leaf(
            source.evidence.leaf,
            input,
            expected,
            &program.tables.borrow(),
            meter,
        )?;
        Ok(())
    }

    /// Enter the view of a function-typed part as a context.
    fn function_part(
        &mut self,
        source: ValueSource<'a>,
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let shape =
            crate::admit::machine::callable_expectation(expected, meter)?;
        let view = self.prepare_view(source, program, &shape, meter)?;
        let body = self.view_body(&view, program)?;
        meter.nodes(1)?;
        meter.edges(view.arguments.len())?;
        let mut arguments = Vec::new();
        for argument in &view.arguments {
            meter.work(1)?;
            arguments.push(
                argument
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?,
            );
        }
        meter.edges(1)?;
        let meanings = Rc::clone(&view.meanings);
        let view = self.insert_view(view, meter)?;
        self.insert(
            body,
            meanings,
            Some(ValueSource::View(view)),
            arguments,
            meter,
        )?;
        Ok(())
    }

    /// Queue each member of an aggregate at its field type; a pack's members
    /// must link to the packed payload.
    fn aggregate_part(
        &mut self,
        work: &mut CallableWork<'_, 'a>,
        native: Option<NativeOutput<'a>>,
        (kind, creator, block, statement): (AggregateKind, usize, usize, usize),
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let parent = self.contexts.get(creator).ok_or_else(invalid)?;
        let value = program
            .bodies
            .get(parent.body)
            .and_then(|body| body.blocks.get(block))
            .and_then(|block| block.statements.get(statement));
        if !matches!(value, Some(crate::mir::Statement::Assign(_, value)) if AggregateKind::of(value) == Some(kind))
        {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        }
        let (mut fields, operands, ready, identity_layer) = self
            .aggregate_fields(
                native,
                parent,
                (block, statement),
                expected,
                program,
                meter,
            )?;
        work.complete &= ready;
        if fields.0.len() != operands.len() {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        }
        for field in (0..fields.0.len()).rev() {
            meter.nodes(1)?;
            meter.edges(1)?;
            let ty = Forest(alloc::vec![fields
                .0
                .pop()
                .expect("actual aggregate member")]);
            let (members, ready) = self.sources(
                program,
                work.references,
                OperandUse {
                    default: None,
                    context: creator,
                    block,
                    before: statement,
                    operand: operands[field],
                    fields: Vec::new(),
                },
                meter,
            )?;
            work.complete &= ready;
            for member in members {
                if kind == AggregateKind::Pack {
                    let valid = self.packed_payload_link(
                        program,
                        &ty.0[0],
                        member,
                        identity_layer,
                        meter,
                    )?;
                    if !valid {
                        return Err(RunError::InvalidInputReference {
                            at: Locator::default(),
                        });
                    }
                }
                meter.nodes(1)?;
                meter.edges(1)?;
                work.pending.push((
                    typework::copy_type(&ty.0[0], meter)?,
                    Vec::new(),
                    Some(member),
                ));
            }
        }
        Ok(())
    }

    /// The member types and operands of an aggregate, whether they are
    /// ready, and the identity-layer flag `packed_payload_link` reads: from
    /// the record output of the native that passes the aggregate on, else
    /// from the aggregate's schema.
    fn aggregate_fields(
        &self,
        native: Option<NativeOutput<'a>>,
        parent: &Context<'a>,
        (block, statement): (usize, usize),
        expected: &hir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(Forest, &'a [crate::mir::Operand], bool, bool), RunError> {
        if let Some(output) = native {
            let input = self
                .calls
                .get(output.origin)
                .and_then(|call| call.shape.parameters().get(1))
                .ok_or_else(invalid)?;
            let (fields, operands) =
                crate::admit::machine::native_record_output_fields(
                    program,
                    self.shapes,
                    (parent.body, block, statement),
                    &parent.meanings.0,
                    input,
                    expected,
                    meter,
                )?;
            Ok((fields, operands, true, false))
        } else {
            crate::admit::machine::aggregate_schema(
                program,
                self.shapes,
                (parent.body, block, statement),
                &parent.meanings.0,
                expected,
                &self.prelude,
                meter,
            )
        }
    }

    pub(super) fn packed_payload_link(
        &self,
        program: &crate::mir::Program,
        source: &hir::Type,
        payload: ValueSource<'_>,
        identity_layer: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        match payload {
            ValueSource::Aggregate {
                kind: AggregateKind::Pack,
                context,
                block,
                statement,
            } => {
                let invalid = || RunError::InvalidReference {
                    at: Locator::default(),
                };
                let parent = self.contexts.get(context).ok_or_else(invalid)?;
                let Some(crate::mir::Statement::Assign(
                    local,
                    crate::mir::Rvalue::Pack { .. },
                )) = program
                    .bodies
                    .get(parent.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(invalid());
                };
                let target = machine::local_context(
                    program,
                    self.shapes,
                    parent.body,
                    *local,
                    &parent.meanings.0,
                    meter,
                )?;
                typework::types_equal(source, &target.0[0], meter)
                    .map_err(Into::into)
            }
            ValueSource::Value(Value::Packed(inner)) => {
                machine::packed_source_link(program, source, inner, meter)
            }
            _ => Ok(!identity_layer),
        }
    }
}

/// Check that the type a part's source has is the part's type.
fn check_part_type(
    found: &hir::Type,
    expected: &hir::Type,
    meter: &Rc<RunMeter>,
) -> Result<(), RunError> {
    if !typework::types_equal(found, expected, meter)? {
        return Err(RunError::InvalidInputReference {
            at: Locator::default(),
        });
    }
    Ok(())
}
