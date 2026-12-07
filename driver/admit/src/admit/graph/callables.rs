//! Callable parts of a type: retaining the callables that flow inside the
//! trace, those a context returns or an argument carries. Callables that come
//! from outside the trace (the input, replies, stored values) are retained by
//! `roots.rs`.
use super::super::machine;
use super::apply::CallSite;
use super::callbacks::collection_parameter;
use super::native_outputs::MapLayout;
use super::source_run::SourceWork;
use super::{AggregateKind, OperandUse, Trace, ValueSource};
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

    #[expect(
        clippy::too_many_lines,
        reason = "one worklist over callable parts of a type and their sources"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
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
        let mut pending = alloc::vec![(ty, Vec::new(), None)];
        meter.nodes(1)?;
        let mut visited: Vec<(ValueSource<'a>, Forest)> = Vec::new();
        let mut complete = true;
        while let Some((ty, fields, anchor)) = pending.pop() {
            meter.work(1)?;
            match &ty.0[0] {
                hir::Type::Tuple(parts) => {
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
                        path.extend_from_slice(&fields);
                        pending.push((
                            typework::copy_type(ty, meter)?,
                            path,
                            anchor,
                        ));
                    }
                }
                expected => {
                    let (sources, ready) = if let Some(source) = anchor {
                        meter.edges(fields.len())?;
                        meter.work(
                            u64::try_from(fields.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        let result = self.source_work(
                            program,
                            references,
                            SourceWork::Emit {
                                source,
                                fields: fields.clone(),
                                goal: 0,
                            },
                            meter,
                        )?;
                        (result.values, result.complete)
                    } else {
                        match root {
                            CallableParts::Return(context) => self
                                .return_fields(
                                    program, references, *context, &fields,
                                    meter,
                                )?,
                            CallableParts::Argument(query) => {
                                SourceWork::reserve(fields.len(), meter)?;
                                self.sources(
                                    program,
                                    references,
                                    OperandUse {
                                        default: None,
                                        context: query.context,
                                        block: query.block,
                                        before: query.before,
                                        operand: query.operand,
                                        fields: fields.clone(),
                                    },
                                    meter,
                                )?
                            }
                        }
                    };
                    complete &= ready;
                    for source in sources {
                        meter.work(1)?;
                        // `Data` holds no callable; at a part that is not
                        // data-only the graph cannot follow it.
                        if source == ValueSource::Data {
                            complete &=
                                self.data_only(program, expected, meter)?;
                            continue;
                        }
                        let mut known = false;
                        for (prior, ty) in &visited {
                            meter.work(1)?;
                            if *prior == source
                                && typework::types_equal(
                                    &ty.0[0], expected, meter,
                                )?
                            {
                                known = true;
                                break;
                            }
                        }
                        if known {
                            continue;
                        }
                        meter.edges(1)?;
                        visited.push((
                            source,
                            typework::copy_type(expected, meter)?,
                        ));
                        if let ValueSource::Outcome {
                            context,
                            block,
                            statement,
                            ..
                        } = source
                        {
                            let schema = self.outcome_schema(
                                context, block, statement, program, meter,
                            )?;
                            if !typework::types_equal(
                                &schema.0[1],
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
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
                                references,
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
                            complete &= ready;
                            for original in sources {
                                meter.nodes(1)?;
                                pending.push((
                                    typework::copy_type(&schema.0[0], meter)?,
                                    Vec::new(),
                                    Some(original),
                                ));
                            }
                            continue;
                        }
                        if let ValueSource::DefaultPart(index) = source {
                            let part =
                                self.defaults.get(index).ok_or_else(|| {
                                    RunError::InvalidReference {
                                        at: Locator::default(),
                                    }
                                })?;
                            if !typework::types_equal(
                                &part.schema.0[0],
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= part.complete
                                && part.source_complete
                                && self.calls[part.call].complete;
                            for child in part.children.iter().filter(|_| !matches!(part.kind, crate::admit::machine::DefaultPartKind::Array(0))) {
                                meter.nodes(1)?;
                                pending.push((typework::copy_type(&self.defaults[*child].schema.0[0], meter)?,
                                    Vec::new(), Some(ValueSource::DefaultPart(*child))));
                            }
                            for value in &part.values {
                                meter.nodes(1)?;
                                pending.push((
                                    typework::copy_type(expected, meter)?,
                                    Vec::new(),
                                    Some(*value),
                                ));
                            }
                            if part.function.is_none() {
                                continue;
                            }
                        }
                        if let ValueSource::DefaultLeaf(source) = source {
                            let (producer_type, ready) =
                                self.default_leaf_schema(source, meter)?;
                            if !typework::types_equal(
                                producer_type,
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= ready;
                            continue;
                        }
                        if let ValueSource::MappedOutput(index) = source {
                            let output = self
                                .mapped_outputs
                                .get(index)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            let owner = self
                                .calls
                                .get(output.call)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            if !typework::types_equal(
                                owner.shape.result(),
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= owner.complete;
                            let invocation =
                                crate::admit::machine::native_callback_shape(
                                    program,
                                    &owner.shape,
                                    Callback::Map,
                                    meter,
                                )?;
                            let (record, length) = match output.layout {
                                MapLayout::Sequence(length)
                                | MapLayout::SequenceSelection(length) => {
                                    (None, length)
                                }
                                MapLayout::Record {
                                    meaning,
                                    constructor,
                                } => (Some((meaning, constructor)), 1),
                            };
                            let fields =
                                crate::admit::machine::mapped_output_fields(
                                    (
                                        owner
                                            .shape
                                            .parameters()
                                            .get(1)
                                            .ok_or_else(|| {
                                                RunError::InvalidReference {
                                                    at: Locator::default(),
                                                }
                                            })?,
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
                                complete = false;
                                continue;
                            };
                            if length == 0 {
                                continue;
                            }
                            if output.elements.is_empty() {
                                complete = false;
                            }
                            for element in &output.elements {
                                meter.work(1)?;
                                meter.nodes(2)?;
                                meter.edges(2)?;
                                pending.push((
                                    typework::copy_type(&fields.0[0], meter)?,
                                    alloc::vec![element.index.unwrap_or(0)],
                                    Some(source),
                                ));
                            }
                            continue;
                        }
                        let native = if let ValueSource::NativeOutput(index) =
                            source
                        {
                            meter.work(1)?;
                            let output =
                                *self.outputs.get(index).ok_or_else(|| {
                                    RunError::InvalidReference {
                                        at: Locator::default(),
                                    }
                                })?;
                            let owner = self
                                .calls
                                .get(output.call)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            if !typework::types_equal(
                                owner.shape.result(),
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= owner.complete;
                            Some(output)
                        } else {
                            None
                        };
                        if let Some(output) = native {
                            if let Some(input_extent) = output.kind.selection()
                            {
                                let selector = output.kind.selector();
                                let owner =
                                    self.calls.get(output.call).ok_or_else(
                                        || RunError::InvalidReference {
                                            at: Locator::default(),
                                        },
                                    )?;
                                let invocation = crate::admit::machine::native_callback_shape(program, &owner.shape,
                                    selector, meter)?;
                                let fields = crate::admit::machine::filtered_output_element(
                                    (owner.shape.parameters().get(collection_parameter(selector)).ok_or_else(|| RunError::InvalidReference {at: Locator::default()})?,
                                    expected), &invocation, selector, input_extent, &self.prelude, &program.tables.borrow(), meter)?;
                                let Some(fields) = fields else {
                                    complete = false;
                                    continue;
                                };
                                if input_extent != 0 {
                                    meter.nodes(1)?;
                                    meter.edges(2)?;
                                    pending.push((
                                        fields,
                                        alloc::vec![0],
                                        Some(source),
                                    ));
                                }
                                continue;
                            }
                        }
                        let source =
                            native.map_or(source, |output| output.source);
                        if let (
                            Some(native),
                            ValueSource::DefaultLeaf(source),
                        ) = (native, source)
                        {
                            let (producer_type, producer_ready) =
                                self.default_leaf_schema(source, meter)?;
                            let first = self
                                .calls
                                .get(native.origin)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            let input =
                                first.shape.parameters().get(1).ok_or_else(
                                    || RunError::InvalidReference {
                                        at: Locator::default(),
                                    },
                                )?;
                            if !typework::types_equal(
                                producer_type,
                                input,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= producer_ready;
                            crate::admit::machine::native_record_output_leaf(
                                source.evidence.leaf,
                                input,
                                expected,
                                &program.tables.borrow(),
                                meter,
                            )?;
                            continue;
                        }
                        if matches!(expected, hir::Type::Function { .. }) {
                            let shape =
                                crate::admit::machine::callable_expectation(
                                    expected, meter,
                                )?;
                            let view = self
                                .prepare_view(source, program, &shape, meter)?;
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
                        } else if let ValueSource::Aggregate {
                            kind,
                            context: creator,
                            block,
                            statement,
                        } = source
                        {
                            let parent = self
                                .contexts
                                .get(creator)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            let value = program
                                .bodies
                                .get(parent.body)
                                .and_then(|body| body.blocks.get(block))
                                .and_then(|block| {
                                    block.statements.get(statement)
                                });
                            if !matches!(value, Some(crate::mir::Statement::Assign(_, value)) if AggregateKind::of(value) == Some(kind))
                            {
                                return Err(RunError::InvalidReference {
                                    at: Locator::default(),
                                });
                            }
                            let (mut fields, operands, ready, identity_layer) =
                                if let Some(output) = native {
                                    let input = self
                                        .calls
                                        .get(output.origin)
                                        .and_then(|call| {
                                            call.shape.parameters().get(1)
                                        })
                                        .ok_or_else(|| {
                                            RunError::InvalidReference {
                                                at: Locator::default(),
                                            }
                                        })?;
                                    let (fields, operands) = crate::admit::machine::native_record_output_fields(
                                    program, self.shapes, (parent.body, block, statement),
                                    &parent.meanings.0, input, expected, meter)?;
                                    (fields, operands, true, false)
                                } else {
                                    crate::admit::machine::aggregate_schema(
                                        program,
                                        self.shapes,
                                        (parent.body, block, statement),
                                        &parent.meanings.0,
                                        expected,
                                        &self.prelude,
                                        meter,
                                    )?
                                };
                            complete &= ready;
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
                                    references,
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
                                complete &= ready;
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
                                            return Err(RunError::InvalidInputReference {at: Locator::default()});
                                        }
                                    }
                                    meter.nodes(1)?;
                                    meter.edges(1)?;
                                    pending.push((
                                        typework::copy_type(&ty.0[0], meter)?,
                                        Vec::new(),
                                        Some(member),
                                    ));
                                }
                            }
                        } else if let ValueSource::Value(value) = source {
                            self.retain_stored_roots(value, expected, meter)?;
                        }
                    }
                }
            }
        }
        Ok(complete)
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
