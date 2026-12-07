//! Dispatch: the rows a receiver's sources select, the callee view of each row,
//! and the prelude row a `Self.x` call runs.
use super::super::machine;
use super::callables::CallableParts;
use super::data_only::primitive_type;
use super::guards::GuardRoot;
use super::source_run::SourceWork;
use super::views::CallableView;
use super::{AggregateKind, ArgumentSource, OperandUse, Trace, ValueSource};
use crate::hir;
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunError, RunMeter};
use crate::value::typework;
use alloc::rc::Rc;
use alloc::vec::Vec;

impl<'a> Trace<'a> {
    /// The prelude declaration a `Self.x` dispatch at this traced call runs:
    /// the VM selects its row by the context's witness meaning alone
    /// (`x + 1` lowers `1` to `from_integer` on the operand's meaning).
    /// `None` for any other call; an unresolved row left the call incomplete.
    pub(in super::super) fn meaning_intrinsic(
        &self,
        program: &crate::mir::Program,
        index: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let call = self.calls.get(index).ok_or_else(invalid)?;
        let block = program
            .bodies
            .get(call.site.0)
            .and_then(|body| body.blocks.get(call.site.1))
            .ok_or_else(invalid)?;
        if !matches!(
            block.terminator,
            crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Dispatch {
                    witness: crate::mir::Witness::Meaning(_),
                    ..
                },
                ..
            }
        ) {
            return Ok(None);
        }
        let meanings = &self
            .contexts
            .get(call.context)
            .ok_or_else(invalid)?
            .meanings;
        let selected = machine::dispatched_adapter_context(
            program,
            self.shapes,
            (call.site, &meanings.0),
            &call.shape,
            (None, None),
            &self.prelude,
            meter,
        )?;
        let Some(machine::DispatchedRow::Declared(declaration)) = selected
        else {
            return Ok(None);
        };
        let tables = program.tables.borrow();
        let namespace = tables
            .declarations
            .get(declaration)
            .ok_or_else(invalid)?
            .namespace;
        Ok(
            (Some(namespace) == tables.prelude_namespace)
                .then_some(declaration),
        )
    }

    /// The callee view of one selected dispatch row; `source` is its
    /// `ValueSource::Dispatch`.
    fn dispatch_view(
        &mut self,
        source: ValueSource<'a>,
        meanings: Forest,
        receiver: Option<Vec<ValueSource<'a>>>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<ValueSource<'a>, RunError> {
        let ValueSource::Dispatch { body, .. } = source else {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        };
        meter.nodes(1)?;
        let raw = Rc::new(meanings);
        let entry = program
            .receiver_contexts
            .get(body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let projected =
            machine::protocol_body_context(program, body, &raw.0, meter)?;
        let owner = self.insert_view(
            CallableView {
                source,
                meanings: raw,
                supplied: 0,
                arguments: Vec::new(),
                guards: Vec::new(),
                captures: Vec::new(),
            },
            meter,
        )?;
        meter.nodes(1)?;
        let mut arguments = Vec::new();
        if let Some(receiver) = receiver {
            meter.nodes(2)?;
            meter.edges(2)?;
            arguments.push(Some(ArgumentSource::Sources(receiver)));
        }
        let mut view = CallableView {
            source,
            meanings: Rc::new(projected),
            supplied: 0,
            arguments,
            guards: Vec::new(),
            captures: Vec::new(),
        };
        if let Some(entry) = entry {
            self.append_guards(
                &mut view,
                GuardRoot::Dispatched { view: owner, entry },
                &[],
                program,
                meter,
            )?;
        }
        Ok(ValueSource::View(self.insert_view(view, meter)?))
    }
    /// Callee views for each row the receiver's actual sources select, the
    /// receiver field sources of selected field rows, and completeness.
    #[expect(
        clippy::too_many_lines,
        reason = "one worklist over receiver sources and the rows they select"
    )]
    pub(super) fn dispatch_sources(
        &mut self,
        context: usize,
        block: usize,
        shape: &crate::vm::shape::InvocationShape,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, Vec<ValueSource<'a>>, bool), RunError>
    {
        use crate::{
            admit::machine::DispatchedRow,
            mir::{Operand, Rvalue, Statement},
        };
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let caller = self.contexts.get(context).ok_or_else(invalid)?;
        let body = caller.body;
        let meanings = Rc::clone(&caller.meanings);
        let current = program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .ok_or_else(invalid)?;
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Dispatch { witness, .. },
            args,
            ..
        } = &current.terminator
        else {
            return Ok((Vec::new(), Vec::new(), false));
        };
        let crate::mir::Witness::Value(operand) = witness else {
            // `Self.x` selects by its witness meaning alone. A receiverless
            // declared row runs as that native call, which retains each
            // argument's callable parts; any other row stays unmodeled.
            let Some(DispatchedRow::Declared(declaration)) =
                machine::dispatched_adapter_context(
                    program,
                    self.shapes,
                    ((body, block), &meanings.0),
                    shape,
                    (None, None),
                    &self.prelude,
                    meter,
                )?
            else {
                return Ok((Vec::new(), Vec::new(), false));
            };
            if args.len() != shape.parameters().len() {
                return Err(invalid());
            }
            // A host's declared row runs as a host call, not a native one;
            // the graph does not model it here.
            {
                let tables = program.tables.borrow();
                let namespace = tables
                    .declarations
                    .get(declaration)
                    .ok_or_else(invalid)?
                    .namespace;
                if Some(namespace) != tables.prelude_namespace {
                    return Ok((Vec::new(), Vec::new(), false));
                }
            }
            let mut complete =
                machine::native_callback(program, declaration, meter)?
                    .is_none();
            let before = current.statements.len();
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
            return Ok((Vec::new(), Vec::new(), complete));
        };
        let (sources, ready) = self.sources(
            program,
            references,
            OperandUse {
                default: None,
                context,
                block,
                before: current.statements.len(),
                operand: *operand,
                fields: Vec::new(),
            },
            meter,
        )?;
        let prelude = Rc::clone(&self.prelude);
        let primitive = |ty: Option<&hir::Type>| {
            ty.is_some_and(|ty| primitive_type(ty, &prelude))
        };
        let mut complete = ready;
        let mut missing = false;
        // Each actual receiver, or `None` for a primitive scalar without a
        // value source, with the source type of a pack opened at the call.
        let mut pending: Vec<(Option<ValueSource<'a>>, Option<Rc<Forest>>)> =
            Vec::new();
        meter.nodes(1)?;
        meter.edges(sources.len())?;
        if sources.is_empty() {
            if primitive(shape.parameters().first()) {
                pending.push((None, None));
            } else {
                missing = true;
            }
        }
        for source in sources {
            pending.push((Some(source), None));
        }
        let mut result = Vec::new();
        let mut fields = Vec::new();
        while let Some((source, opened)) = pending.pop() {
            meter.work(1)?;
            let value = match source {
                Some(ValueSource::Value(value)) => Some(value),
                // A data-only receiver is never a pack: its static type
                // selects the row.
                None
                | Some(
                    ValueSource::Data
                    | ValueSource::Aggregate {
                        kind:
                            AggregateKind::Record
                            | AggregateKind::Tuple
                            | AggregateKind::Array
                            | AggregateKind::Repeat,
                        ..
                    },
                ) => None,
                Some(ValueSource::Aggregate {
                    kind: AggregateKind::Pack,
                    context: creator,
                    block,
                    statement,
                }) => {
                    // The VM selects by the packed payload; open the pack
                    // built here to its operand sources and source type.
                    let parent =
                        self.contexts.get(creator).ok_or_else(invalid)?;
                    let parent_body = parent.body;
                    let parent_meanings = Rc::clone(&parent.meanings);
                    let Some(Statement::Assign(
                        _,
                        Rvalue::Pack { value: packed, .. },
                    )) = program
                        .bodies
                        .get(parent_body)
                        .and_then(|body| body.blocks.get(block))
                        .and_then(|block| block.statements.get(statement))
                    else {
                        return Err(invalid());
                    };
                    let ty = match packed {
                        Operand::Local(local) => {
                            meter.nodes(1)?;
                            Some(Rc::new(machine::local_context(
                                program,
                                self.shapes,
                                parent_body,
                                *local,
                                &parent_meanings.0,
                                meter,
                            )?))
                        }
                        _ => None,
                    };
                    let (inner, ready) = self.sources(
                        program,
                        references,
                        OperandUse {
                            default: None,
                            context: creator,
                            block,
                            before: statement,
                            operand: *packed,
                            fields: Vec::new(),
                        },
                        meter,
                    )?;
                    complete &= ready;
                    meter.edges(inner.len())?;
                    if inner.is_empty() {
                        if primitive(ty.as_ref().map(|ty| &ty.0[0])) {
                            pending.push((None, ty.clone()));
                        } else {
                            missing = true;
                            complete = false;
                        }
                    }
                    for inner in inner {
                        pending.push((Some(inner), ty.clone()));
                    }
                    continue;
                }
                Some(_) => {
                    missing = true;
                    complete = false;
                    continue;
                }
            };
            let selected = machine::dispatched_adapter_context(
                program,
                self.shapes,
                ((body, block), &meanings.0),
                shape,
                (value, opened.as_ref().map(|ty| &ty.0[0])),
                &self.prelude,
                meter,
            )?;
            let (member, row, target, types) = match selected {
                Some(DispatchedRow::Adapter(member, row, target, types)) => {
                    (member, row, target, types)
                }
                Some(DispatchedRow::Field(index)) => {
                    // `field_call` reads the field of the actual receiver.
                    let Some(source) = source else {
                        complete = false;
                        continue;
                    };
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    let projected = self.source_work(
                        program,
                        references,
                        SourceWork::Emit {
                            source,
                            fields: alloc::vec![index],
                            goal: 0,
                        },
                        meter,
                    )?;
                    complete &= projected.complete
                        && (!projected.values.is_empty()
                            || (shape.parameters().len() == 1
                                && primitive(Some(shape.result()))));
                    meter.edges(projected.values.len())?;
                    fields.extend(projected.values);
                    continue;
                }
                Some(DispatchedRow::Declared(_)) => return Err(invalid()),
                None => {
                    complete = false;
                    continue;
                }
            };
            match source {
                Some(ValueSource::Aggregate {
                    kind: AggregateKind::Record,
                    context,
                    block,
                    statement,
                }) => {
                    let parent =
                        self.contexts.get(context).ok_or_else(invalid)?;
                    if !machine::constructed_receiver(
                        program,
                        self.shapes,
                        (parent.body, block, statement),
                        &parent.meanings.0,
                        target,
                        &types.0,
                        meter,
                    )? {
                        complete = false;
                        continue;
                    }
                    complete &= self.preflight_source(
                        source.expect("constructed receiver"),
                        program,
                        references,
                        meter,
                    )?;
                }
                Some(
                    source @ ValueSource::Aggregate {
                        kind:
                            AggregateKind::Tuple
                            | AggregateKind::Array
                            | AggregateKind::Repeat,
                        ..
                    },
                ) => {
                    complete &= self
                        .preflight_source(source, program, references, meter)?;
                }
                _ => (),
            }
            // A primitive receiver, possibly opened from a pack, has no
            // value source; it replaces the unopened supplied operand.
            let source = self.dispatch_view(
                ValueSource::Dispatch {
                    context,
                    block,
                    member,
                    row,
                    body: target,
                },
                types,
                Some(source.into_iter().collect()),
                program,
                meter,
            )?;
            meter.edges(1)?;
            result.push(source);
        }
        if missing {
            complete = false;
            if let Some(DispatchedRow::Adapter(member, row, target, types)) =
                machine::dispatched_adapter_context(
                    program,
                    self.shapes,
                    ((body, block), &meanings.0),
                    shape,
                    (None, None),
                    &self.prelude,
                    meter,
                )?
            {
                let source = self.dispatch_view(
                    ValueSource::Dispatch {
                        context,
                        block,
                        member,
                        row,
                        body: target,
                    },
                    types,
                    None,
                    program,
                    meter,
                )?;
                meter.edges(1)?;
                result.push(source);
            }
        }
        Ok((result, fields, complete))
    }
}
