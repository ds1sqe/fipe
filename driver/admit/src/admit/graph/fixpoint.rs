//! Building the trace: the fixed point over contexts, calls and views, from a
//! prepared run, its input or a retained entry.
use super::super::machine;
use super::apply::{call_sources, Application, CallSite};
use super::defaults::DefaultSource;
use super::flow::{EntryFacts, Predecessors};
use super::roots::InputRoots;
use super::{Call, CallResult, EnteredBy, OperandUse, Trace, ValueSource};
use crate::hir::owned::Forest;
use crate::hir::Derived;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::Value;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::cell::OnceCell;

type PreparedEntry<'a> = (
    &'a machine::PreparedProgram,
    Option<&'a Value>,
    Option<Rc<EntryFacts>>,
);

impl<'a> InputRoots<'a> {
    #[cfg(test)]
    pub(in super::super) fn calls(
        &self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::mir::shape::BodyShape>>],
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            program, shapes, references, machine, None, None, true, meter,
        )
    }
    #[cfg(test)]
    pub(in super::super) fn calls_prepared(
        &self,
        prepared: &'a machine::PreparedProgram,
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        let facts = Rc::new(EntryFacts::collect(prepared, machine, meter)?);
        self.calls_applied(
            prepared,
            references,
            machine,
            (None, Some(&facts)),
            true,
            meter,
        )
    }
    /// The run's graph; with `input`, main's result is applied to it, as
    /// the VM does once main returns.
    pub(in super::super) fn calls_applied(
        &self,
        prepared: &'a machine::PreparedProgram,
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        (input, facts): (Option<&'a Value>, Option<&Rc<EntryFacts>>),
        joining: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            prepared.program(),
            prepared.shapes(),
            references,
            machine,
            Some((prepared, input, facts.cloned())),
            None,
            joining,
            meter,
        )
    }

    /// Reuse the same fixed point for an explicitly retained entry. The
    /// prepared owner supplies pending initializers, never source main.
    pub(in super::super) fn calls_root(
        &self,
        prepared: &'a machine::PreparedProgram,
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        entry: Option<(&'a Value, Option<&'a Value>)>,
        joining: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            prepared.program(),
            prepared.shapes(),
            references,
            machine,
            Some((prepared, None, None)),
            entry,
            joining,
            meter,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "shared fixed point takes its existing physical run context plus an optional retained entry"
    )]
    fn calls_using(
        &self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::mir::shape::BodyShape>>],
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        // The prepared run, and the input main's result is applied to.
        run: Option<PreparedEntry<'a>>,
        entry: Option<(&'a Value, Option<&'a Value>)>,
        joining: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        let (prepared, input, facts) = run
            .map_or((None, None, None), |(prepared, input, facts)| {
                (Some(prepared), input, facts)
            });
        meter.nodes(1)?;
        meter.edges(references.len())?;
        meter.work(
            u64::try_from(references.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        let mut references = references.to_vec();
        let mut trace = Trace {
            predecessors: Some(OnceCell::new()),
            program,
            contexts: Vec::new(),
            calls: Vec::new(),
            views: Vec::new(),
            guard_entries: Vec::new(),
            outputs: Vec::new(),
            mapped_outputs: Vec::new(),
            defaults: Vec::new(),
            shapes,
            machine: Some(machine),
            prepared,
            facts,
            prelude: match prepared {
                Some(prepared) => prepared.retained_prelude(meter)?,
                None => {
                    machine::checked_prelude(&program.tables.borrow(), meter)?
                }
            },
            input,
            input_complete: true,
            roots: Vec::new(),
            global_entries: Vec::new(),
            unmodeled: Vec::new(),
            unadmitted: Vec::new(),
            applied: Vec::new(),
            stored_reads: Vec::new(),
            packed: Vec::new(),
            preflight_values: Vec::new(),
            stored_roots: Vec::new(),
            visiting: None,
            block: None,
            joined: 0,
            joining,
        };
        if let Some(prepared) = prepared {
            prepared.visit_entries(machine, meter, |body, meanings| {
                meter.nodes(1)?;
                let context = trace.insert(
                    body,
                    Rc::new(meanings),
                    None,
                    Vec::new(),
                    meter,
                )?;
                trace.enter(context, EnteredBy::Run, meter)?;
                Ok(())
            })?;
        }
        trace.retain_roots_using(self, entry, meter)?;
        trace.pass_until_rest(program, &mut references, meter)?;
        while trace.release_waiting(program, meter)? {
            trace.pass_until_rest(program, &mut references, meter)?;
        }
        trace.predecessors = None;
        Ok(trace)
    }
}

/// What a pass compares to see the trace grow: the length of each table and
/// the facts its mapped outputs and default parts hold.
#[derive(PartialEq)]
pub(super) struct TraceSize {
    contexts: usize,
    joined: usize,
    calls: usize,
    views: usize,
    guard_entries: usize,
    outputs: usize,
    mapped_facts: usize,
    default_parts: usize,
    default_values: usize,
    complete_defaults: usize,
    complete_default_sources: usize,
}

impl<'a> Trace<'a> {
    pub(super) fn size(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<TraceSize, RunError> {
        let mapped_facts = self.mapped_facts(meter)?;
        let (
            default_parts,
            default_values,
            complete_defaults,
            complete_default_sources,
        ) = self.default_facts(meter)?;
        Ok(TraceSize {
            contexts: self.contexts.len(),
            joined: self.joined,
            calls: self.calls.len(),
            views: self.views.len(),
            guard_entries: self.guard_entries.len(),
            outputs: self.outputs.len(),
            mapped_facts,
            default_parts,
            default_values,
            complete_defaults,
            complete_default_sources,
        })
    }

    /// Visit every context, those made meanwhile too, until a pass adds
    /// nothing.
    fn pass_until_rest(
        &mut self,
        program: &'a crate::mir::Program,
        references: &mut Vec<(usize, usize)>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let mut progress = true;
        while progress {
            let previous = self.size(meter)?;
            progress = false;
            let mut cursor = 0;
            while cursor < self.contexts.len() {
                self.visiting = Some(cursor);
                progress |= self.visit_context(
                    program,
                    self.shapes,
                    references,
                    cursor,
                    meter,
                )?;
                cursor += 1;
            }
            progress |= self.enter_guard_targets(meter)?;
            progress |= previous != self.size(meter)?;
        }
        Ok(())
    }

    /// Release the calls left incomplete, if they would refuse the run.
    /// Returns whether that released any, and the trace needs more passes.
    ///
    /// In `n * (fact (n - 1))` the product waits for the result of `fact`,
    /// which is this product. A released call stays incomplete until its
    /// own arguments are known; only the readers of a result that is plain
    /// data stop waiting. A call of a function that came back this way has
    /// no known target, so it still refuses the run.
    fn release_waiting(
        &mut self,
        program: &crate::mir::Program,
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        // Each pass has paid for more than this look at its calls.
        if self.calls.iter().all(|call| call.complete || call.released)
            || self.first_incomplete(program, meter)?.is_none()
        {
            return Ok(false);
        }
        for call in &mut self.calls {
            meter.work(1)?;
            call.released |= !call.complete;
        }
        Ok(true)
    }

    /// One context in one pass: its guard tests, the discovery of its body's
    /// blocks and each feasible block. Returns whether the trace grew.
    fn visit_context(
        &mut self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::mir::shape::BodyShape>>],
        references: &mut Vec<(usize, usize)>,
        cursor: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = false;
        meter.work(1)?;
        let body = self.contexts[cursor].body;
        let meanings = Rc::clone(&self.contexts[cursor].meanings);
        self.insert_guard_contexts(program, shapes, cursor, meter)?;
        meter.work(
            u64::try_from(references.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if !references.contains(&(body, 0)) {
            let discovered =
                machine::program_references(program, shapes, &[body], meter)?;
            Predecessors::extend(
                self.predecessors.as_mut(),
                program,
                references,
                discovered,
                meter,
            )?;
        }
        let mut present = false;
        for &(current, block) in references.iter() {
            meter.work(1)?;
            if current != body || !self.contexts[cursor].feasible.block(block) {
                continue;
            }
            present = true;
            self.block = Some(block);
            progress |= self.visit_block(
                program, references, cursor, block, &meanings, meter,
            )?;
            self.block = None;
        }
        if self.prepared.is_some() {
            let complete = self.retain_returned_functions(
                program, references, cursor, meter,
            )?;
            if self.contexts[cursor].returned_complete != complete {
                self.contexts[cursor].returned_complete = complete;
                progress = true;
            }
            let complete =
                self.apply_input(program, references, cursor, meter)?;
            if self.input_complete != complete {
                self.input_complete = complete;
                progress = true;
            }
        }
        if !present {
            return Err(RunError::InvalidReference {
                at: Locator {
                    body: Some(body),
                    ..Locator::default()
                },
            });
        }
        Ok(progress)
    }

    /// The guard test contexts of each closure value a context is entered
    /// with; a test entered directly gets that entry's argument at its
    /// guard's spot.
    pub(super) fn insert_guard_contexts(
        &mut self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::mir::shape::BodyShape>>],
        cursor: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let mut tests = Vec::new();
        for entry in self.contexts[cursor].entries.all() {
            let Some(ValueSource::Value(Value::Function(closure))) =
                entry.origin
            else {
                continue;
            };
            for guard in &closure.guards {
                meter.work(1)?;
                meter.nodes(1)?;
                machine::guard_test_contexts(
                    program,
                    shapes,
                    guard,
                    machine::TestReach::References,
                    meter,
                    |body, meanings, direct| {
                        let mut arguments = Vec::new();
                        let given =
                            entry.argument(guard.spot).filter(|_| direct);
                        if let Some(source) = given {
                            let source = source.copied(meter)?;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            arguments.push(Some(source));
                        }
                        meter.nodes(1)?;
                        meter.edges(1)?;
                        tests.push((body, Rc::new(meanings), arguments));
                        Ok(())
                    },
                )?;
            }
        }
        for (body, meanings, arguments) in tests {
            self.insert_kept(body, meanings, None, arguments, meter)?;
        }
        Ok(())
    }

    /// One feasible block of a context in one pass: its global entries, its
    /// site code and, when it ends in a call, the call's record. Returns
    /// whether the trace grew.
    fn visit_block(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        cursor: usize,
        block: usize,
        meanings: &Rc<Forest>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = false;
        let body = self.contexts[cursor].body;
        let current = program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .ok_or_else(|| RunError::InvalidReference {
                at: Locator {
                    body: Some(body),
                    block: Some(block),
                    ..Locator::default()
                },
            })?;
        if let (Some(prepared), Some(machine)) = (self.prepared, self.machine) {
            progress |= self.enter_global_entries(
                prepared,
                machine,
                cursor,
                (body, block),
                meter,
            )?;
        }
        progress |=
            self.site_code(program, references, cursor, (body, block), meter)?;
        let crate::mir::Terminator::Call { callee, args, .. } =
            &current.terminator
        else {
            return Ok(progress);
        };
        let call =
            self.call_record(program, cursor, (body, block), meanings, meter)?;
        let shape = Rc::clone(&self.calls[call].shape);
        let site = CallSite {
            context: cursor,
            site: (block, current.statements.len()),
            args,
            shape: &shape,
        };
        let outcome = match callee {
            crate::mir::Callee::Body(_) => {
                self.body_call(program, references, site, meanings, meter)?
            }
            crate::mir::Callee::Value(_)
            | crate::mir::Callee::Dispatch { .. } => {
                self.value_call(program, references, callee, site, meter)?
            }
            // A derived walk enters the written rows it meets below
            // its root, which this graph does not model.
            crate::mir::Callee::Derived {
                kind: kind @ (Derived::Eq | Derived::Cmp | Derived::Show),
                ..
            } => {
                let label = match kind {
                    Derived::Eq => "eq",
                    Derived::Cmp => "cmp",
                    _ => "show",
                };
                let live = self.contexts[cursor].entered_by.is_some();
                let (entered, w) = self.walk_rows(
                    program,
                    live,
                    &[label],
                    shape.parameters(),
                    meter,
                )?;
                (entered, Vec::new(), w)
            }
            crate::mir::Callee::Derived {
                kind: Derived::Default,
                ..
            } => self.default_call(program, references, call, meter)?,
            crate::mir::Callee::Native(declaration) => self.native_call(
                program,
                references,
                call,
                site,
                *declaration,
                meter,
            )?,
            crate::mir::Callee::Host(_) => (Vec::new(), Vec::new(), true),
        };
        progress |= self.record_call(call, outcome, meter)?;
        Ok(progress)
    }

    /// The global initializer contexts a block's reads may run: each is
    /// inserted, linked to its reader and entered when the reader is live.
    /// Returns whether an initializer was newly entered.
    fn enter_global_entries(
        &mut self,
        prepared: &'a machine::PreparedProgram,
        machine: &'a crate::vm::Machine,
        cursor: usize,
        site: (usize, usize),
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = false;
        prepared.visit_global_entries(
            machine,
            site,
            meter,
            |body, meanings| {
                meter.nodes(1)?;
                let target = self.insert(
                    body,
                    Rc::new(meanings),
                    None,
                    Vec::new(),
                    meter,
                )?;
                meter.work(
                    u64::try_from(self.global_entries.len())
                        .map_err(|_| meter.refuse(super::RunBound::Work))?,
                )?;
                if !self.global_entries.contains(&(cursor, target)) {
                    meter.edges(1)?;
                    self.global_entries.push((cursor, target));
                }
                if self.contexts[cursor].entered_by.is_some() {
                    progress |=
                        self.enter(target, EnteredBy::Global(cursor), meter)?;
                }
                Ok(())
            },
        )?;
        Ok(progress)
    }

    /// The call record of this context at this site, made on its first visit.
    fn call_record(
        &mut self,
        program: &'a crate::mir::Program,
        cursor: usize,
        site: (usize, usize),
        meanings: &Rc<Forest>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        meter.work(
            u64::try_from(self.calls.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        if let Some(index) = self
            .calls
            .iter()
            .position(|call| call.context == cursor && call.site == site)
        {
            return Ok(index);
        }
        meter.nodes(2)?;
        meter.edges(1)?;
        let shape = machine::call_context(
            program,
            self.shapes,
            site,
            &meanings.0,
            meter,
        )?;
        self.calls.push(Call {
            site,
            context: cursor,
            shape: Rc::new(shape),
            targets: Vec::new(),
            results: Vec::new(),
            complete: false,
            released: false,
        });
        Ok(self.calls.len() - 1)
    }

    /// A direct body call: the callee's context, inserted with the call's
    /// argument sources.
    fn body_call(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        site: CallSite<'_>,
        meanings: &Rc<Forest>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let mut targets = Vec::new();
        let mut completed = Vec::new();
        let body = self.contexts[site.context].body;
        let (target, meanings) = machine::emitted_body_context(
            program,
            self.shapes,
            (body, site.site.0),
            None,
            &meanings.0,
            Some(site.shape),
            meter,
        )?;
        let arguments = call_sources(self, program, references, site, meter)?;
        meter.nodes(1)?;
        let target =
            self.insert(target, Rc::new(meanings), None, arguments, meter)?;
        meter.edges(1)?;
        targets.push(target);
        meter.edges(1)?;
        completed.push(CallResult::Body(target));
        Ok((targets, completed, true))
    }

    /// A value or dispatch callee: its sources applied to the call's
    /// supplied arguments, and the field rows a dispatch selects.
    fn value_call(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        callee: &crate::mir::Callee,
        site: CallSite<'_>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let CallSite {
            context: cursor,
            site: (block, before),
            shape,
            ..
        } = site;
        let mut complete = true;
        let mut fields = Vec::new();
        let (sources, ready) =
            if let crate::mir::Callee::Value(operand) = callee {
                self.sources(
                    program,
                    references,
                    OperandUse {
                        default: None,
                        context: cursor,
                        block,
                        before,
                        operand: *operand,
                        fields: Vec::new(),
                    },
                    meter,
                )?
            } else {
                let (sources, selected, ready) = self.dispatch_sources(
                    cursor, block, shape, program, references, meter,
                )?;
                fields = selected;
                (sources, ready)
            };
        complete &= ready;
        let supplied = call_sources(self, program, references, site, meter)?;
        let (entered, results, ready) = self.apply_sources(
            program,
            references,
            cursor,
            Application {
                shape,
                supplied: &supplied,
            },
            sources,
            meter,
        )?;
        let mut targets = entered;
        let mut completed = results;
        complete &= ready;
        if !fields.is_empty() {
            let (entered, results, ready) = self.field_results(
                program,
                references,
                cursor,
                Application {
                    shape,
                    supplied: &supplied,
                },
                fields,
                meter,
            )?;
            targets.extend(entered);
            completed.extend(results);
            complete &= ready;
        }
        Ok((targets, completed, complete))
    }

    /// A derived default: the root of its part tree, as a leaf or a part.
    fn default_call(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let (root, ready, entered) =
            self.default_root(program, references, call, meter)?;
        meter.edges(1)?;
        let result = if let crate::admit::machine::DefaultPartKind::Leaf(leaf) =
            self.defaults[root].kind
        {
            CallResult::DefaultLeaf(DefaultSource {
                call,
                part: None,
                evidence: crate::admit::machine::DefaultLeafEvidence {
                    leaf,
                    selected: self.defaults[root]
                        .selected
                        .as_ref()
                        .map(|selected| (selected.0, selected.1.row)),
                    intrinsic: self.defaults[root].intrinsic,
                },
            })
        } else {
            CallResult::DefaultPart(root)
        };
        Ok((entered, alloc::vec![result], ready))
    }

    /// A native call: its arity, its arguments' callable parts, the written
    /// rows it walks, its default output and its callback's application.
    fn native_call(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        site: CallSite<'_>,
        declaration: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let CallSite {
            context: cursor,
            site: (block, _),
            args,
            shape,
        } = site;
        let body = self.contexts[cursor].body;
        let mut targets = Vec::new();
        let mut completed = Vec::new();
        let mut complete = true;
        if args.len() != shape.parameters().len() {
            return Err(RunError::InvalidContract {
                at: Locator {
                    body: Some(body),
                    block: Some(block),
                    ..Locator::default()
                },
            });
        }
        complete &=
            self.retain_argument_parts(program, references, site, meter)?;
        let live = self.contexts[cursor].entered_by.is_some();
        let (walked, w) = self.native_walk_rows(program, live, call, meter)?;
        complete &= w;
        if let Some(evidence) = crate::admit::machine::native_default_output(
            program,
            (body, block),
            shape,
            &self.prelude,
            meter,
        )? {
            meter.edges(1)?;
            completed.push(CallResult::DefaultLeaf(DefaultSource {
                call,
                part: None,
                evidence,
            }));
        }
        if let Some(callback) =
            machine::native_callback(program, declaration, meter)?
        {
            let (entered, results, ready) = self.native_callback_application(
                program, references, call, site, callback, meter,
            )?;
            complete &= ready;
            targets = entered;
            completed = results;
        }
        targets.extend(walked);
        Ok((targets, completed, complete))
    }

    /// Merge one pass's outcome of a call into its record and enter its
    /// targets. Returns whether the record grew or a target was entered.
    fn record_call(
        &mut self,
        call: usize,
        (targets, completed, complete): (Vec<usize>, Vec<CallResult>, bool),
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = self.calls[call].complete != complete;
        self.calls[call].complete = complete;
        for result in completed {
            meter.work(
                u64::try_from(self.calls[call].results.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !self.calls[call].results.contains(&result) {
                meter.edges(1)?;
                self.calls[call].results.push(result);
                progress = true;
            }
        }
        for target in targets {
            meter.work(
                u64::try_from(self.calls[call].targets.len())
                    .map_err(|_| meter.refuse(super::RunBound::Work))?,
            )?;
            if !self.calls[call].targets.contains(&target) {
                meter.edges(1)?;
                self.calls[call].targets.push(target);
                progress = true;
            }
        }
        progress |= self.enter_call_targets(call, meter)?;
        Ok(progress)
    }
}
