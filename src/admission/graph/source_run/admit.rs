use super::super::ArgumentSource;
use super::invalid;
use super::{
    AdmissionUse, Demand, GuardSource, OperandUse, RunBound, RunError,
    SourceResult, SourceRun, SourceWork, ValueSource,
};
use alloc::vec::Vec;

impl<'a> SourceRun<'a, '_> {
    pub(in super::super) fn finish_admission(
        &mut self,
        goal: usize,
        callee: usize,
        value: &OperandUse,
        part: usize,
        spot: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        // A complete callee without values is a callable a Host
        // reply carries, gated when it arrives: nothing to admit.
        if !self.results[callee].done || !self.results[callee].complete {
            self.results[goal].complete = false;
        }
        for index in 0..self.results[callee].values.len() {
            meter.work(1)?;
            let source = self.results[callee].values[index];
            SourceWork::reserve(value.fields.len(), meter)?;
            meter.nodes(1)?;
            self.pending.push(SourceWork::Admit(AdmissionUse {
                goal,
                original: source,
                source,
                spot,
                path: Vec::new(),
                value: value.clone(),
                part,
            }));
        }
        Ok(())
    }

    pub(in super::super) fn admit(
        &mut self,
        item: AdmissionUse<'a>,
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let goal = item.goal;
        let mut view =
            trace.view_state(item.source, program, trace.shapes, meter)?;
        let binding = if let Some(view) = &view {
            let body = trace.view_body(view, program)?;
            let position = item
                .spot
                .checked_add(view.supplied)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            if position < program.bodies[body].arity {
                program.bodies[body]
                    .binding
                    .as_ref()
                    .map(|binding| {
                        binding
                            .open
                            .get(position)
                            .copied()
                            .map(|relative| {
                                (relative, binding.callee_capture, position)
                            })
                            .ok_or_else(invalid)
                    })
                    .transpose()?
            } else {
                None
            }
        } else {
            None
        };
        if let Some((relative, capture, position)) = binding {
            return self.admit_binding(
                item,
                goal,
                view,
                (relative, capture, position),
            );
        }
        let plan = if let Some(view) = &view {
            trace.admission_jobs(view, item.spot, program, meter)?
        } else {
            None
        };
        let Some((entry, position, jobs)) = plan else {
            return self.admit_without_jobs(&item, goal);
        };
        let view = view.take().expect("guard jobs belong to a callable view");
        let count = view.supplied;
        meter.nodes(2)?;
        meter.edges(1)?;
        let receiver = self.results.len();
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        SourceWork::reserve(item.value.fields.len(), meter)?;
        self.pending.push(SourceWork::FinishAdmitReceiver {
            value: item,
            jobs,
            entry,
            position,
            receiver,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: receiver });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Receiver {
            view,
            count,
            goal: receiver,
        });
        Ok(())
    }

    pub(in super::super) fn finish_admit_capture(
        &mut self,
        value: &AdmissionUse<'a>,
        sources: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        if !self.results[sources].done
            || !self.results[sources].complete
            || self.results[sources].values.is_empty()
        {
            self.results[value.goal].complete = false;
        }
        for source in &self.results[sources].values {
            meter.work(1)?;
            let mut child = value.copied(meter)?;
            child.source = *source;
            self.pending.push(SourceWork::Admit(child));
        }
        Ok(())
    }

    pub(in super::super) fn finish_admit_jobs(
        &mut self,
        context: usize,
        (goal, argument): (usize, usize),
        source: ValueSource<'a>,
        jobs: Vec<GuardSource<'a>>,
        part: usize,
        fields: &[usize],
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        if !self.results[argument].done || !self.results[argument].complete {
            self.results[goal].complete = false;
        }
        meter.nodes(1)?;
        meter.edges(self.results[argument].values.len())?;
        let mut value = Some(ArgumentSource::Sources(
            self.results[argument].values.clone(),
        ));
        let mut ready = true;
        for job in jobs {
            let (next, complete) = trace.guard_argument(
                &job,
                context,
                value,
                program,
                self.references,
                meter,
            )?;
            value = next;
            ready &= complete;
        }
        if !ready {
            self.results[goal].complete = false;
        }
        if part == 0 {
            SourceWork::emit(&mut self.pending, source, fields, goal, meter)?;
        } else if let Some(ArgumentSource::Sources(sources)) = value {
            for source in sources {
                SourceWork::emit(
                    &mut self.pending,
                    source,
                    fields,
                    goal,
                    meter,
                )?;
            }
        } else {
            self.results[goal].complete = false;
        }
        Ok(())
    }

    fn admit_binding(
        &mut self,
        mut item: AdmissionUse<'a>,
        goal: usize,
        mut view: Option<super::CallableView<'a>>,
        (relative, capture, position): (usize, usize, usize),
    ) -> Result<(), RunError> {
        let trace = &mut *self.trace;
        let program = self.program;
        let meter = self.meter;
        let parent = trace.insert_view(
            view.take().expect("binding has a callable view"),
            meter,
        )?;
        meter.work(
            u64::try_from(item.path.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if item.path.contains(&(parent, capture, position)) {
            self.results[goal].complete = false;
            return Ok(());
        }
        meter.edges(1)?;
        item.path.push((parent, capture, position));
        item.source = ValueSource::View(parent);
        item.spot = relative;
        meter.nodes(2)?;
        meter.edges(1)?;
        let sources = self.results.len();
        self.results.push(SourceResult {
            values: Vec::new(),
            complete: true,
            done: false,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::FinishAdmitCapture {
            value: item,
            sources,
        });
        SourceWork::reserve(0, meter)?;
        self.pending.push(SourceWork::Done { goal: sources });
        if !trace.read_capture(
            &mut self.pending,
            ValueSource::View(parent),
            capture,
            Demand {
                fields: &[],
                goal: sources,
            },
            program,
            meter,
        )? {
            self.results[sources].complete = false;
        }
        Ok(())
    }

    fn admit_without_jobs(
        &mut self,
        item: &AdmissionUse<'a>,
        goal: usize,
    ) -> Result<(), RunError> {
        let meter = self.meter;
        if item.part == 0 {
            SourceWork::emit(
                &mut self.pending,
                item.original,
                &item.value.fields,
                goal,
                meter,
            )?;
        } else {
            SourceWork::read(
                &mut self.pending,
                item.value.context,
                (item.value.block, item.value.before),
                item.value.operand,
                Demand {
                    fields: &item.value.fields,
                    goal,
                },
                None,
                meter,
            )?;
        }
        Ok(())
    }
}
