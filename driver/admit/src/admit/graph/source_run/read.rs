use super::super::Trace;
use super::super::{EnteredBy, Predecessors};
use super::invalid;
use super::{
    Demand, OperandUse, RunBound, RunError, SourceResult, SourceRun,
    SourceWork, ValueSource,
};
use crate::meter::{Locator, RunMeter};
use crate::mir::{Operand, Statement, Terminator};
use crate::value::Value;
use alloc::{rc::Rc, vec::Vec};

impl<'a> SourceRun<'a, '_> {
    pub(in super::super) fn read(
        &mut self,
        item: OperandUse,
        goal: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        // Both active and finished reads already contribute to their goal.
        if !item.visit(goal, &mut self.visited, meter)? {
            return Ok(());
        }
        let context = trace.contexts.get(item.context).ok_or_else(invalid)?;
        let body = program.bodies.get(context.body).ok_or_else(invalid)?;
        let block = body.blocks.get(item.block).ok_or_else(invalid)?;
        if item.before > block.statements.len() {
            return Err(invalid());
        }
        match item.operand {
            Operand::Const(index) => SourceWork::emit(
                &mut self.pending,
                ValueSource::Value(
                    program.constants.get(index).ok_or_else(invalid)?,
                ),
                &item.fields,
                goal,
                meter,
            )?,
            Operand::Capture(index) => {
                if let Some(origin) = context.origin {
                    if !trace.read_capture(
                        &mut self.pending,
                        origin,
                        index,
                        Demand {
                            fields: &item.fields,
                            goal,
                        },
                        program,
                        meter,
                    )? {
                        self.results[goal].complete = false;
                    }
                } else {
                    self.results[goal].complete = false;
                }
            }
            Operand::Global(index) => {
                if Self::read_global_in_block(
                    (&item, index, goal),
                    block,
                    meter,
                    &mut self.pending,
                    &mut self.slot_paths,
                )? {
                    return Ok(());
                }
                if item.block != 0 {
                    return Self::read_global_predecessors(
                        trace,
                        (&item, index, goal),
                        (context, body),
                        (program, self.references, meter),
                        (&mut self.pending, &mut self.results),
                        &mut self.switch_inputs,
                        &mut self.slot_paths,
                    );
                }
                self.read_entry_global(&item, index, goal)?;
            }
            Operand::Hidden(_) => self.results[goal].complete = false,
            Operand::Local(local) => trace.read_local(
                (item, local, goal),
                (context, body, block),
                (program, self.references, meter),
                (&mut self.pending, &mut self.results),
                &mut self.switch_inputs,
                &mut self.outcome_inputs,
            )?,
        }
        Ok(())
    }

    fn read_global_in_block(
        (item, index, goal): (&OperandUse, usize, usize),
        block: &crate::mir::Block,
        meter: &Rc<super::RunMeter>,
        pending: &mut Vec<SourceWork<'a>>,
        slot_paths: &mut (bool, bool),
    ) -> Result<bool, RunError> {
        // A store earlier in this block replaces the live slot before
        // this read; retain its original source, including unknowns.
        let mut stored = None;
        let mut read = None;
        for statement in (0..item.before).rev() {
            meter.work(1)?;
            if let Statement::Store { definition, value } =
                &block.statements[statement]
            {
                if *definition == index {
                    stored = Some((statement, *value));
                    break;
                }
            }
            if item.default.is_some()
                && crate::admit::machine::reads_global(
                    Some(&block.statements[statement]),
                    &block.terminator,
                    index,
                    meter,
                )?
            {
                read = Some(statement);
                break;
            }
        }
        if let Some((before, value)) = stored {
            SourceWork::read(
                pending,
                item.context,
                (item.block, before),
                value,
                Demand {
                    fields: &item.fields,
                    goal,
                },
                item.default,
                meter,
            )?;
            return Ok(true);
        }
        // An earlier read ran any unset initializer and stored its
        // result, so this read returns that slot as the earlier
        // reader saw it, without entering the initializer again.
        if let Some(before) = read {
            slot_paths.0 = true;
            SourceWork::read(
                pending,
                item.context,
                (item.block, before),
                item.operand,
                Demand {
                    fields: &item.fields,
                    goal,
                },
                None,
                meter,
            )?;
            return Ok(true);
        }
        Ok(false)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the source interpreter: follow the feasible predecessors of a global read"
    )]
    fn read_global_predecessors(
        trace: &super::Trace<'a>,
        (item, index, goal): (&OperandUse, usize, usize),
        (context, body): (&super::super::Context<'a>, &crate::mir::Body),
        (program, references, meter): (
            &'a crate::mir::Program,
            &[(usize, usize)],
            &Rc<super::RunMeter>,
        ),
        (pending, results): (
            &mut Vec<SourceWork<'a>>,
            &mut Vec<SourceResult<'a>>,
        ),
        switch_inputs: &mut Vec<(OperandUse, usize)>,
        slot_paths: &mut (bool, bool),
    ) -> Result<(), RunError> {
        let mut found = false;
        for predecessor in Predecessors::get(
            trace.predecessors.as_ref(),
            program,
            references,
            context.body,
            item.block,
            meter,
        )? {
            let predecessor = predecessor?;
            let prior = body.blocks.get(predecessor).ok_or_else(invalid)?;
            if !context.feasible.edge(predecessor, item.block, meter)? {
                continue;
            }
            found = true;
            if let Terminator::Switch { value, .. } = &prior.terminator {
                if *value == item.operand {
                    let query = OperandUse {
                        default: None,
                        context: item.context,
                        block: predecessor,
                        before: prior.statements.len(),
                        operand: item.operand,
                        fields: Vec::new(),
                    };
                    let (sources, fresh) = SourceResult::query(
                        &query,
                        switch_inputs,
                        results,
                        meter,
                    )?;
                    SourceWork::reserve(item.fields.len(), meter)?;
                    pending.push(SourceWork::SwitchSources {
                        sources,
                        goal,
                        context: item.context,
                        block: predecessor,
                        target: item.block,
                        fields: item.fields.clone(),
                    });
                    if fresh {
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done { goal: sources });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Read {
                            value: query,
                            goal: sources,
                        });
                    }
                    continue;
                }
            }

            if matches!(prior.terminator, Terminator::Call { .. }) {
                let mut safe = false;
                for (call, value) in trace.calls.iter().enumerate() {
                    meter.work(1)?;
                    if value.context == item.context
                        && value.site == (context.body, predecessor)
                    {
                        safe = trace.call_preserves_global(
                            program, references, call, index, meter,
                        )?;
                        break;
                    }
                }
                // Any value a data-only global holds is
                // data-only: `Data`, and the read goes on
                // to the slot as the call found it, which
                // still must be set.
                if !safe
                    && !trace.data_global(
                        program,
                        index,
                        &item.fields,
                        meter,
                    )?
                {
                    results[goal].complete = false;
                    continue;
                }
                if !safe {
                    SourceWork::emit(
                        pending,
                        ValueSource::Data,
                        &[],
                        goal,
                        meter,
                    )?;
                }
            } else if matches!(prior.terminator, Terminator::Test { .. }) {
                if !trace.data_global(program, index, &item.fields, meter)? {
                    results[goal].complete = false;
                    continue;
                }
                SourceWork::emit(pending, ValueSource::Data, &[], goal, meter)?;
            }
            let default = if item.default.is_some()
                && crate::admit::machine::reads_global(
                    None,
                    &prior.terminator,
                    index,
                    meter,
                )? {
                slot_paths.0 = true;
                None
            } else {
                item.default
            };
            SourceWork::read(
                pending,
                item.context,
                (predecessor, prior.statements.len()),
                item.operand,
                Demand {
                    fields: &item.fields,
                    goal,
                },
                default,
                meter,
            )?;
        }
        if !found {
            results[goal].complete = false;
        }
        Ok(())
    }

    fn read_entry_global(
        &mut self,
        item: &OperandUse,
        index: usize,
        goal: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let value = trace
            .machine
            .map(|machine| {
                trace.prepared.map_or_else(
                    || {
                        crate::admit::machine::known_global(
                            machine, program, index, meter,
                        )
                    },
                    |prepared| {
                        prepared.known_global(machine, program, index, meter)
                    },
                )
            })
            .transpose()?
            .flatten();
        if let Some(value) = value {
            crate::admit::machine::value_references(
                value,
                &program.tables.borrow(),
                meter,
            )?;
            SourceWork::emit(
                &mut self.pending,
                ValueSource::Value(value),
                &item.fields,
                goal,
                meter,
            )?;
        } else if let Some(target) = {
            if let Some(part) = item
                .default
                .and_then(|part| trace.defaults.get(part))
                .filter(|part| part.global == Some(index))
            {
                part.context
            } else if let Some((target, meanings)) = trace
                .prepared
                .zip(trace.machine)
                .map(|(prepared, machine)| {
                    prepared.global_context(machine, index, meter)
                })
                .transpose()?
                .flatten()
            {
                meter.nodes(1)?;
                Some(trace.insert(
                    target,
                    Rc::new(meanings),
                    None,
                    Vec::new(),
                    meter,
                )?)
            } else {
                None
            }
        } {
            self.read_global_initializer(item, index, target, goal)?;
        } else if let Some((main, stores)) =
            trace.stored_by_main(program, index, meter)?
        {
            self.read_global_main_stores(item, index, goal, (main, stores))?;
        } else {
            self.results[goal].complete = false;
        }
        Ok(())
    }

    fn read_global_initializer(
        &mut self,
        item: &OperandUse,
        index: usize,
        target: usize,
        goal: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if let Some(part) = item.default {
            self.slot_paths.1 = true;
            let owner = trace.defaults.get_mut(part).ok_or_else(invalid)?;
            if owner.global == Some(index) && owner.context == Some(target) {
                owner.initializer_used = true;
            }
            let call = owner.call;
            if trace.contexts[trace.calls[call].context]
                .entered_by
                .is_some()
            {
                trace.enter(target, EnteredBy::Call(call), meter)?;
            }
        }
        let mut found = false;
        for &(body_index, returned) in self.references {
            meter.work(1)?;
            if body_index != trace.contexts[target].body
                || !trace.contexts[target].feasible.block(returned)
            {
                continue;
            }
            let returned_block = program
                .bodies
                .get(body_index)
                .and_then(|body| body.blocks.get(returned))
                .ok_or_else(invalid)?;
            if matches!(returned_block.terminator, Terminator::Return) {
                found = true;
                SourceWork::read(
                    &mut self.pending,
                    target,
                    (returned, returned_block.statements.len()),
                    Operand::Local(0),
                    Demand {
                        fields: &item.fields,
                        goal,
                    },
                    None,
                    meter,
                )?;
            }
        }
        self.results[goal].complete &= found;
        Ok(())
    }

    fn read_global_main_stores(
        &mut self,
        item: &OperandUse,
        index: usize,
        goal: usize,
        (main, stores): super::super::globals::MainStores,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        // Main stores this global on every path to its
        // return and nothing else writes it, so after main
        // returned the slot holds what main stored.
        // `early_stored_read` refuses a reader that may run
        // before, unless the read is data-only: that holds
        // no code whenever it runs, and a slot without an
        // initializer body runs none when read.
        if !trace.data_global(program, index, &item.fields, meter)? {
            meter.work(
                u64::try_from(trace.stored_reads.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !trace.stored_reads.contains(&item.context) {
                meter.edges(1)?;
                trace.stored_reads.push(item.context);
            }
        }
        for (block, statement, value) in stores {
            SourceWork::read(
                &mut self.pending,
                main,
                (block, statement),
                value,
                Demand {
                    fields: &item.fields,
                    goal,
                },
                None,
                meter,
            )?;
        }
        Ok(())
    }
}

impl<'a> Trace<'a> {
    fn source_base(
        &self,
        source: ValueSource<'a>,
    ) -> Result<ValueSource<'a>, RunError> {
        match source {
            ValueSource::View(index) => self
                .views
                .get(index)
                .map(|view| view.source)
                .filter(|source| !matches!(source, ValueSource::View(_)))
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                }),
            _ => Ok(source),
        }
    }
    pub(in super::super) fn read_capture(
        &self,
        pending: &mut Vec<SourceWork<'a>>,
        source: ValueSource<'a>,
        index: usize,
        demand: Demand<'_>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        if let ValueSource::View(view) = source {
            let view = self.views.get(view).ok_or_else(invalid)?;
            for (slot, value) in &view.captures {
                meter.work(1)?;
                if *slot == index {
                    SourceWork::emit(
                        pending,
                        *value,
                        demand.fields,
                        demand.goal,
                        meter,
                    )?;
                    return Ok(true);
                }
            }
        }
        match self.source_base(source)? {
            ValueSource::Value(Value::Function(closure)) => SourceWork::emit(
                pending,
                ValueSource::Value(
                    closure.captures.get(index).ok_or_else(invalid)?,
                ),
                demand.fields,
                demand.goal,
                meter,
            )?,
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let parent = self.contexts.get(context).ok_or_else(invalid)?;
                let Some(crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { captures, .. },
                )) = program
                    .bodies
                    .get(parent.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(invalid());
                };
                SourceWork::read(
                    pending,
                    context,
                    (block, statement),
                    *captures.get(index).ok_or_else(invalid)?,
                    demand,
                    None,
                    meter,
                )?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}
