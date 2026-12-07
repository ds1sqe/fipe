//! Dispatch: the rows a receiver's sources select, the callee view of each row,
//! and the prelude row a `Self.x` call runs.
use super::super::machine;
use super::apply::CallSite;
use super::data_only::primitive_type;
use super::guards::GuardRoot;
use super::source_run::SourceWork;
use super::views::CallableView;
use super::{AggregateKind, ArgumentSource, OperandUse, Trace, ValueSource};
use crate::hir;
use crate::hir::owned::Forest;
use crate::meter::{Locator, RunError, RunMeter};
use crate::value::Prelude;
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
        Ok(in_prelude(program, declaration)?.then_some(declaration))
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
        let owner = self.insert_view(CallableView::bare(source, raw), meter)?;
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
    pub(super) fn dispatch_sources(
        &mut self,
        context: usize,
        block: usize,
        shape: &Rc<crate::vm::shape::InvocationShape>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, Vec<ValueSource<'a>>, bool), RunError>
    {
        use crate::admit::machine::DispatchedRow;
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
            if !in_prelude(program, declaration)? {
                return Ok((Vec::new(), Vec::new(), false));
            }
            let mut complete =
                machine::native_callback(program, declaration, meter)?
                    .is_none();
            let before = current.statements.len();
            complete &= self.retain_argument_parts(
                program,
                references,
                CallSite {
                    context,
                    site: (block, before),
                    args,
                    shape,
                },
                meter,
            )?;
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
        let work = Receivers {
            context,
            block,
            body,
            meanings,
            shape,
            prelude: Rc::clone(&self.prelude),
            pending: Vec::new(),
            complete: ready,
            missing: false,
            views: Vec::new(),
            fields: Vec::new(),
        };
        self.receiver_views(work, sources, program, references, meter)
    }

    /// Run the value-witness worklist from the witness's sources, then, when
    /// a receiver is missing, add the view of the row selected with no
    /// receiver.
    fn receiver_views(
        &mut self,
        mut work: Receivers<'_, 'a>,
        sources: Vec<ValueSource<'a>>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, Vec<ValueSource<'a>>, bool), RunError>
    {
        meter.nodes(1)?;
        meter.edges(sources.len())?;
        let shape = work.shape;
        work.queue(sources, None, shape.parameters().first());
        while let Some(receiver) = work.pending.pop() {
            meter.work(1)?;
            self.receiver_row(&mut work, receiver, program, references, meter)?;
        }
        if work.missing {
            work.complete = false;
            if let Some(machine::DispatchedRow::Adapter(
                member,
                row,
                target,
                types,
            )) = machine::dispatched_adapter_context(
                program,
                self.shapes,
                ((work.body, work.block), &work.meanings.0),
                shape,
                (None, None),
                &self.prelude,
                meter,
            )? {
                let source = self.dispatch_view(
                    ValueSource::Dispatch {
                        context: work.context,
                        block: work.block,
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
                work.views.push(source);
            }
        }
        Ok((work.views, work.fields, work.complete))
    }

    /// One pending receiver: open a pack or select its row, then preflight
    /// the receiver and add the row's callee view.
    fn receiver_row(
        &mut self,
        work: &mut Receivers<'_, 'a>,
        (source, opened): (Option<ValueSource<'a>>, Option<Rc<Forest>>),
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        use crate::admit::machine::DispatchedRow;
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
                let (inner, ready, ty) = self.open_pack(
                    (creator, block, statement),
                    program,
                    references,
                    meter,
                )?;
                work.complete &= ready;
                meter.edges(inner.len())?;
                if !work.queue(
                    inner,
                    ty.as_ref(),
                    ty.as_ref().map(|ty| &ty.0[0]),
                ) {
                    work.complete = false;
                }
                return Ok(());
            }
            Some(_) => {
                work.missing = true;
                work.complete = false;
                return Ok(());
            }
        };
        let selected = machine::dispatched_adapter_context(
            program,
            self.shapes,
            ((work.body, work.block), &work.meanings.0),
            work.shape,
            (value, opened.as_ref().map(|ty| &ty.0[0])),
            &self.prelude,
            meter,
        )?;
        let (member, row, target, types) = match selected {
            Some(DispatchedRow::Adapter(member, row, target, types)) => {
                (member, row, target, types)
            }
            Some(DispatchedRow::Field(index)) => {
                return self.field_row(
                    work, source, index, program, references, meter,
                );
            }
            Some(DispatchedRow::Declared(_)) => {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            None => {
                work.complete = false;
                return Ok(());
            }
        };
        let Some(ready) = self.preflight_receiver(
            source, target, &types, program, references, meter,
        )?
        else {
            work.complete = false;
            return Ok(());
        };
        work.complete &= ready;
        // A primitive receiver, possibly opened from a pack, has no
        // value source; it replaces the unopened supplied operand.
        let source = self.dispatch_view(
            ValueSource::Dispatch {
                context: work.context,
                block: work.block,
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
        work.views.push(source);
        Ok(())
    }

    /// The pack built at `(creator, block, statement)`: its operand's
    /// sources, whether they are complete, and its source type.
    fn open_pack(
        &mut self,
        (creator, block, statement): (usize, usize, usize),
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<OpenedPack<'a>, RunError> {
        use crate::mir::{Operand, Rvalue, Statement};
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let parent = self.contexts.get(creator).ok_or_else(invalid)?;
        let parent_body = parent.body;
        let parent_meanings = Rc::clone(&parent.meanings);
        let Some(Statement::Assign(_, Rvalue::Pack { value: packed, .. })) =
            program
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
        Ok((inner, ready, ty))
    }

    /// A selected field row: the receiver's sources of that field.
    fn field_row(
        &mut self,
        work: &mut Receivers<'_, 'a>,
        source: Option<ValueSource<'a>>,
        index: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        // `field_call` reads the field of the actual receiver.
        let Some(source) = source else {
            work.complete = false;
            return Ok(());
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
        work.complete &= projected.complete
            && (!projected.values.is_empty()
                || (work.shape.parameters().len() == 1
                    && work.primitive(Some(work.shape.result()))));
        meter.edges(projected.values.len())?;
        work.fields.extend(projected.values);
        Ok(())
    }

    /// Preflight the receiver of a selected adapter row. `None` when a
    /// record receiver is not constructed for the row's `target`; else
    /// whether its preflight is complete (`true` with nothing to preflight).
    fn preflight_receiver(
        &mut self,
        source: Option<ValueSource<'a>>,
        target: usize,
        types: &Forest,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<bool>, RunError> {
        match source {
            Some(ValueSource::Aggregate {
                kind: AggregateKind::Record,
                context,
                block,
                statement,
            }) => {
                let parent = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                if !machine::constructed_receiver(
                    program,
                    self.shapes,
                    (parent.body, block, statement),
                    &parent.meanings.0,
                    target,
                    &types.0,
                    meter,
                )? {
                    return Ok(None);
                }
                Ok(Some(self.preflight_source(
                    source.expect("constructed receiver"),
                    program,
                    references,
                    meter,
                )?))
            }
            Some(
                source @ ValueSource::Aggregate {
                    kind:
                        AggregateKind::Tuple
                        | AggregateKind::Array
                        | AggregateKind::Repeat,
                    ..
                },
            ) => Ok(Some(
                self.preflight_source(source, program, references, meter)?,
            )),
            _ => Ok(Some(true)),
        }
    }
}

/// Whether a declaration is in the prelude namespace.
fn in_prelude(
    program: &crate::mir::Program,
    declaration: usize,
) -> Result<bool, RunError> {
    let tables = program.tables.borrow();
    let namespace = tables
        .declarations
        .get(declaration)
        .ok_or_else(|| RunError::InvalidReference {
            at: Locator::default(),
        })?
        .namespace;
    Ok(Some(namespace) == tables.prelude_namespace)
}

/// A pack's operand sources, whether they are complete, and its source
/// type.
type OpenedPack<'a> = (Vec<ValueSource<'a>>, bool, Option<Rc<Forest>>);

/// The value-witness worklist of one dispatch call: the receivers still to
/// select a row, and what the selected rows have yielded so far.
struct Receivers<'s, 'a> {
    context: usize,
    block: usize,
    body: usize,
    meanings: Rc<Forest>,
    shape: &'s crate::vm::shape::InvocationShape,
    prelude: Rc<Prelude>,
    /// Each actual receiver, or `None` for a primitive scalar without a
    /// value source, with the source type of a pack opened at the call.
    pending: Vec<(Option<ValueSource<'a>>, Option<Rc<Forest>>)>,
    complete: bool,
    missing: bool,
    /// The callee views of the selected rows.
    views: Vec<ValueSource<'a>>,
    /// The receiver field sources of the selected field rows.
    fields: Vec<ValueSource<'a>>,
}

impl<'a> Receivers<'_, 'a> {
    fn primitive(&self, ty: Option<&hir::Type>) -> bool {
        ty.is_some_and(|ty| primitive_type(ty, &self.prelude))
    }

    /// Queue each source with the pack type `ty`, or, with no source, one
    /// primitive receiver of type `scalar`. Returns `false` when there is
    /// no receiver: it is marked missing.
    fn queue(
        &mut self,
        sources: Vec<ValueSource<'a>>,
        ty: Option<&Rc<Forest>>,
        scalar: Option<&hir::Type>,
    ) -> bool {
        let mut found = true;
        if sources.is_empty() {
            if self.primitive(scalar) {
                self.pending.push((None, ty.cloned()));
            } else {
                self.missing = true;
                found = false;
            }
        }
        for source in sources {
            self.pending.push((Some(source), ty.cloned()));
        }
        found
    }
}
