use super::super::ArgumentSource;
use super::invalid;
use super::{
    AdmissionUse, CallableView, Demand, GuardSource, RunBound, RunError,
    SourceResult, SourceRun, SourceWork, Trace, ValueSource,
};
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
            || crate::admission::machine::primitive_local(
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
