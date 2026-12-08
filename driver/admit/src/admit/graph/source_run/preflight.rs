use super::super::super::machine;
use super::super::data_only::primitive_type;
use super::super::native_outputs::MapLayout;
use super::super::views::CallableView;
use super::super::Trace;
use super::super::{AggregateKind, ArgumentSource, Value};
use super::invalid;
use super::{
    Demand, OperandUse, RunBound, RunError, SourceResult, SourceRun,
    SourceWork, ValueSource,
};
use crate::meter::RunMeter;
use crate::mir::{Operand, Rvalue, Statement};
use crate::value::Closure;
use alloc::rc::Rc;
use alloc::vec::Vec;

impl<'a> SourceRun<'a, '_> {
    pub(in super::super) fn preflight(
        &mut self,
        source: ValueSource<'a>,
        goal: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let meter = self.meter;
        if let ValueSource::NativeOutput(index) = source {
            let output = trace.outputs.get(index).ok_or_else(invalid)?;
            self.results[goal].complete &=
                trace.calls.get(output.call).ok_or_else(invalid)?.complete;
        }
        let source = trace.native_base(source, meter)?;
        meter.work(
            u64::try_from(self.preflight.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some((_, prior)) =
            self.preflight.iter().find(|(prior, _)| *prior == source)
        {
            self.results[goal].complete &=
                self.results[*prior].done && self.results[*prior].complete;
            return Ok(());
        }
        meter.nodes(2)?;
        meter.edges(2)?;
        let owner = self.results.len();
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        self.preflight.push((source, owner));
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::PreflightSources {
            sources: owner,
            goal,
            allow_empty: true,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: owner });
        if self.preflight_native_selection(source, owner)? {
            return Ok(());
        }
        if self.preflight_default_part(source, owner)? {
            return Ok(());
        }
        if let ValueSource::DefaultLeaf(source) = source {
            self.results[owner].complete &=
                self.trace.default_leaf_schema(source, meter)?.1;
            return Ok(());
        }
        if let ValueSource::MappedOutput(index) = source {
            return self.preflight_mapped_output(index, owner);
        }
        if let ValueSource::Value(value) = source {
            self.trace.preflight_stored(value, meter)?;
            return Ok(());
        }
        // Data-only values hold no code to preflight; the reply
        // gate checks a reply's value against its result type.
        if source == ValueSource::Data {
            return Ok(());
        }
        self.preflight_source_queries(source, owner)
    }

    fn preflight_native_selection(
        &mut self,
        source: ValueSource<'a>,
        owner: usize,
    ) -> Result<bool, RunError> {
        let trace = &mut *self.trace;
        let meter = self.meter;
        if let ValueSource::NativeOutput(index) = source {
            let output = trace.outputs.get(index).ok_or_else(invalid)?;
            if output.kind.selection().is_some() {
                self.results[owner].complete &=
                    trace.calls.get(output.call).ok_or_else(invalid)?.complete;
                SourceWork::reserve(0, meter)?;
                self.pending.push(SourceWork::Preflight {
                    source: output.source,
                    goal: owner,
                });
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn preflight_default_part(
        &mut self,
        source: ValueSource<'a>,
        owner: usize,
    ) -> Result<bool, RunError> {
        let trace = &mut *self.trace;
        let meter = self.meter;
        if let ValueSource::DefaultPart(index) = source {
            let part = trace.defaults.get(index).ok_or_else(invalid)?;
            self.results[owner].complete &= part.complete
                && part.source_complete
                && trace.calls[part.call].complete;
            for child in part.children.iter().filter(|_| {
                !matches!(
                    part.kind,
                    crate::admit::machine::DefaultPartKind::Array(0)
                )
            }) {
                SourceWork::reserve(0, meter)?;
                self.pending.push(SourceWork::Preflight {
                    source: ValueSource::DefaultPart(*child),
                    goal: owner,
                });
            }
            for value in &part.values {
                SourceWork::reserve(0, meter)?;
                self.pending.push(SourceWork::Preflight {
                    source: *value,
                    goal: owner,
                });
            }
            if part.function.is_none() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn preflight_mapped_output(
        &mut self,
        index: usize,
        owner: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let output = trace.mapped_outputs.get(index).ok_or_else(invalid)?;
        let call = trace.calls.get(output.call).ok_or_else(invalid)?;
        self.results[owner].complete &= call.complete;
        let invocation = crate::admit::machine::native_callback_shape(
            program,
            &call.shape,
            crate::vm::natives::Callback::Map,
            meter,
        )?;
        let primitive = primitive_type(invocation.result(), &trace.prelude);
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Preflight {
            source: output.source,
            goal: owner,
        });
        if !matches!(
            output.layout,
            MapLayout::Sequence(0) | MapLayout::SequenceSelection(0)
        ) && output.elements.is_empty()
        {
            self.results[owner].complete = false;
        }
        for element in &output.elements {
            meter.work(1)?;
            meter.nodes(2)?;
            meter.edges(1)?;
            let child = self.results.len();
            self.results.push(SourceResult {
                values: Vec::new(),
                complete: !element.results.is_empty(),
                done: false,
            });
            SourceWork::reserve(0, meter)?;
            self.pending.push(SourceWork::PreflightSources {
                sources: child,
                goal: owner,
                allow_empty: primitive,
            });
            SourceWork::reserve(0, meter)?;
            self.pending.push(SourceWork::Done { goal: child });
            for result in &element.results {
                self.results[child].complete &= trace.emit_completed(
                    *result,
                    Demand {
                        fields: &[],
                        goal: child,
                    },
                    &mut self.pending,
                    program,
                    self.references,
                    meter,
                )?;
            }
        }
        Ok(())
    }

    fn preflight_source_queries(
        &mut self,
        source: ValueSource<'a>,
        owner: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        meter.nodes(1)?;
        let mut queries = Vec::new();
        if let ValueSource::Aggregate {
            kind,
            context,
            block,
            statement,
        } = source
        {
            self.aggregate_queries(
                kind,
                (context, block, statement),
                owner,
                &mut queries,
            )?;
        } else {
            let Some(view) =
                trace.view_state(source, program, trace.shapes, meter)?
            else {
                self.results[owner].complete = false;
                return Ok(());
            };
            let body = trace.view_body(&view, program)?;
            self.supplied_arguments(&view, body, owner, &mut queries)?;
            match view.source {
                ValueSource::Closure {
                    context,
                    block,
                    statement,
                } => {
                    self.closure_captures(
                        &view,
                        (context, block, statement),
                        owner,
                        &mut queries,
                    )?;
                }
                ValueSource::Value(Value::Function(closure)) => {
                    self.function_captures(&view, closure, owner)?;
                }
                ValueSource::Dispatch { .. }
                // Only closure views add capture work here.
                | ValueSource::DefaultPart(_) => (),
                _ => self.results[owner].complete = false,
            }
        }
        for query in queries {
            self.queue_query(query, owner)?;
        }
        Ok(())
    }

    /// Collect the operands the aggregate statement at (`context`, `block`,
    /// `statement`) builds from.
    fn aggregate_queries(
        &mut self,
        kind: AggregateKind,
        (context, block, statement): (usize, usize, usize),
        owner: usize,
        queries: &mut Vec<OperandUse>,
    ) -> Result<(), RunError> {
        let trace = &*self.trace;
        let program = self.program;
        let meter = self.meter;
        let parent = trace.contexts.get(context).ok_or_else(invalid)?;
        let Some(Statement::Assign(_, value)) = program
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
        let (fields, ready) = crate::admit::machine::aggregate_operands(
            value,
            &parent.meanings.0,
            meter,
        )?;
        self.results[owner].complete &= ready;
        meter.nodes(fields.len())?;
        meter.edges(fields.len())?;
        for operand in fields {
            meter.work(1)?;
            queries.push(OperandUse {
                default: None,
                context,
                block,
                before: statement,
                operand: *operand,
                fields: Vec::new(),
            });
        }
        Ok(())
    }

    /// Preflight the sources of a view's supplied arguments, and collect
    /// the operands it reads them from.
    fn supplied_arguments(
        &mut self,
        view: &CallableView<'a>,
        body: usize,
        owner: usize,
        queries: &mut Vec<OperandUse>,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        for (index, argument) in
            view.arguments.iter().enumerate().take(view.supplied)
        {
            meter.work(1)?;
            match argument {
                Some(ArgumentSource::Sources(sources)) => {
                    if sources.is_empty() {
                        self.results[owner].complete &=
                            self.holds_no_callable(view, body, index + 1)?;
                    }
                    for source in sources {
                        SourceWork::reserve(0, meter)?;
                        self.pending.push(SourceWork::Preflight {
                            source: *source,
                            goal: owner,
                        });
                    }
                }
                Some(ArgumentSource::Operand(query)) => {
                    SourceWork::reserve(query.fields.len(), meter)?;
                    queries.push(query.clone());
                }
                None => {
                    self.results[owner].complete &=
                        self.holds_no_callable(view, body, index + 1)?;
                }
            }
        }
        Ok(())
    }

    /// Whether the view's parameter `local` of `body` holds no callable to
    /// preflight: it is primitive or data-only.
    fn holds_no_callable(
        &self,
        view: &CallableView<'a>,
        body: usize,
        local: usize,
    ) -> Result<bool, RunError> {
        let trace = &*self.trace;
        let program = self.program;
        let meter = self.meter;
        Ok(crate::admit::machine::primitive_local(
            program,
            trace.shapes,
            body,
            local,
            &view.meanings.0,
            &trace.prelude,
            meter,
        )? || trace.data_local(
            program,
            (body, local),
            &view.meanings.0,
            &[],
            meter,
        )?)
    }

    /// Preflight the captures of a closure view: each slot the view
    /// supplies, else the operand the closure statement captures.
    fn closure_captures(
        &mut self,
        view: &CallableView<'a>,
        (context, block, statement): (usize, usize, usize),
        owner: usize,
        queries: &mut Vec<OperandUse>,
    ) -> Result<(), RunError> {
        let trace = &*self.trace;
        let program = self.program;
        let meter = self.meter;
        let parent = trace.contexts.get(context).ok_or_else(invalid)?;
        let Some(Statement::Assign(_, Rvalue::Closure { captures, .. })) =
            program
                .bodies
                .get(parent.body)
                .and_then(|body| body.blocks.get(block))
                .and_then(|block| block.statements.get(statement))
        else {
            return Err(invalid());
        };
        meter.nodes(captures.len())?;
        meter.edges(captures.len())?;
        for (index, operand) in captures.iter().enumerate() {
            if let Some(source) = view_capture(view, index, meter)? {
                SourceWork::reserve(0, meter)?;
                self.pending.push(SourceWork::Preflight {
                    source,
                    goal: owner,
                });
            } else {
                queries.push(OperandUse {
                    default: None,
                    context,
                    block,
                    before: statement,
                    operand: *operand,
                    fields: Vec::new(),
                });
            }
        }
        Ok(())
    }

    /// Preflight the captures of a function value: each slot the view
    /// supplies, else the value the function holds.
    fn function_captures(
        &mut self,
        view: &CallableView<'a>,
        closure: &'a Closure,
        owner: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        for (index, value) in closure.captures.iter().enumerate() {
            let source = view_capture(view, index, meter)?
                .unwrap_or(ValueSource::Value(value));
            SourceWork::reserve(0, meter)?;
            self.pending.push(SourceWork::Preflight {
                source,
                goal: owner,
            });
        }
        Ok(())
    }

    /// Queue the preflight of one operand query: its own result, read
    /// whole; a primitive scalar place may have no source.
    fn queue_query(
        &mut self,
        query: OperandUse,
        owner: usize,
    ) -> Result<(), RunError> {
        let trace = &*self.trace;
        let program = self.program;
        let meter = self.meter;
        meter.nodes(2)?;
        meter.edges(1)?;
        let child = self.results.len();
        // Any primitive scalar place, not only a parameter,
        // holds no callable part to preflight.
        let empty = if query.fields.is_empty() {
            if let Operand::Local(local) = query.operand {
                let context =
                    trace.contexts.get(query.context).ok_or_else(invalid)?;
                meter.nodes(1)?;
                primitive_type(
                    &crate::admit::machine::local_context(
                        program,
                        trace.shapes,
                        context.body,
                        local,
                        &context.meanings.0,
                        meter,
                    )?
                    .0[0],
                    &trace.prelude,
                )
            } else {
                false
            }
        } else {
            false
        };
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::PreflightSources {
            sources: child,
            goal: owner,
            allow_empty: empty,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: child });
        SourceWork::reserve(query.fields.len(), meter)?;
        self.pending.push(SourceWork::Read {
            value: query,
            goal: child,
        });
        Ok(())
    }
}

/// The source a view supplies for capture `slot`, charged as a scan of the
/// view's captures.
fn view_capture<'a>(
    view: &CallableView<'a>,
    slot: usize,
    meter: &RunMeter,
) -> Result<Option<ValueSource<'a>>, RunError> {
    meter.work(
        u64::try_from(view.captures.len())
            .map_err(|_| meter.refuse(RunBound::Work))?
            .checked_add(1)
            .ok_or_else(|| meter.refuse(RunBound::Work))?,
    )?;
    Ok(view
        .captures
        .iter()
        .find(|(index, _)| *index == slot)
        .map(|(_, source)| *source))
}

impl<'a> Trace<'a> {
    pub(in super::super) fn preflight_stored(
        &mut self,
        value: &'a Value,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        // The proof fixes the tables; this validation has no caller schema.
        // Borrow the Value itself, not a payload shared by different views.
        meter.work(1)?;
        for prior in &self.preflight_values {
            meter.work(1)?;
            if core::ptr::eq(*prior, value) {
                return Ok(());
            }
        }
        machine::preflight_value(self.program, value, meter)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.work(1)?;
        self.preflight_values.push(value);
        Ok(())
    }
}
