use super::super::{Context, EnteredBy, Predecessors};
use super::{
    Demand, OperandUse, RunBound, RunError, SourceResult, SourceRun,
    SourceWork, Trace, ValueSource,
};
use crate::mir::{self, Operand, Statement, Terminator};
use alloc::{rc::Rc, vec::Vec};

impl<'a> SourceRun<'a, '_> {
    #[expect(
        clippy::too_many_lines,
        reason = "the source interpreter: read operands and follow global definitions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(in super::super) fn read(
        &mut self,
        item: OperandUse,
        goal: usize,
        invalid: &impl Fn() -> RunError,
        read_local: impl FnOnce(
            OperandUse,
            usize,
            &Trace<'a>,
            (&Context<'a>, &mir::Body, &mir::Block),
            &mut Vec<SourceWork<'a>>,
            &mut Vec<SourceResult<'a>>,
            &mut Vec<(OperandUse, usize)>,
            &mut Vec<(OperandUse, usize)>,
        ) -> Result<(), RunError>,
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
                        && crate::vm::admission::reads_global(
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
                        &mut self.pending,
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
                    return Ok(());
                }
                // An earlier read ran any unset initializer and stored its
                // result, so this read returns that slot as the earlier
                // reader saw it, without entering the initializer again.
                if let Some(before) = read {
                    self.slot_paths.0 = true;
                    SourceWork::read(
                        &mut self.pending,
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
                    return Ok(());
                }
                if item.block != 0 {
                    let mut found = false;
                    for predecessor in Predecessors::get(
                        trace.predecessors.as_ref(),
                        program,
                        self.references,
                        context.body,
                        item.block,
                        meter,
                    )? {
                        let predecessor = predecessor?;
                        let prior =
                            body.blocks.get(predecessor).ok_or_else(invalid)?;
                        if !context.feasible.edge(
                            predecessor,
                            item.block,
                            meter,
                        )? {
                            continue;
                        }
                        found = true;
                        if let Terminator::Switch { value, .. } =
                            &prior.terminator
                        {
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
                                    &mut self.switch_inputs,
                                    &mut self.results,
                                    meter,
                                )?;
                                SourceWork::reserve(item.fields.len(), meter)?;
                                self.pending.push(SourceWork::SwitchSources {
                                    sources,
                                    goal,
                                    context: item.context,
                                    block: predecessor,
                                    target: item.block,
                                    fields: item.fields.clone(),
                                });
                                if fresh {
                                    SourceWork::reserve(0, meter)?;
                                    self.pending.push(SourceWork::Done {
                                        goal: sources,
                                    });
                                    SourceWork::reserve(0, meter)?;
                                    self.pending.push(SourceWork::Read {
                                        value: query,
                                        goal: sources,
                                    });
                                }
                                continue;
                            }
                        }

                        if matches!(prior.terminator, Terminator::Call { .. }) {
                            let mut safe = false;
                            for (call, value) in trace.calls.iter().enumerate()
                            {
                                meter.work(1)?;
                                if value.context == item.context
                                    && value.site == (context.body, predecessor)
                                {
                                    safe = trace.call_preserves_global(
                                        program,
                                        self.references,
                                        call,
                                        index,
                                        meter,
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
                                self.results[goal].complete = false;
                                continue;
                            }
                            if !safe {
                                SourceWork::emit(
                                    &mut self.pending,
                                    ValueSource::Data,
                                    &[],
                                    goal,
                                    meter,
                                )?;
                            }
                        } else if matches!(
                            prior.terminator,
                            Terminator::Test { .. }
                        ) {
                            if !trace.data_global(
                                program,
                                index,
                                &item.fields,
                                meter,
                            )? {
                                self.results[goal].complete = false;
                                continue;
                            }
                            SourceWork::emit(
                                &mut self.pending,
                                ValueSource::Data,
                                &[],
                                goal,
                                meter,
                            )?;
                        }
                        let default = if item.default.is_some()
                            && crate::vm::admission::reads_global(
                                None,
                                &prior.terminator,
                                index,
                                meter,
                            )? {
                            self.slot_paths.0 = true;
                            None
                        } else {
                            item.default
                        };
                        SourceWork::read(
                            &mut self.pending,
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
                        self.results[goal].complete = false;
                    }
                    return Ok(());
                }
                let value = trace
                    .machine
                    .map(|machine| {
                        trace.prepared.map_or_else(
                            || {
                                crate::vm::admission::known_global(
                                    machine, program, index, meter,
                                )
                            },
                            |prepared| {
                                prepared.known_global(
                                    machine, program, index, meter,
                                )
                            },
                        )
                    })
                    .transpose()?
                    .flatten();
                if let Some(value) = value {
                    crate::vm::admission::value_references(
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
                    if let Some(part) = item.default {
                        self.slot_paths.1 = true;
                        let owner =
                            trace.defaults.get_mut(part).ok_or_else(invalid)?;
                        if owner.global == Some(index)
                            && owner.context == Some(target)
                        {
                            owner.initializer_used = true;
                        }
                        let call = owner.call;
                        if trace.contexts[trace.calls[call].context]
                            .entered_by
                            .is_some()
                        {
                            trace.enter(
                                target,
                                EnteredBy::Call(call),
                                meter,
                            )?;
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
                        if matches!(
                            returned_block.terminator,
                            Terminator::Return
                        ) {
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
                } else if let Some((main, stores)) =
                    trace.stored_by_main(program, index, meter)?
                {
                    // Main stores this global on every path to its
                    // return and nothing else writes it, so after main
                    // returned the slot holds what main stored.
                    // `early_stored_read` refuses a reader that may run
                    // before, unless the read is data-only: that holds
                    // no code whenever it runs, and a slot without an
                    // initializer body runs none when read.
                    if !trace.data_global(
                        program,
                        index,
                        &item.fields,
                        meter,
                    )? {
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
                } else {
                    self.results[goal].complete = false;
                }
            }
            Operand::Hidden(_) => self.results[goal].complete = false,
            Operand::Local(local) => read_local(
                item,
                local,
                trace,
                (context, body, block),
                &mut self.pending,
                &mut self.results,
                &mut self.switch_inputs,
                &mut self.outcome_inputs,
            )?,
        }
        Ok(())
    }
}
