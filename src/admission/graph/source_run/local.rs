use super::super::{AggregateKind, ArgumentSource, Context, Predecessors};
use super::invalid;
use super::{
    Demand, OperandUse, RunError, RunMeter, SourceResult, SourceWork, Trace,
    ValueSource,
};
use crate::{
    ir,
    mir::{self, Operand, Rvalue, Statement, Terminator},
};
use alloc::{rc::Rc, vec::Vec};

impl<'a> Trace<'a> {
    #[expect(
        clippy::too_many_lines,
        reason = "the source interpreter: resolve local definitions and predecessor sources"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn read_local(
        &self,
        (mut item, local, goal): (OperandUse, usize, usize),
        (context, body, block): (&Context<'a>, &mir::Body, &mir::Block),
        (program, references, meter): (
            &'a mir::Program,
            &[(usize, usize)],
            &Rc<RunMeter>,
        ),
        (pending, results): (
            &mut Vec<SourceWork<'a>>,
            &mut Vec<SourceResult<'a>>,
        ),
        switch_inputs: &mut Vec<(OperandUse, usize)>,
        outcome_inputs: &mut Vec<(OperandUse, usize)>,
    ) -> Result<(), RunError> {
        if local >= body.locals.len() {
            return Err(invalid());
        }
        let mut defined = false;
        for index in (0..item.before).rev() {
            meter.work(1)?;
            match &block.statements[index] {
                Statement::Assign(target, value) if *target == local => {
                    defined = true;
                    match value {
                        Rvalue::Use(operand) => {
                            let site = (context.body, item.block, index);
                            let copied =
                                crate::vm::admission::outcome_passthrough(
                                    program, site, meter,
                                )?
                                .is_some();
                            if copied {
                                let _schema = self.outcome_schema(
                                    item.context,
                                    item.block,
                                    index,
                                    program,
                                    meter,
                                )?;
                                if item.fields.is_empty() {
                                    SourceWork::outcome(
                                        pending,
                                        outcome_inputs,
                                        results,
                                        &item,
                                        (index, *operand),
                                        goal,
                                        meter,
                                    )?;
                                    break;
                                }
                            }
                            SourceWork::read(
                                pending,
                                item.context,
                                (item.block, index),
                                *operand,
                                Demand {
                                    fields: &item.fields,
                                    goal,
                                },
                                None,
                                meter,
                            )?;
                        }
                        Rvalue::Field(operand, field) => {
                            meter.edges(1)?;
                            item.fields.push(*field);
                            SourceWork::read(
                                pending,
                                item.context,
                                (item.block, index),
                                *operand,
                                Demand {
                                    fields: &item.fields,
                                    goal,
                                },
                                None,
                                meter,
                            )?;
                        }
                        value
                            if item.fields.is_empty()
                                && AggregateKind::of(value).is_some() =>
                        {
                            SourceWork::emit(
                                pending,
                                ValueSource::Aggregate {
                                    kind: AggregateKind::of(value)
                                        .expect("matched actual aggregate"),
                                    context: item.context,
                                    block: item.block,
                                    statement: index,
                                },
                                &[],
                                goal,
                                meter,
                            )?;
                        }
                        Rvalue::Tuple(parts)
                        | Rvalue::Array(parts)
                        | Rvalue::Construct { fields: parts, .. } => {
                            if let Some(field) = item.fields.pop() {
                                if let Some(operand) = parts.get(field) {
                                    SourceWork::read(
                                        pending,
                                        item.context,
                                        (item.block, index),
                                        *operand,
                                        Demand {
                                            fields: &item.fields,
                                            goal,
                                        },
                                        None,
                                        meter,
                                    )?;
                                } else {
                                    results[goal].complete = false;
                                }
                            } else {
                                results[goal].complete = false;
                            }
                        }
                        Rvalue::Repeat { value, length } => {
                            if let Some(field) = item.fields.pop() {
                                let length =
                                    crate::vm::admission::repeat_length(
                                        length,
                                        &context.meanings.0,
                                        meter,
                                    )?;
                                if length.is_none() {
                                    results[goal].complete = false;
                                }
                                if length.is_none_or(|length| {
                                    u64::try_from(field)
                                        .is_ok_and(|field| field < length)
                                }) {
                                    SourceWork::read(
                                        pending,
                                        item.context,
                                        (item.block, index),
                                        *value,
                                        Demand {
                                            fields: &item.fields,
                                            goal,
                                        },
                                        None,
                                        meter,
                                    )?;
                                } else {
                                    results[goal].complete = false;
                                }
                            } else {
                                results[goal].complete = false;
                            }
                        }
                        Rvalue::Wrap { value, .. } => {
                            if item.fields.pop() == Some(0) {
                                SourceWork::read(
                                    pending,
                                    item.context,
                                    (item.block, index),
                                    *value,
                                    Demand {
                                        fields: &item.fields,
                                        goal,
                                    },
                                    None,
                                    meter,
                                )?;
                            } else {
                                results[goal].complete = false;
                            }
                        }
                        Rvalue::Pack { value, .. } => {
                            if item.fields.pop().is_some() {
                                SourceWork::read(
                                    pending,
                                    item.context,
                                    (item.block, index),
                                    *value,
                                    Demand {
                                        fields: &item.fields,
                                        goal,
                                    },
                                    None,
                                    meter,
                                )?;
                            } else {
                                results[goal].complete = false;
                            }
                        }
                        Rvalue::Closure { .. } if item.fields.is_empty() => {
                            SourceWork::emit(
                                pending,
                                ValueSource::Closure {
                                    context: item.context,
                                    block: item.block,
                                    statement: index,
                                },
                                &[],
                                goal,
                                meter,
                            )?;
                        }
                        Rvalue::Admit { values, spot } => {
                            if let Some(part) = item.fields.pop() {
                                if part > 1 {
                                    return Err(invalid());
                                }
                                let operand = values[1];
                                meter.nodes(2)?;
                                meter.edges(1)?;
                                let callee = results.len();
                                results.push(SourceResult {
                                    values: Vec::new(),
                                    complete: true,
                                    done: false,
                                });
                                SourceWork::reserve(0, meter)?;
                                pending.push(SourceWork::FinishAdmission {
                                    goal,
                                    callee,
                                    value: OperandUse {
                                        default: None,
                                        context: item.context,
                                        block: item.block,
                                        before: index,
                                        operand,
                                        fields: core::mem::take(
                                            &mut item.fields,
                                        ),
                                    },
                                    part,
                                    spot: *spot,
                                });
                                SourceWork::reserve(0, meter)?;
                                pending.push(SourceWork::Done { goal: callee });
                                SourceWork::read(
                                    pending,
                                    item.context,
                                    (item.block, index),
                                    values[0],
                                    Demand {
                                        fields: &[],
                                        goal: callee,
                                    },
                                    None,
                                    meter,
                                )?;
                            } else {
                                results[goal].complete = false;
                            }
                        }
                        // A cast, conversion or length making a
                        // data-only value: `Data`.
                        Rvalue::Cast { .. }
                        | Rvalue::Convert { .. }
                        | Rvalue::Length(_) => {
                            let ty = crate::vm::admission::local_context(
                                program,
                                self.shapes,
                                context.body,
                                local,
                                &context.meanings.0,
                                meter,
                            )?;
                            if self.projected_data_only(
                                program,
                                ty.0.first().ok_or_else(invalid)?,
                                &item.fields,
                                meter,
                            )? {
                                SourceWork::emit(
                                    pending,
                                    ValueSource::Data,
                                    &[],
                                    goal,
                                    meter,
                                )?;
                            } else {
                                results[goal].complete = false;
                            }
                        }
                        _ => results[goal].complete = false,
                    }
                    break;
                }
                Statement::Enter {
                    entry,
                    value: Operand::Local(target),
                } if *target == local => {
                    // An entry that is not a function contract
                    // tests the value and never replaces it, so
                    // the source is the value before it. Only at
                    // a data-only local, which holds no callable
                    // an entry could be misapplied to.
                    let contract = matches!(
                        program
                            .tables
                            .borrow()
                            .entries
                            .get(*entry)
                            .map(|entry| &entry.predicate),
                        Some(ir::Predicate::Function { .. }) | None
                    );
                    if !contract
                        && self.data_only(
                            program,
                            &body.locals[local].ty,
                            meter,
                        )?
                    {
                        continue;
                    }
                    defined = true;
                    let tables = program.tables.borrow();
                    let entry_value =
                        tables.entries.get(*entry).ok_or_else(invalid)?;
                    if matches!(
                        entry_value.predicate,
                        ir::Predicate::Function { .. }
                    ) {
                        meter.nodes(2)?;
                        meter.edges(1)?;
                        let sources = results.len();
                        results.push(SourceResult {
                            values: Vec::new(),
                            complete: true,
                            done: false,
                        });
                        SourceWork::reserve(item.fields.len(), meter)?;
                        pending.push(SourceWork::FinishEntry {
                            goal,
                            sources,
                            context: item.context,
                            entry: *entry,
                            fields: core::mem::take(&mut item.fields),
                        });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done { goal: sources });
                        SourceWork::read(
                            pending,
                            item.context,
                            (item.block, index),
                            item.operand,
                            Demand {
                                fields: &[],
                                goal: sources,
                            },
                            None,
                            meter,
                        )?;
                    } else {
                        results[goal].complete = false;
                    }
                    break;
                }
                _ => (),
            }
        }
        if !defined {
            for predecessor in Predecessors::get(
                self.predecessors.as_ref(),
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
                if matches!(prior.terminator,Terminator::Call {dest,..} if dest==local)
                {
                    let mut targets = false;
                    let mut scalar = None;
                    let mut data = None;
                    for call in &self.calls {
                        meter.work(1)?;
                        if call.context != item.context
                            || call.site != (context.body, predecessor)
                        {
                            continue;
                        }
                        if !call.complete {
                            results[goal].complete = false;
                        }
                        // A complete call answering a primitive
                        // scalar (a native, a host reply, a
                        // comparison), or the read projecting
                        // one out of its result, needs no value
                        // source, as a constant does not. A
                        // generic result is read at the
                        // destination's type in this context.
                        if call.complete && scalar.is_none() {
                            let mut primitive = self.projected_primitive(
                                program,
                                call.shape.result(),
                                &item.fields,
                                meter,
                            )?;
                            if !primitive {
                                let local_type =
                                    crate::vm::admission::local_context(
                                        program,
                                        self.shapes,
                                        context.body,
                                        local,
                                        &context.meanings.0,
                                        meter,
                                    )?;
                                primitive = self.projected_primitive(
                                    program,
                                    local_type.0.first().ok_or_else(invalid)?,
                                    &item.fields,
                                    meter,
                                )?;
                            }
                            scalar = Some(primitive);
                        }
                        targets |= call.complete && scalar == Some(true);
                        // A complete call with no modeled result
                        // (a Host reply, a native's output)
                        // answering data-only values: they hold
                        // no callable, and a native walking them
                        // enters its callback with `Data`.
                        if call.complete
                            && call.results.is_empty()
                            && scalar == Some(false)
                        {
                            if data.is_none() {
                                let mut found = self.projected_data_only(
                                    program,
                                    call.shape.result(),
                                    &item.fields,
                                    meter,
                                )?;
                                if !found {
                                    let local_type =
                                        crate::vm::admission::local_context(
                                            program,
                                            self.shapes,
                                            context.body,
                                            local,
                                            &context.meanings.0,
                                            meter,
                                        )?;
                                    found = self.projected_data_only(
                                        program,
                                        local_type
                                            .0
                                            .first()
                                            .ok_or_else(invalid)?,
                                        &item.fields,
                                        meter,
                                    )?;
                                }
                                // A native may fold an argument
                                // of a written meaning through
                                // its `Items` implementation,
                                // which the graph does not model.
                                if found
                                    && !matches!(
                                        prior.terminator,
                                        Terminator::Call {
                                            callee: crate::mir::Callee::Host(_),
                                            ..
                                        }
                                    )
                                {
                                    found = Trace::prelude_arguments(
                                        program,
                                        call.shape.parameters(),
                                        meter,
                                    )?;
                                }
                                data = Some(found);
                            }
                            if data == Some(true) {
                                targets = true;
                                SourceWork::emit(
                                    pending,
                                    ValueSource::Data,
                                    &[],
                                    goal,
                                    meter,
                                )?;
                            }
                        }
                        // A callable a Host reply carries is
                        // traced and bound by the reply gate
                        // before it is delivered: no code here.
                        // Only an all-primitive reply part has
                        // no other source.
                        if matches!(
                            prior.terminator,
                            Terminator::Call {
                                callee: crate::mir::Callee::Host(_),
                                ..
                            }
                        ) && call.complete
                            && self.reply_part_gated(
                                program,
                                call.shape.result(),
                                &item.fields,
                                meter,
                            )?
                        {
                            targets = true;
                        }
                        for result in &call.results {
                            targets = true;
                            meter.work(1)?;
                            results[goal].complete &= self.emit_completed(
                                *result,
                                Demand {
                                    fields: &item.fields,
                                    goal,
                                },
                                pending,
                                program,
                                references,
                                meter,
                            )?;
                        }
                    }
                    if !targets {
                        results[goal].complete = false;
                    }
                } else {
                    SourceWork::read(
                        pending,
                        item.context,
                        (predecessor, prior.statements.len()),
                        item.operand,
                        Demand {
                            fields: &item.fields,
                            goal,
                        },
                        None,
                        meter,
                    )?;
                }
            }
            if item.block == 0 && local > 0 {
                match context.arguments.get(local - 1).and_then(Option::as_ref)
                {
                    Some(ArgumentSource::Operand(source)) => {
                        SourceWork::read(
                            pending,
                            source.context,
                            (source.block, source.before),
                            source.operand,
                            Demand {
                                fields: &item.fields,
                                goal,
                            },
                            None,
                            meter,
                        )?;
                    }
                    Some(ArgumentSource::Sources(sources))
                        if !sources.is_empty() =>
                    {
                        for source in sources {
                            meter.work(1)?;
                            SourceWork::emit(
                                pending,
                                *source,
                                &item.fields,
                                goal,
                                meter,
                            )?;
                        }
                    }
                    _ => {
                        // A data-only parameter with no source
                        // holds no callable: `Data`.
                        if self.data_local(
                            program,
                            (context.body, local),
                            &context.meanings.0,
                            &item.fields,
                            meter,
                        )? {
                            SourceWork::emit(
                                pending,
                                ValueSource::Data,
                                &[],
                                goal,
                                meter,
                            )?;
                        } else if !item.fields.is_empty()
                            || !crate::vm::admission::primitive_local(
                                program,
                                self.shapes,
                                context.body,
                                local,
                                &context.meanings.0,
                                &self.prelude,
                                meter,
                            )?
                        {
                            results[goal].complete = false;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}
