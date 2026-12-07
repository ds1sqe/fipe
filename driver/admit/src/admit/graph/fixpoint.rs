//! Building the trace: the fixed point over contexts, calls and views, from a
//! prepared run, its input or a retained entry.
use super::super::machine;
use super::apply::{call_sources, Application, CallSite};
use super::callables::CallableParts;
use super::defaults::DefaultSource;
use super::flow::{EntryFacts, Predecessors};
use super::roots::InputRoots;
use super::{Call, CallResult, EnteredBy, OperandUse, Trace, ValueSource};
use crate::hir::Derived;
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::value::{typework, Value};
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
            program, shapes, references, machine, None, None, meter,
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
            None,
            Some(&facts),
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
        input: Option<&'a Value>,
        facts: Option<&Rc<EntryFacts>>,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            prepared.program(),
            prepared.shapes(),
            references,
            machine,
            Some((prepared, input, facts.cloned())),
            None,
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
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            prepared.program(),
            prepared.shapes(),
            references,
            machine,
            Some((prepared, None, None)),
            entry,
            meter,
        )
    }
    #[expect(
        clippy::too_many_lines,
        reason = "the graph fixpoint; every pass revisits contexts, calls and views together"
    )]
    #[expect(
        clippy::too_many_arguments,
        reason = "shared fixed point takes its existing physical run context plus an optional retained entry"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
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
            preflight_values: Vec::new(),
            stored_roots: Vec::new(),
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
        let mut progress = true;
        while progress {
            let previous = (
                trace.contexts.len(),
                trace.calls.len(),
                trace.views.len(),
                trace.guard_entries.len(),
                trace.outputs.len(),
                trace.mapped_facts(meter)?,
                trace.default_facts(meter)?,
            );
            progress = false;
            let mut cursor = 0;
            while cursor < trace.contexts.len() {
                meter.work(1)?;
                let body = trace.contexts[cursor].body;
                let meanings = Rc::clone(&trace.contexts[cursor].meanings);
                if let Some(ValueSource::Value(Value::Function(closure))) =
                    trace.contexts[cursor].origin
                {
                    for guard in &closure.guards {
                        meter.work(1)?;
                        meter.nodes(1)?;
                        let mut entries = Vec::new();
                        machine::guard_test_contexts(
                            program,
                            shapes,
                            guard,
                            machine::TestReach::References,
                            meter,
                            |body, meanings, direct| {
                                let mut arguments = Vec::new();
                                if direct {
                                    if let Some(source) = trace.contexts[cursor]
                                        .arguments
                                        .get(guard.spot)
                                        .and_then(Option::as_ref)
                                    {
                                        let source = source.copied(meter)?;
                                        meter.nodes(1)?;
                                        meter.edges(1)?;
                                        arguments.push(Some(source));
                                    }
                                }
                                meter.nodes(1)?;
                                meter.edges(1)?;
                                entries.push((
                                    body,
                                    Rc::new(meanings),
                                    arguments,
                                ));
                                Ok(())
                            },
                        )?;
                        for (body, meanings, arguments) in entries {
                            trace.insert(
                                body, meanings, None, arguments, meter,
                            )?;
                        }
                    }
                }
                meter.work(
                    u64::try_from(references.len())
                        .map_err(|_| meter.refuse(super::RunBound::Work))?,
                )?;
                if !references.contains(&(body, 0)) {
                    let discovered = machine::program_references(
                        program,
                        shapes,
                        &[body],
                        meter,
                    )?;
                    Predecessors::extend(
                        trace.predecessors.as_mut(),
                        program,
                        &mut references,
                        discovered,
                        meter,
                    )?;
                }
                let mut present = false;
                for &(current, block) in &references {
                    meter.work(1)?;
                    if current != body
                        || !trace.contexts[cursor].feasible.block(block)
                    {
                        continue;
                    }
                    present = true;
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
                    if let Some(prepared) = prepared {
                        prepared.visit_global_entries(
                            machine,
                            (body, block),
                            meter,
                            |body, meanings| {
                                meter.nodes(1)?;
                                let target = trace.insert(
                                    body,
                                    Rc::new(meanings),
                                    None,
                                    Vec::new(),
                                    meter,
                                )?;
                                meter.work(
                                    u64::try_from(trace.global_entries.len())
                                        .map_err(|_| {
                                        meter.refuse(super::RunBound::Work)
                                    })?,
                                )?;
                                if !trace
                                    .global_entries
                                    .contains(&(cursor, target))
                                {
                                    meter.edges(1)?;
                                    trace.global_entries.push((cursor, target));
                                }
                                if trace.contexts[cursor].entered_by.is_some() {
                                    progress |= trace.enter(
                                        target,
                                        EnteredBy::Global(cursor),
                                        meter,
                                    )?;
                                }
                                Ok(())
                            },
                        )?;
                    }
                    progress |= trace.site_code(
                        program,
                        &references,
                        cursor,
                        (body, block),
                        meter,
                    )?;
                    let crate::mir::Terminator::Call { callee, args, .. } =
                        &current.terminator
                    else {
                        continue;
                    };
                    meter
                        .work(u64::try_from(trace.calls.len()).map_err(
                            |_| meter.refuse(super::RunBound::Work),
                        )?)?;
                    let call = if let Some(index) =
                        trace.calls.iter().position(|call| {
                            call.context == cursor && call.site == (body, block)
                        }) {
                        index
                    } else {
                        meter.nodes(2)?;
                        meter.edges(1)?;
                        let shape = machine::call_context(
                            program,
                            shapes,
                            (body, block),
                            &meanings.0,
                            meter,
                        )?;
                        trace.calls.push(Call {
                            site: (body, block),
                            context: cursor,
                            shape: Rc::new(shape),
                            targets: Vec::new(),
                            results: Vec::new(),
                            complete: false,
                        });
                        trace.calls.len() - 1
                    };
                    let shape = Rc::clone(&trace.calls[call].shape);
                    let mut targets = Vec::new();
                    let mut completed = Vec::new();
                    let mut complete = true;
                    if matches!(callee, crate::mir::Callee::Body(_)) {
                        let (target, meanings) = machine::emitted_body_context(
                            program,
                            shapes,
                            (body, block),
                            None,
                            &meanings.0,
                            Some(&shape),
                            meter,
                        )?;
                        let arguments = call_sources(
                            &mut trace,
                            program,
                            &references,
                            CallSite {
                                context: cursor,
                                site: (block, current.statements.len()),
                                args,
                                shape: &shape,
                            },
                            meter,
                        )?;
                        meter.nodes(1)?;
                        let target = trace.insert(
                            target,
                            Rc::new(meanings),
                            None,
                            arguments,
                            meter,
                        )?;
                        meter.edges(1)?;
                        targets.push(target);
                        meter.edges(1)?;
                        completed.push(CallResult::Body(target));
                    } else if matches!(
                        callee,
                        crate::mir::Callee::Value(_)
                            | crate::mir::Callee::Dispatch { .. }
                    ) {
                        let mut fields = Vec::new();
                        let (sources, ready) =
                            if let crate::mir::Callee::Value(operand) = callee {
                                trace.sources(
                                    program,
                                    &references,
                                    OperandUse {
                                        default: None,
                                        context: cursor,
                                        block,
                                        before: current.statements.len(),
                                        operand: *operand,
                                        fields: Vec::new(),
                                    },
                                    meter,
                                )?
                            } else {
                                let (sources, selected, ready) = trace
                                    .dispatch_sources(
                                        cursor,
                                        block,
                                        &shape,
                                        program,
                                        &references,
                                        meter,
                                    )?;
                                fields = selected;
                                (sources, ready)
                            };
                        complete &= ready;
                        let supplied = call_sources(
                            &mut trace,
                            program,
                            &references,
                            CallSite {
                                context: cursor,
                                site: (block, current.statements.len()),
                                args,
                                shape: &shape,
                            },
                            meter,
                        )?;
                        let (entered, results, ready) = trace.apply_sources(
                            program,
                            &references,
                            cursor,
                            Application {
                                shape: &shape,
                                supplied: &supplied,
                            },
                            sources,
                            meter,
                        )?;
                        targets = entered;
                        completed = results;
                        complete &= ready;
                        if !fields.is_empty() {
                            let (entered, results, ready) = trace
                                .field_results(
                                    program,
                                    &references,
                                    cursor,
                                    Application {
                                        shape: &shape,
                                        supplied: &supplied,
                                    },
                                    fields,
                                    meter,
                                )?;
                            targets.extend(entered);
                            completed.extend(results);
                            complete &= ready;
                        }
                    }
                    // A derived walk enters the written rows it meets below
                    // its root, which this graph does not model.
                    if let crate::mir::Callee::Derived {
                        kind:
                            kind @ (Derived::Eq | Derived::Cmp | Derived::Show),
                        ..
                    } = callee
                    {
                        let label = match kind {
                            Derived::Eq => "eq",
                            Derived::Cmp => "cmp",
                            _ => "show",
                        };
                        let live = trace.contexts[cursor].entered_by.is_some();
                        let (entered, w) = trace.walk_rows(
                            program,
                            live,
                            &[label],
                            shape.parameters(),
                            meter,
                        )?;
                        targets.extend(entered);
                        complete &= w;
                    }
                    if matches!(
                        callee,
                        crate::mir::Callee::Derived {
                            kind: Derived::Default,
                            ..
                        }
                    ) {
                        let (root, ready, entered) = trace.default_root(
                            program,
                            &references,
                            call,
                            meter,
                        )?;
                        complete &= ready;
                        meter.edges(1)?;
                        completed.push(if let crate::admit::machine::DefaultPartKind::Leaf(leaf) = trace.defaults[root].kind {
                            CallResult::DefaultLeaf(DefaultSource {call, part: None, evidence: crate::admit::machine::DefaultLeafEvidence {
                                leaf, selected: trace.defaults[root].selected.as_ref().map(|selected| (selected.0, selected.1.row)),
                                intrinsic: trace.defaults[root].intrinsic,
                            }})
                        } else {CallResult::DefaultPart(root)});
                        targets = entered;
                    }
                    if let crate::mir::Callee::Native(declaration) = callee {
                        if args.len() != shape.parameters().len() {
                            return Err(RunError::InvalidContract {
                                at: Locator {
                                    body: Some(body),
                                    block: Some(block),
                                    ..Locator::default()
                                },
                            });
                        }
                        for (operand, expected) in
                            args.iter().zip(shape.parameters())
                        {
                            meter.work(1)?;
                            complete &= trace.retain_callable_parts(
                                program,
                                &references,
                                typework::copy_type(expected, meter)?,
                                &CallableParts::Argument(OperandUse {
                                    default: None,
                                    context: cursor,
                                    block,
                                    before: current.statements.len(),
                                    operand: *operand,
                                    fields: Vec::new(),
                                }),
                                meter,
                            )?;
                        }
                        let live = trace.contexts[cursor].entered_by.is_some();
                        let (walked, w) = trace
                            .native_walk_rows(program, live, call, meter)?;
                        complete &= w;
                        if let Some(evidence) =
                            crate::admit::machine::native_default_output(
                                program,
                                (body, block),
                                &shape,
                                &trace.prelude,
                                meter,
                            )?
                        {
                            meter.edges(1)?;
                            completed.push(CallResult::DefaultLeaf(
                                DefaultSource {
                                    call,
                                    part: None,
                                    evidence,
                                },
                            ));
                        }
                        if let Some(callback) = machine::native_callback(
                            program,
                            *declaration,
                            meter,
                        )? {
                            let (entered, results, ready) = trace
                                .native_callback_application(
                                    program,
                                    &references,
                                    call,
                                    CallSite {
                                        context: cursor,
                                        site: (block, current.statements.len()),
                                        args,
                                        shape: &shape,
                                    },
                                    callback,
                                    meter,
                                )?;
                            complete &= ready;
                            targets = entered;
                            completed = results;
                        }
                        targets.extend(walked);
                    }
                    if trace.calls[call].complete != complete {
                        trace.calls[call].complete = complete;
                        progress = true;
                    }
                    for result in completed {
                        meter.work(
                            u64::try_from(trace.calls[call].results.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        if !trace.calls[call].results.contains(&result) {
                            meter.edges(1)?;
                            trace.calls[call].results.push(result);
                            progress = true;
                        }
                    }
                    for target in targets {
                        meter.work(
                            u64::try_from(trace.calls[call].targets.len())
                                .map_err(|_| {
                                    meter.refuse(super::RunBound::Work)
                                })?,
                        )?;
                        if !trace.calls[call].targets.contains(&target) {
                            meter.edges(1)?;
                            trace.calls[call].targets.push(target);
                            progress = true;
                        }
                    }
                    progress |= trace.enter_call_targets(call, meter)?;
                }
                if prepared.is_some() {
                    let complete = trace.retain_returned_functions(
                        program,
                        &references,
                        cursor,
                        meter,
                    )?;
                    if trace.contexts[cursor].returned_complete != complete {
                        trace.contexts[cursor].returned_complete = complete;
                        progress = true;
                    }
                    let complete = trace.apply_input(
                        program,
                        &references,
                        cursor,
                        meter,
                    )?;
                    if trace.input_complete != complete {
                        trace.input_complete = complete;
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
                cursor += 1;
            }
            progress |= trace.enter_guard_targets(meter)?;
            progress |= previous
                != (
                    trace.contexts.len(),
                    trace.calls.len(),
                    trace.views.len(),
                    trace.guard_entries.len(),
                    trace.outputs.len(),
                    trace.mapped_facts(meter)?,
                    trace.default_facts(meter)?,
                );
        }
        trace.predecessors = None;
        Ok(trace)
    }
}
