use SourceWork::{
    Admit, Done, Emit, FinishAdmission, FinishAdmitCapture, FinishAdmitJobs,
    FinishAdmitReceiver, FinishEntry, FinishReceiver, OutcomeSources,
    Preflight, PreflightSources, Read, Readiness, Receiver, ReceiverReads,
    SwitchSources,
};
mod admit;
mod emit;
mod local;
mod preflight;
mod read;
mod receivers;
mod sources;

#[cfg(test)]
use super::super::machine;
#[cfg(test)]
use super::flow::Feasible;
use super::guards::GuardSource;
use super::invalid;
#[cfg(test)]
use super::{ArgumentSource, Context};
use super::{
    CallableView, OperandUse, RunBound, RunError, RunMeter, Trace, ValueSource,
};
#[cfg(test)]
use crate::hir::owned::Forest;
use crate::meter::Locator;
#[cfg(test)]
use crate::value::Value;
use alloc::{rc::Rc, vec::Vec};

pub(super) enum SourceWork<'a> {
    Read {
        value: OperandUse,
        goal: usize,
    },
    Emit {
        source: ValueSource<'a>,
        fields: Vec<usize>,
        goal: usize,
    },
    Done {
        goal: usize,
    },
    Readiness {
        goal: usize,
        prior: usize,
    },
    SwitchSources {
        sources: usize,
        goal: usize,
        context: usize,
        block: usize,
        target: usize,
        fields: Vec<usize>,
    },
    OutcomeSources {
        sources: usize,
        goal: usize,
        context: usize,
        block: usize,
        statement: usize,
    },
    Preflight {
        source: ValueSource<'a>,
        goal: usize,
    },
    PreflightSources {
        sources: usize,
        goal: usize,
        allow_empty: bool,
    },
    Receiver {
        view: CallableView<'a>,
        count: usize,
        goal: usize,
    },
    ReceiverReads {
        view: CallableView<'a>,
        count: usize,
        goal: usize,
        arguments: Vec<usize>,
    },
    FinishReceiver {
        view: CallableView<'a>,
        count: usize,
        goal: usize,
        ready: usize,
    },
    FinishAdmitReceiver {
        value: AdmissionUse<'a>,
        jobs: Vec<GuardSource<'a>>,
        entry: usize,
        position: usize,
        receiver: usize,
    },
    FinishAdmission {
        goal: usize,
        callee: usize,
        value: OperandUse,
        part: usize,
        spot: usize,
    },
    FinishAdmitJobs {
        context: usize,
        goal: usize,
        argument: usize,
        source: ValueSource<'a>,
        jobs: Vec<GuardSource<'a>>,
        part: usize,
        fields: Vec<usize>,
    },
    Admit(AdmissionUse<'a>),
    FinishAdmitCapture {
        value: AdmissionUse<'a>,
        sources: usize,
    },
    FinishEntry {
        goal: usize,
        sources: usize,
        context: usize,
        entry: usize,
        fields: Vec<usize>,
    },
}

pub(super) struct AdmissionUse<'a> {
    pub(super) goal: usize,
    pub(super) original: ValueSource<'a>,
    pub(super) source: ValueSource<'a>,
    pub(super) spot: usize,
    pub(super) path: Vec<(usize, usize, usize)>,
    pub(super) value: OperandUse,
    pub(super) part: usize,
}
impl AdmissionUse<'_> {
    pub(super) fn copied(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        SourceWork::reserve(self.value.fields.len(), meter)?;
        meter.nodes(1)?;
        meter.edges(self.path.len())?;
        Ok(Self {
            goal: self.goal,
            original: self.original,
            source: self.source,
            spot: self.spot,
            path: self.path.clone(),
            value: self.value.clone(),
            part: self.part,
        })
    }
}

pub(super) struct SourceResult<'a> {
    pub(super) values: Vec<ValueSource<'a>>,
    pub(super) complete: bool,
    pub(super) done: bool,
}
impl SourceResult<'_> {
    /// Share a whole-operand sub-query within this worklist, preserving readiness.
    pub(super) fn query(
        query: &OperandUse,
        inputs: &mut Vec<(OperandUse, usize)>,
        results: &mut Vec<Self>,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, bool), RunError> {
        meter.work(
            u64::try_from(inputs.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some((_, result)) =
            inputs.iter().find(|(input, _)| input == query)
        {
            return Ok((*result, false));
        }
        meter.nodes(2)?;
        meter.edges(2)?;
        meter.edges(query.fields.len())?;
        meter.work(
            u64::try_from(query.fields.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        let result = results.len();
        results.push(Self {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        inputs.push((query.clone(), result));
        Ok((result, true))
    }
}

impl<'a> SourceWork<'a> {
    pub(super) fn outcome(
        pending: &mut Vec<Self>,
        inputs: &mut Vec<(OperandUse, usize)>,
        results: &mut Vec<SourceResult<'a>>,
        value: &OperandUse,
        copy: (usize, crate::mir::Operand),
        goal: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let query = OperandUse {
            default: None,
            context: value.context,
            block: value.block,
            before: copy.0,
            operand: copy.1,
            fields: Vec::new(),
        };
        let (sources, fresh) =
            SourceResult::query(&query, inputs, results, meter)?;
        Self::reserve(0, meter)?;
        pending.push(Self::OutcomeSources {
            sources,
            goal,
            context: value.context,
            block: value.block,
            statement: copy.0,
        });
        if fresh {
            Self::reserve(0, meter)?;
            pending.push(Self::Done { goal: sources });
            Self::reserve(0, meter)?;
            pending.push(Self::Read {
                value: query,
                goal: sources,
            });
        }
        Ok(())
    }

    /// Queue the sources a switch on the read operand gave to the arm
    /// from `predecessor` (block, its statement count) into the read's
    /// block, sharing one whole-operand query per switch.
    fn switch(
        pending: &mut Vec<Self>,
        inputs: &mut Vec<(OperandUse, usize)>,
        results: &mut Vec<SourceResult<'a>>,
        value: &OperandUse,
        predecessor: (usize, usize),
        goal: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let query = OperandUse {
            default: None,
            context: value.context,
            block: predecessor.0,
            before: predecessor.1,
            operand: value.operand,
            fields: Vec::new(),
        };
        let (sources, fresh) =
            SourceResult::query(&query, inputs, results, meter)?;
        Self::reserve(value.fields.len(), meter)?;
        pending.push(Self::SwitchSources {
            sources,
            goal,
            context: value.context,
            block: predecessor.0,
            target: value.block,
            fields: value.fields.clone(),
        });
        if fresh {
            Self::reserve(0, meter)?;
            pending.push(Self::Done { goal: sources });
            Self::reserve(0, meter)?;
            pending.push(Self::Read {
                value: query,
                goal: sources,
            });
        }
        Ok(())
    }

    pub(super) fn reserve(
        fields: usize,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        meter.nodes(1)?;
        meter.edges(
            fields
                .checked_add(1)
                .ok_or_else(|| meter.refuse(super::RunBound::Edges))?,
        )?;
        meter.work(
            u64::try_from(fields)
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        Ok(())
    }
    /// Queue a read of `operand` in `context` at `site` (block, before).
    pub(super) fn read(
        pending: &mut Vec<Self>,
        context: usize,
        site: (usize, usize),
        operand: crate::mir::Operand,
        demand: Demand<'_>,
        default: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        Self::reserve(demand.fields.len(), meter)?;
        pending.push(Self::Read {
            value: OperandUse {
                default,
                context,
                block: site.0,
                before: site.1,
                operand,
                fields: demand.fields.to_vec(),
            },
            goal: demand.goal,
        });
        Ok(())
    }
    pub(super) fn emit(
        pending: &mut Vec<Self>,
        source: ValueSource<'a>,
        fields: &[usize],
        goal: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        Self::reserve(fields.len(), meter)?;
        pending.push(Self::Emit {
            source,
            fields: fields.to_vec(),
            goal,
        });
        Ok(())
    }
}

impl<'a> Trace<'a> {
    pub(super) fn source_work(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        initial: SourceWork<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<SourceResult<'a>, RunError> {
        SourceRun::new(self, program, references, initial, meter)?.run()
    }
}

pub(super) struct SourceRun<'a, 't> {
    pub(super) trace: &'t mut Trace<'a>,
    pub(super) program: &'a crate::mir::Program,
    pub(super) references: &'t [(usize, usize)],
    pub(super) meter: &'t Rc<RunMeter>,
    pub(super) results: Vec<SourceResult<'a>>,
    pub(super) pending: Vec<SourceWork<'a>>,
    pub(super) visited: alloc::collections::VecDeque<(usize, OperandUse)>,
    pub(super) preflight: Vec<(ValueSource<'a>, usize)>,
    pub(super) receivers: Vec<(usize, usize, usize)>,
    pub(super) switch_inputs: Vec<(OperandUse, usize)>,
    pub(super) outcome_inputs: Vec<(OperandUse, usize)>,
    pub(super) slot_paths: (bool, bool),
}

impl<'a, 't> SourceRun<'a, 't> {
    fn new(
        trace: &'t mut Trace<'a>,
        program: &'a crate::mir::Program,
        references: &'t [(usize, usize)],
        initial: SourceWork<'a>,
        meter: &'t Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        meter.nodes(4)?;
        meter.edges(1)?;
        let results = alloc::vec![SourceResult {
            values: Vec::new(),
            complete: true,
            done: false
        }];
        let mut pending = Vec::new();
        let visited = alloc::collections::VecDeque::new();
        let preflight: Vec<(ValueSource<'a>, usize)> = Vec::new();
        let receivers: Vec<(usize, usize, usize)> = Vec::new();
        meter.nodes(1)?;
        let switch_inputs: Vec<(OperandUse, usize)> = Vec::new();
        meter.nodes(1)?;
        let outcome_inputs: Vec<(OperandUse, usize)> = Vec::new();
        // A default's global slot as (initialized by an earlier read, unset)
        // on some path; both mean no single slot state dominates the site.
        let slot_paths = (false, false);
        SourceWork::reserve(0, meter)?;
        pending.push(SourceWork::Done { goal: 0 });
        let extent = if let SourceWork::Read { value, .. } = &initial {
            value.fields.len()
        } else {
            0
        };
        SourceWork::reserve(extent, meter)?;
        pending.push(initial);
        Ok(Self {
            trace,
            program,
            references,
            meter,
            results,
            pending,
            visited,
            preflight,
            receivers,
            switch_inputs,
            outcome_inputs,
            slot_paths,
        })
    }

    fn readiness(&mut self, goal: usize, prior: usize) {
        self.results[goal].complete &=
            self.results[prior].done && self.results[prior].complete;
    }

    fn run(mut self) -> Result<SourceResult<'a>, RunError> {
        let meter = self.meter;
        while let Some(job) = self.pending.pop() {
            meter.work(1)?;
            job.dispatch(&mut self)?;
        }
        self.finish()
    }

    pub(super) fn finish(mut self) -> Result<SourceResult<'a>, RunError> {
        if !self.results[0].done {
            return Err(invalid());
        }
        if self.slot_paths.0 && self.slot_paths.1 {
            self.results[0].complete = false;
        }
        Ok(self.results.swap_remove(0))
    }
}

impl<'a> SourceWork<'a> {
    fn dispatch(self, run: &mut SourceRun<'a, '_>) -> Result<(), RunError> {
        match self {
            Done { goal } => run.results[goal].done = true,
            Readiness { goal, prior } => run.readiness(goal, prior),
            Receiver { view, count, goal } => {
                run.receiver(view, count, goal)?;
            }
            ReceiverReads {
                view,
                count,
                goal,
                arguments,
            } => run.receiver_reads(view, count, goal, arguments)?,
            FinishReceiver {
                view,
                count,
                goal,
                ready,
            } => run.finish_receiver(view, count, goal, ready)?,
            FinishAdmitReceiver {
                value,
                jobs,
                entry,
                position,
                receiver,
            } => run.finish_admit_receiver(
                value, jobs, entry, position, receiver,
            )?,
            OutcomeSources {
                sources,
                goal,
                context,
                block,
                statement,
            } => {
                run.outcome_sources(sources, goal, context, block, statement)?;
            }
            SwitchSources {
                sources,
                goal,
                context,
                block,
                target,
                fields,
            } => run.switch_sources(
                sources,
                goal,
                context,
                (block, target),
                &fields,
            )?,
            PreflightSources {
                sources,
                goal,
                allow_empty,
            } => run.preflight_sources(sources, goal, allow_empty)?,
            Preflight { source, goal } => run.preflight(source, goal)?,
            Emit {
                source,
                fields,
                goal,
            } => run.emit(source, fields, goal)?,
            FinishEntry {
                goal,
                sources,
                context,
                entry,
                fields,
            } => run.finish_entry(goal, sources, context, entry, &fields)?,
            FinishAdmission {
                goal,
                callee,
                value,
                part,
                spot,
            } => run.finish_admission(goal, callee, &value, part, spot)?,
            Admit(item) => run.admit(item)?,
            FinishAdmitCapture { value, sources } => {
                run.finish_admit_capture(&value, sources)?;
            }
            FinishAdmitJobs {
                context,
                goal,
                argument,
                source,
                jobs,
                part,
                fields,
            } => run.finish_admit_jobs(
                context,
                (goal, argument),
                source,
                jobs,
                part,
                &fields,
            )?,
            Read { value, goal } => run.read(value, goal)?,
        }
        Ok(())
    }
}

/// The projection a queued source work reads and the result it feeds.
#[derive(Clone, Copy)]
pub(super) struct Demand<'f> {
    pub(super) fields: &'f [usize],
    pub(super) goal: usize,
}

impl<'a> Trace<'a> {
    pub(super) fn preflight_source(
        &mut self,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        Ok(self
            .source_work(
                program,
                references,
                SourceWork::Preflight { source, goal: 0 },
                meter,
            )?
            .complete)
    }
    pub(super) fn return_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        self.return_fields(program, references, context, &[], meter)
    }
    pub(super) fn return_fields(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        let body = self
            .contexts
            .get(context)
            .ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?
            .body;
        meter.nodes(1)?;
        let mut values = Vec::new();
        let mut complete = true;
        let mut found = false;
        for &(current, block) in references {
            meter.work(1)?;
            if current != body || !self.contexts[context].feasible.block(block)
            {
                continue;
            }
            let current = program
                .bodies
                .get(body)
                .and_then(|body| body.blocks.get(block))
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                })?;
            if !matches!(current.terminator, crate::mir::Terminator::Return) {
                continue;
            }
            found = true;
            let (sources, ready) = self.sources(
                program,
                references,
                OperandUse {
                    default: None,
                    context,
                    block,
                    before: current.statements.len(),
                    operand: crate::mir::Operand::Local(0),
                    fields: {
                        meter.edges(fields.len())?;
                        meter.work(
                            u64::try_from(fields.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        fields.to_vec()
                    },
                },
                meter,
            )?;
            complete &= ready;
            for source in sources {
                meter.work(
                    u64::try_from(values.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if !values.contains(&source) {
                    meter.edges(1)?;
                    values.push(source);
                }
            }
        }
        Ok((values, complete && found))
    }
    /// A single source worklist keeps complete callee sets before forwarding
    /// neutral admission arguments. Unsupported transformations remain incomplete.
    pub(super) fn sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        query: OperandUse,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        let result = self.source_work(
            program,
            references,
            SourceWork::Read {
                value: query,
                goal: 0,
            },
            meter,
        )?;
        Ok((result.values, result.complete))
    }
}
#[cfg(test)]
pub(super) fn borrowed_values<'a>(
    program: &'a crate::mir::Program,
    body_index: usize,
    query: OperandUse,
    origin: Option<&'a Value>,
    references: &[(usize, usize)],
    meter: &Rc<RunMeter>,
) -> Result<Vec<&'a Value>, RunError> {
    let mut arguments = Vec::new();
    if let Some(Value::Function(closure)) = origin {
        meter.nodes(1)?;
        meter.edges(closure.filled.len())?;
        for value in &closure.filled {
            meter.nodes(1)?;
            meter.edges(1)?;
            arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                ValueSource::Value(value)
            ])));
        }
    }
    let mut trace = Trace {
        predecessors: None,
        program,
        contexts: alloc::vec![Context {
            entered_by: None,
            returned_complete: false,
            outcome_copies: core::cell::RefCell::default(),
            feasible: Rc::new(Feasible::build(
                program,
                &[],
                &[],
                body_index,
                None,
                meter
            )?),
            body: body_index,
            meanings: Rc::new(Forest::default()),
            origin: origin.map(ValueSource::Value),
            arguments
        }],
        calls: Vec::new(),
        views: Vec::new(),
        guard_entries: Vec::new(),
        outputs: Vec::new(),
        mapped_outputs: Vec::new(),
        defaults: Vec::new(),
        shapes: &[],
        machine: None,
        prepared: None,
        facts: None,
        prelude: machine::checked_prelude(&program.tables.borrow(), meter)?,
        input: None,
        input_complete: true,
        roots: Vec::new(),
        global_entries: Vec::new(),
        unmodeled: Vec::new(),
        unadmitted: Vec::new(),
        applied: Vec::new(),
        stored_reads: Vec::new(),
        preflight_values: Vec::new(),
        stored_roots: Vec::new(),
    };
    let (sources, _complete) =
        trace.sources(program, references, query, meter)?;
    Ok(sources
        .into_iter()
        .filter_map(|source| {
            if let ValueSource::Value(value) = source {
                Some(value)
            } else {
                None
            }
        })
        .collect())
}
