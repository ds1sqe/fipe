use super::super::super::machine;
use super::super::AggregateKind;
use super::super::ArgumentSource;
use super::invalid;
use super::{
    AdmissionUse, CallableView, Demand, GuardSource, RunBound, RunError,
    SourceResult, SourceRun, SourceWork, Trace, ValueSource,
};
use crate::meter::{Locator, RunMeter};
use crate::value::Value;
use alloc::rc::Rc;
use alloc::vec::Vec;

impl<'a> SourceRun<'a, '_> {
    pub(in super::super) fn receiver(
        &mut self,
        mut view: CallableView<'a>,
        count: usize,
        goal: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let body = trace.view_body(&view, program)?;
        if count > program.bodies[body].arity {
            return Err(invalid());
        }
        let canonical = trace.insert_view(view, meter)?;
        meter.work(
            u64::try_from(self.receivers.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some((_, _, prior)) = self
            .receivers
            .iter()
            .find(|(index, extent, _)| *index == canonical && *extent == count)
        {
            let prior = *prior;
            return self.reuse_receiver(prior, goal);
        }
        meter.edges(1)?;
        self.receivers.push((canonical, count, goal));
        view = self.trace.views[canonical].copied(meter)?;
        meter.nodes(1)?;
        meter.edges(count)?;
        let mut arguments = Vec::new();
        let before = self.pending.len();
        if view.arguments.len() < count {
            let growth = count - view.arguments.len();
            meter.edges(growth)?;
            meter.work(
                u64::try_from(growth)
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            view.arguments.resize_with(count, || None);
        }
        for index in 0..count {
            meter.work(1)?;
            meter.nodes(2)?;
            meter.edges(1)?;
            let child = self.results.len();
            arguments.push(child);
            match view.arguments[index].take() {
                Some(ArgumentSource::Operand(query)) => {
                    self.schedule_receiver_operand(query, child)?;
                }
                source => {
                    self.resolve_receiver_argument(source, &view, body, index)?;
                }
            }
        }
        SourceWork::reserve(0, meter)?;
        meter.work(
            u64::try_from(self.pending.len() - before)
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        self.pending.insert(
            before,
            SourceWork::ReceiverReads {
                view,
                count,
                goal,
                arguments,
            },
        );
        Ok(())
    }

    pub(in super::super) fn receiver_reads(
        &mut self,
        mut view: CallableView<'a>,
        count: usize,
        goal: usize,
        arguments: Vec<usize>,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        meter.nodes(2)?;
        meter.edges(1)?;
        let ready = self.results.len();
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        let before = self.pending.len();
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: ready });
        for (index, child) in arguments.into_iter().enumerate() {
            meter.work(1)?;
            self.results[ready].complete &=
                self.results[child].done && self.results[child].complete;
            let values = core::mem::take(&mut self.results[child].values);
            for source in &values {
                SourceWork::reserve(0, meter)?;
                self.pending.push(SourceWork::Preflight {
                    source: *source,
                    goal: ready,
                });
            }
            view.arguments[index] =
                (!values.is_empty()).then_some(ArgumentSource::Sources(values));
        }
        SourceWork::reserve(0, meter)?;
        meter.work(
            u64::try_from(self.pending.len() - before)
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        self.pending.insert(
            before,
            SourceWork::FinishReceiver {
                view,
                count,
                goal,
                ready,
            },
        );
        Ok(())
    }

    pub(in super::super) fn finish_receiver(
        &mut self,
        mut view: CallableView<'a>,
        count: usize,
        goal: usize,
        ready: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if !self.results[ready].done || !self.results[ready].complete {
            self.results[goal].complete = false;
            return Ok(());
        }
        match trace.open_resolved_receiver(&mut view, count, program, meter)? {
            Some(true) => {
                let view = trace.insert_view(view, meter)?;
                meter.edges(1)?;
                self.results[goal].values.push(ValueSource::View(view));
            }
            Some(false) => (),
            None => self.results[goal].complete = false,
        }
        Ok(())
    }

    pub(in super::super) fn finish_admit_receiver(
        &mut self,
        mut value: AdmissionUse<'a>,
        jobs: Vec<GuardSource<'a>>,
        entry: usize,
        position: usize,
        receiver: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let goal = value.goal;
        if !self.results[receiver].done || !self.results[receiver].complete {
            self.results[goal].complete = false;
            return Ok(());
        }
        let Some(source) = self.results[receiver].values.first().copied()
        else {
            if value.part == 0 {
                SourceWork::emit(
                    &mut self.pending,
                    value.original,
                    &value.value.fields,
                    goal,
                    meter,
                )?;
            } else {
                SourceWork::read(
                    &mut self.pending,
                    value.value.context,
                    (value.value.block, value.value.before),
                    value.value.operand,
                    Demand {
                        fields: &value.value.fields,
                        goal,
                    },
                    None,
                    meter,
                )?;
            }
            return Ok(());
        };
        let mut view = trace
            .view_state(source, program, trace.shapes, meter)?
            .ok_or_else(invalid)?;
        meter.work(
            u64::try_from(view.guards.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        view.guards.retain(|guard| {
            Trace::guard_entry(guard.root) != entry || guard.spot != position
        });
        let mut source = ValueSource::View(trace.insert_view(view, meter)?);
        for (parent, capture, _) in value.path.drain(..).rev() {
            let mut view = trace
                .view_state(
                    ValueSource::View(parent),
                    program,
                    trace.shapes,
                    meter,
                )?
                .ok_or_else(invalid)?;
            Trace::replace_capture(&mut view, capture, source, meter)?;
            source = ValueSource::View(trace.insert_view(view, meter)?);
        }
        meter.nodes(2)?;
        meter.edges(1)?;
        let argument = self.results.len();
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        SourceWork::reserve(value.value.fields.len(), meter)?;
        self.pending.push(SourceWork::FinishAdmitJobs {
            context: value.value.context,
            goal,
            argument,
            source,
            jobs,
            part: value.part,
            fields: value.value.fields,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: argument });
        SourceWork::read(
            &mut self.pending,
            value.value.context,
            (value.value.block, value.value.before),
            value.value.operand,
            Demand {
                fields: &[],
                goal: argument,
            },
            None,
            meter,
        )?;
        Ok(())
    }

    fn reuse_receiver(
        &mut self,
        prior: usize,
        goal: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        let ready = self.results[prior].done && self.results[prior].complete;
        self.results[goal].complete &= ready;
        let count = self.results[prior].values.len();
        meter.edges(count)?;
        meter.work(
            u64::try_from(count).map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        for index in 0..count {
            let value = self.results[prior].values[index];
            self.results[goal].values.push(value);
        }
        Ok(())
    }

    fn schedule_receiver_operand(
        &mut self,
        query: super::OperandUse,
        child: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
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

    fn resolve_receiver_argument(
        &mut self,
        source: Option<ArgumentSource<'a>>,
        view: &CallableView<'a>,
        body: usize,
        index: usize,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let mut values = match source {
            Some(ArgumentSource::Sources(values)) => values,
            _ => Vec::new(),
        };
        let mut complete = !values.is_empty()
            || crate::admit::machine::primitive_local(
                program,
                trace.shapes,
                body,
                index + 1,
                &view.meanings.0,
                &trace.prelude,
                meter,
            )?;
        if !complete
            && trace.data_local(
                program,
                (body, index + 1),
                &view.meanings.0,
                &[],
                meter,
            )?
        {
            meter.edges(1)?;
            values.push(ValueSource::Data);
            complete = true;
        }
        self.results.push(SourceResult {
            values,
            complete,
            done: true,
        });
        Ok(())
    }
}

impl<'a> Trace<'a> {
    pub(in super::super) fn open_receiver(
        &mut self,
        view: &mut CallableView<'a>,
        count: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<bool>, RunError> {
        let body = self.view_body(view, program)?;
        if program
            .receiver_contexts
            .get(body)
            .and_then(Option::as_ref)
            .is_none()
        {
            return Ok(Some(true));
        }
        let copied = view.copied(meter)?;
        let result = self.source_work(
            program,
            references,
            SourceWork::Receiver {
                view: copied,
                count,
                goal: 0,
            },
            meter,
        )?;
        if !result.complete {
            return Ok(None);
        }
        let Some(source) = result.values.first() else {
            return Ok(Some(false));
        };
        let ValueSource::View(index) = source else {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        };
        *view = self
            .views
            .get(*index)
            .ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?
            .copied(meter)?;
        Ok(Some(true))
    }
    /// Open a resolved receiver as the VM's `admit_receiver_only` does. For a
    /// full comparison pair, keep only the paired operand sources that enter
    /// this row, each opened against its receiver; `Some(false)` when none do.
    pub(in super::super) fn open_resolved_receiver(
        &self,
        view: &mut CallableView<'a>,
        count: usize,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<bool>, RunError> {
        let body = self.view_body(view, program)?;
        let Some(context) =
            program.receiver_contexts.get(body).and_then(Option::as_ref)
        else {
            return Ok(Some(true));
        };
        if count > program.bodies[body].arity {
            return Err(invalid());
        }
        if count == 0 {
            return Ok(Some(true));
        }
        // A primitive scalar receiver is never a package, and its paired
        // operand shares that type: there is nothing to open.
        if machine::primitive_local(
            program,
            self.shapes,
            body,
            1,
            &view.meanings.0,
            &self.prelude,
            meter,
        )? {
            return Ok(Some(true));
        }
        let paired = context.comparison
            != crate::mir::ReceiverComparison::Other
            && count > 1;
        if paired && count != 2 {
            return Ok(None);
        }
        meter.nodes(1)?;
        meter.edges(count)?;
        let Some(ArgumentSource::Sources(sources)) =
            view.arguments.first().and_then(Option::as_ref)
        else {
            return Ok(None);
        };
        meter.work(
            u64::try_from(sources.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        // The receiver is either constructed here, which is never a package,
        // or exactly one actual value.
        let receiver = match sources.as_slice() {
            [ValueSource::Value(value)] => Some(*value),
            _ if !sources.is_empty()
                && sources.iter().all(|source| {
                    matches!(source, ValueSource::Aggregate { kind, .. }
                        if *kind != AggregateKind::Pack)
                }) =>
            {
                if !self.constructed_fit(sources, body, view, program, meter)? {
                    return Ok(None);
                }
                None
            }
            _ => return Ok(None),
        };
        if !paired {
            let Some(receiver) = receiver else {
                return Ok(Some(true));
            };
            return Ok(Some(open_single_receiver(
                view, body, receiver, program, meter,
            )?));
        }
        let Some(ArgumentSource::Sources(others)) =
            view.arguments.get(1).and_then(Option::as_ref)
        else {
            return Ok(None);
        };
        meter.work(
            u64::try_from(others.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        meter.nodes(1)?;
        meter.edges(others.len())?;
        let Some((opened_receiver, kept)) = self.pair_operands(
            receiver,
            others.clone(),
            body,
            view,
            program,
            meter,
        )?
        else {
            return Ok(None);
        };
        if kept.is_empty() {
            return Ok(Some(false));
        }
        if let Some(opened) = opened_receiver {
            meter.nodes(1)?;
            meter.edges(1)?;
            view.arguments[0] =
                Some(ArgumentSource::Sources(alloc::vec![ValueSource::Value(
                    opened
                )]));
        }
        meter.nodes(1)?;
        meter.edges(kept.len())?;
        view.arguments[1] = Some(ArgumentSource::Sources(kept));
        Ok(Some(true))
    }
    /// Whether every receiver source constructed at the call fits the row.
    fn constructed_fit(
        &self,
        sources: &[ValueSource<'a>],
        body: usize,
        view: &CallableView<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        for source in sources {
            meter.work(1)?;
            if !self.constructed_fits(source, body, view, program, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    /// The paired operand sources that enter this row, with the receiver as
    /// the last opened pair left it; `None` for an operand the graph does not
    /// model.
    fn pair_operands(
        &self,
        receiver: Option<&'a Value>,
        others: Vec<ValueSource<'a>>,
        body: usize,
        view: &CallableView<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<PairedOperands<'a>>, RunError> {
        let mut opened_receiver = None;
        let mut kept = Vec::new();
        for other in others {
            meter.work(1)?;
            match (receiver, other) {
                (_, ValueSource::Aggregate { kind, .. })
                    if kind != AggregateKind::Pack =>
                {
                    // A constructed operand of another meaning compares false
                    // (eq) or faults (cmp); neither enters this row.
                    if self
                        .constructed_fits(&other, body, view, program, meter)?
                    {
                        kept.push(other);
                    }
                }
                (Some(value), ValueSource::Value(other)) => {
                    if let Some(pair) = open_pair(
                        program,
                        body,
                        &view.meanings.0,
                        (value, other),
                        meter,
                    )? {
                        opened_receiver = Some(pair.0);
                        kept.push(ValueSource::Value(pair.1));
                    }
                }
                (None, ValueSource::Value(other)) => {
                    if let Some(opened) = machine::constructed_pair(
                        program,
                        body,
                        &view.meanings.0,
                        other,
                        meter,
                    )? {
                        kept.push(ValueSource::Value(opened));
                    }
                }
                _ => return Ok(None),
            }
        }
        Ok(Some((opened_receiver, kept)))
    }
    /// Whether a receiver or paired operand constructed at the call has the
    /// selected row's receiver type; a tuple or array is typed by its place.
    fn constructed_fits(
        &self,
        source: &ValueSource<'a>,
        body: usize,
        view: &CallableView<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let ValueSource::Aggregate {
            kind,
            context,
            block,
            statement,
        } = *source
        else {
            return Ok(false);
        };
        if kind != AggregateKind::Record {
            return Ok(kind != AggregateKind::Pack);
        }
        let parent = self.contexts.get(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        machine::constructed_receiver(
            program,
            self.shapes,
            (parent.body, block, statement),
            &parent.meanings.0,
            body,
            &view.meanings.0,
            meter,
        )
    }
}

/// The kept operand sources of a comparison pair, with the receiver as the
/// last opened pair left it.
type PairedOperands<'a> = (Option<&'a Value>, Vec<ValueSource<'a>>);

/// Write a lone receiver's openings into the view's arguments; `false` when
/// it does not open.
fn open_single_receiver<'a>(
    view: &mut CallableView<'a>,
    body: usize,
    receiver: &'a Value,
    program: &'a crate::mir::Program,
    meter: &Rc<RunMeter>,
) -> Result<bool, RunError> {
    let Some(opened) = machine::receiver_openings(
        program,
        body,
        &view.meanings.0,
        &[receiver],
        meter,
    )?
    else {
        return Ok(false);
    };
    for (index, value) in opened {
        let target = view.arguments.get_mut(index).ok_or_else(invalid)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        *target =
            Some(ArgumentSource::Sources(alloc::vec![ValueSource::Value(
                value
            )]));
    }
    Ok(true)
}

/// A receiver and operand value opened together; `None` when they do not
/// open.
fn open_pair<'a>(
    program: &crate::mir::Program,
    body: usize,
    meanings: &[crate::hir::Type],
    (value, other): (&'a Value, &'a Value),
    meter: &Rc<RunMeter>,
) -> Result<Option<(&'a Value, &'a Value)>, RunError> {
    let Some(opened) = machine::receiver_openings(
        program,
        body,
        meanings,
        &[value, other],
        meter,
    )?
    else {
        return Ok(None);
    };
    let mut pair = (value, other);
    for (index, opened) in opened {
        meter.work(1)?;
        match index {
            0 => pair.0 = opened,
            1 => pair.1 = opened,
            _ => return Err(invalid()),
        }
    }
    Ok(Some(pair))
}
