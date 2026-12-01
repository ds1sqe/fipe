//! Typed roots for the pure admission graph. Collecting roots is not admission.
//! Memo lookup and insertion are charged, so a previously exact quota may now
//! refuse; outcomes otherwise stay unchanged.
use super::{Locator, RunBound, RunError, RunMeter};
use crate::{
    ir,
    value::{resource::Forest, Prelude, Value},
};
use alloc::{rc::Rc, vec::Vec};
use core::cell::OnceCell;

/// An instantiated call site; requirements are compared only after graph closure.
pub(super) struct Call {
    pub(super) site: (usize, usize),
    pub(super) context: usize,
    pub(super) shape: Rc<crate::vm::admission::InvocationShape>,
    targets: Vec<usize>,
    results: Vec<CallResult>,
    pub(super) complete: bool,
}
type Witnesses = Rc<[(usize, Rc<crate::value::Meaning>)]>;
/// A context's body, meanings and argument sources, before insertion.
type ContextEntry<'a> = (usize, Rc<Forest>, Vec<Option<ArgumentSource<'a>>>);

#[derive(Clone, Copy, PartialEq)]
enum CallResult {
    Body(usize),
    View(usize),
    NativeOutput(usize),
    MappedOutput(usize),
    DefaultLeaf(DefaultSource),
    DefaultPart(usize),
    /// Data-only values the graph does not enumerate ([`ValueSource::Data`]).
    Data,
}

#[derive(Clone, Copy, PartialEq)]
struct DefaultSource {
    call: usize,
    part: Option<usize>,
    evidence: crate::vm::admission::DefaultLeafEvidence,
}

pub(super) struct CallableRoot<'a> {
    pub(super) value: &'a Value,
    pub(super) expected: Option<Forest>,
    pub(super) meanings: Option<Rc<Forest>>,
}

/// Owned expectations outlive the matcher's work item; values remain borrowed
/// from the untouched event input. Different expectations keep distinct roots.
pub(super) struct InputRoots<'a> {
    pub(super) callables: Vec<CallableRoot<'a>>,
}
type PreparedEntry<'a> = (
    &'a crate::vm::admission::PreparedProgram,
    Option<&'a Value>,
    Option<Rc<EntryFacts>>,
);

impl<'a> InputRoots<'a> {
    pub(super) fn retained(
        value: &'a Value,
        tables: &ir::Tables,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self {
            callables: Vec::new(),
        };
        crate::vm::admission::visit_values(value, meter, |value| {
            crate::vm::admission::value_references(value, tables, meter)?;
            if matches!(value, Value::Function(_)) {
                meter.nodes(1)?;
                meter.edges(1)?;
                roots.callables.push(CallableRoot {
                    value,
                    expected: None,
                    meanings: None,
                });
            }
            Ok(())
        })?;
        Ok(roots)
    }
    pub(super) fn collect(
        value: &'a Value,
        expected: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self::typed(value, expected, tables, prelude, meter)?;
        crate::vm::admission::visit_values(value, meter, |value| {
            crate::vm::admission::value_references(value, tables, meter)?;
            let Value::Function(function) = value else {
                return Ok(());
            };
            for root in &roots.callables {
                meter.work(1)?;
                if matches!(root.value,Value::Function(prior) if Rc::ptr_eq(prior,function))
                {
                    return Ok(());
                }
            }
            meter.nodes(1)?;
            meter.edges(1)?;
            roots.callables.push(CallableRoot {
                value,
                expected: None,
                meanings: None,
            });
            Ok(())
        })?;
        Ok(roots)
    }
    fn typed(
        value: &'a Value,
        expected: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self {
            callables: Vec::new(),
        };
        let matches = crate::vm::admission::visit_typed(
            value,
            expected,
            tables,
            prelude,
            meter,
            |value, expected| {
                if matches!(expected.0.first(), Some(ir::Type::Function { .. }))
                {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    roots.callables.push(CallableRoot {
                        value,
                        expected: Some(expected),
                        meanings: None,
                    });
                }
                Ok(())
            },
        )?;
        if !matches {
            return Err(RunError::InputMismatch {
                at: Locator::default(),
            });
        }
        Ok(roots)
    }
    /// Validate actual captured and supplied values before any code requirement
    /// can be published. Each new typed callback joins this same bounded queue.
    #[expect(
        clippy::too_many_lines,
        reason = "one bounded queue: each callable's checks feed the callbacks it appends"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn closure_parts(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        prelude: &Prelude,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let mut index = 0;
        while index < self.callables.len() {
            meter.work(1)?;
            let value = self.callables[index].value;
            let Value::Function(closure) = value else {
                unreachable!("collected callable")
            };
            let expected = self.callables[index]
                .expected
                .as_ref()
                .map(|forest| &forest.0[0]);
            let instantiated = expected.is_some();
            let meanings = crate::vm::admission::closure_context(
                program, shapes, closure, expected, meter,
            )?;
            meter.nodes(2)?;
            let mut prototype =
                crate::vm::admission::Prototype::new(Rc::clone(meter))?;
            let shape = shapes
                .get(closure.body)
                .and_then(Option::as_ref)
                .ok_or_else(|| RunError::InvalidInputReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
                })?;
            prototype.retain_root(program, shape, closure, &meanings.0)?;
            crate::vm::admission::visit_closure_parts(
                program,
                shapes,
                closure,
                &meanings.0,
                meter,
                |value, ty| {
                    // Opaque retained prototypes are not universal instantiations.
                    // Concrete parts and actual callable expectations remain binding.
                    prototype.retain(
                        value,
                        &ty.0[0],
                        &program.tables.borrow(),
                    )?;
                    let valid = crate::vm::admission::inspect_typed(
                        value,
                        &ty.0[0],
                        &program.tables.borrow(),
                        prelude,
                        meter,
                        |value, expected| {
                            if !matches!(
                                expected.0.first(),
                                Some(ir::Type::Function { .. })
                            ) {
                                return Ok(());
                            }
                            if !instantiated
                                && !crate::vm::admission::concrete_type(
                                    &expected.0[0],
                                    meter,
                                )?
                            {
                                return Ok(());
                            }
                            let mut known = false;
                            for prior in &self.callables {
                                meter.work(1)?;
                                if !matches!((prior.value,value),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b))
                                {
                                    continue;
                                }
                                known = if let Some(prior) = &prior.expected {
                                    crate::vm::admission::types_equal(
                                        &prior.0[0],
                                        &expected.0[0],
                                        meter,
                                    )?
                                } else {
                                    false
                                };
                                if known {
                                    break;
                                }
                            }
                            if !known {
                                meter.nodes(1)?;
                                meter.edges(1)?;
                                self.callables.push(CallableRoot {
                                    value,
                                    expected: Some(expected),
                                    meanings: None,
                                });
                            }
                            Ok(())
                        },
                        |_, _, packed| {
                            Ok(Some((
                                crate::vm::admission::copy_type(
                                    packed.source_type(),
                                    meter,
                                )?,
                                true,
                            )))
                        },
                    )?;
                    if !valid.0 {
                        return Err(RunError::InvalidInputReference {
                            at: Locator {
                                body: Some(closure.body),
                                ..Locator::default()
                            },
                        });
                    }
                    Ok(())
                },
            )?;
            if prototype.settle()? == crate::types::LengthState::Inconsistent
                || !prototype.validate(program, shapes, prelude)?
            {
                return Err(RunError::InvalidInputReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
                });
            }
            meter.nodes(1)?;
            self.callables[index].meanings = Some(Rc::new(meanings));
            index += 1;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn calls(
        &self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        meter: &Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            program, shapes, references, machine, None, None, meter,
        )
    }
    #[cfg(test)]
    pub(super) fn calls_prepared(
        &self,
        prepared: &'a crate::vm::admission::PreparedProgram,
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
    pub(super) fn calls_applied(
        &self,
        prepared: &'a crate::vm::admission::PreparedProgram,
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
    pub(super) fn calls_root(
        &self,
        prepared: &'a crate::vm::admission::PreparedProgram,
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
        shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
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
                None => crate::vm::admission::checked_prelude(
                    &program.tables.borrow(),
                    meter,
                )?,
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
                        crate::vm::admission::guard_test_contexts(
                            program,
                            shapes,
                            guard,
                            crate::vm::admission::TestReach::References,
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
                    let discovered = crate::vm::admission::program_references(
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
                        let shape = crate::vm::admission::call_context(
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
                        let (target, meanings) =
                            crate::vm::admission::emitted_body_context(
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
                            kind @ (ir::Derived::Eq
                            | ir::Derived::Cmp
                            | ir::Derived::Show),
                        ..
                    } = callee
                    {
                        let label = match kind {
                            ir::Derived::Eq => "eq",
                            ir::Derived::Cmp => "cmp",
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
                            kind: ir::Derived::Default,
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
                        completed.push(if let crate::vm::admission::DefaultPartKind::Leaf(leaf) = trace.defaults[root].kind {
                            CallResult::DefaultLeaf(DefaultSource {call, part: None, evidence: crate::vm::admission::DefaultLeafEvidence {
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
                                crate::vm::admission::copy_type(
                                    expected, meter,
                                )?,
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
                            crate::vm::admission::native_default_output(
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
                        if let Some(callback) =
                            crate::vm::admission::native_callback(
                                program,
                                *declaration,
                                meter,
                            )?
                        {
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

/// Where statement `index` of a block is (its terminator past the last).
fn site_locator(
    program: &crate::mir::Program,
    (body, block, index): (usize, usize, usize),
) -> Locator {
    let tables = program.tables.borrow();
    let node = program
        .bodies
        .get(body)
        .and_then(|body| body.blocks.get(block))
        .and_then(|block| block.nodes.get(index))
        .copied();
    Locator {
        body: Some(body),
        block: Some(block),
        node,
        span: node
            .and_then(|node| tables.nodes.get(node))
            .map(|node| node.span)
            .unwrap_or_default(),
        ..Locator::default()
    }
}

enum CallableParts {
    Return(usize),
    Argument(OperandUse),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AggregateKind {
    Record,
    Tuple,
    Array,
    Repeat,
    Pack,
}
impl AggregateKind {
    const fn of(value: &crate::mir::Rvalue) -> Option<Self> {
        use crate::mir::Rvalue;
        match value {
            Rvalue::Construct { .. } | Rvalue::Wrap { .. } => {
                Some(Self::Record)
            }
            Rvalue::Tuple(_) => Some(Self::Tuple),
            Rvalue::Array(_) => Some(Self::Array),
            Rvalue::Repeat { .. } => Some(Self::Repeat),
            Rvalue::Pack { .. } => Some(Self::Pack),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum ValueSource<'a> {
    Outcome {
        context: usize,
        block: usize,
        statement: usize,
        key: usize,
    },
    Value(&'a Value),
    Closure {
        context: usize,
        block: usize,
        statement: usize,
    },
    View(usize),
    NativeOutput(usize),
    MappedOutput(usize),
    DefaultLeaf(DefaultSource),
    DefaultPart(usize),
    Dispatch {
        context: usize,
        block: usize,
        member: usize,
        row: usize,
        body: usize,
    },
    Aggregate {
        kind: AggregateKind,
        context: usize,
        block: usize,
        statement: usize,
    },
    /// Data-only values ([`Trace::data_only`]) the graph does not
    /// enumerate, such as a Host reply's: they hold no callable, and a
    /// native that walks them enters its callback with this argument.
    Data,
}
impl PartialEq for ValueSource<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Data, Self::Data) => true,
            (Self::View(a), Self::View(b))
            | (Self::NativeOutput(a), Self::NativeOutput(b))
            | (Self::MappedOutput(a), Self::MappedOutput(b))
            | (Self::DefaultPart(a), Self::DefaultPart(b)) => a == b,
            (Self::DefaultLeaf(a), Self::DefaultLeaf(b)) => a == b,
            (
                Self::Dispatch {
                    context: a0,
                    block: a1,
                    member: a2,
                    row: a3,
                    body: a4,
                },
                Self::Dispatch {
                    context: b0,
                    block: b1,
                    member: b2,
                    row: b3,
                    body: b4,
                },
            ) => (a0, a1, a2, a3, a4) == (b0, b1, b2, b3, b4),
            (
                Self::Value(Value::Function(a)),
                Self::Value(Value::Function(b)),
            ) => Rc::ptr_eq(a, b),
            (Self::Value(a), Self::Value(b)) => core::ptr::eq(*a, *b),
            (
                Self::Outcome {
                    context: a0,
                    block: a1,
                    statement: a2,
                    key: a3,
                },
                Self::Outcome {
                    context: b0,
                    block: b1,
                    statement: b2,
                    key: b3,
                },
            ) => (a0, a1, a2, a3) == (b0, b1, b2, b3),
            (
                Self::Closure {
                    context: a0,
                    block: a1,
                    statement: a2,
                },
                Self::Closure {
                    context: b0,
                    block: b1,
                    statement: b2,
                },
            ) => (a0, a1, a2) == (b0, b1, b2),
            (
                Self::Aggregate {
                    kind: a0,
                    context: a1,
                    block: a2,
                    statement: a3,
                },
                Self::Aggregate {
                    kind: b0,
                    context: b1,
                    block: b2,
                    statement: b3,
                },
            ) => (a0, a1, a2, a3) == (b0, b1, b2, b3),
            _ => false,
        }
    }
}
impl Eq for ValueSource<'_> {}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct OperandUse {
    default: Option<usize>,
    context: usize,
    block: usize,
    before: usize,
    operand: crate::mir::Operand,
    fields: Vec<usize>,
}
impl OperandUse {
    fn visit(
        &self,
        goal: usize,
        reads: &mut alloc::collections::VecDeque<(usize, Self)>,
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        use core::cmp::Ordering;
        let comparison = u64::try_from(self.fields.len())
            .ok()
            .and_then(|n| n.checked_add(1))
            .ok_or_else(|| meter.refuse(RunBound::Work))?;
        let mut left = 0;
        let mut right = reads.len();
        while left < right {
            let mid = left + (right - left) / 2;
            let (owner, read) = &reads[mid];
            meter.work(comparison)?;
            match (goal, self).cmp(&(*owner, read)) {
                Ordering::Less => right = mid,
                Ordering::Greater => left = mid + 1,
                Ordering::Equal => return Ok(false),
            }
        }
        // A deque shifts the shorter side to open the new slot.
        let moved = left.min(reads.len() - left);
        meter.work(
            u64::try_from(moved).map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        SourceWork::reserve(self.fields.len(), meter)?;
        reads.insert(left, (goal, self.clone()));
        Ok(true)
    }
}

#[derive(PartialEq, Eq)]
enum ArgumentSource<'a> {
    Operand(OperandUse),
    Sources(Vec<ValueSource<'a>>),
}

impl ArgumentSource<'_> {
    fn same(
        a: Option<&Self>,
        b: Option<&Self>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        let extent = match b {
            Some(Self::Operand(item)) => item.fields.len(),
            Some(Self::Sources(sources)) => sources.len(),
            None => 0,
        };
        meter.work(
            u64::try_from(extent)
                .map_err(|_| meter.refuse(RunBound::Work))?
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Work))?,
        )?;
        Ok(match (a, b) {
            (Some(Self::Sources(a)), Some(Self::Sources(b))) => {
                let mut same = a.len() == b.len();
                if same {
                    for source in b {
                        meter.work(
                            u64::try_from(a.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        if !a.contains(source) {
                            same = false;
                            break;
                        }
                    }
                }
                same
            }
            _ => a == b,
        })
    }
    fn copied(&self, meter: &Rc<RunMeter>) -> Result<Self, super::RunBound> {
        let extent = match self {
            Self::Operand(value) => value.fields.len(),
            Self::Sources(values) => values.len(),
        };
        meter.nodes(1)?;
        meter.edges(extent)?;
        meter.work(
            u64::try_from(extent)
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        Ok(match self {
            Self::Operand(value) => Self::Operand(value.clone()),
            Self::Sources(values) => Self::Sources(values.clone()),
        })
    }
}

enum SourceWork<'a> {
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
// Keep the transfer proof's logical scratch slot large enough for its owned
// work items; child arrays receive their own edge/work reservations.
const _: () = {
    use core::mem::size_of;
    let slot = super::limits::TRANSFER_SCRATCH_SLOT;
    assert!(size_of::<SourceWork<'static>>() <= slot);
    assert!(size_of::<Context<'static>>() <= slot);
    assert!(size_of::<Call>() <= slot);
    assert!(size_of::<CallableView<'static>>() <= slot);
    assert!(size_of::<ValueSource<'static>>() <= slot);
    assert!(size_of::<DefaultPart<'static>>() <= slot);
};
struct AdmissionUse<'a> {
    goal: usize,
    original: ValueSource<'a>,
    source: ValueSource<'a>,
    spot: usize,
    path: Vec<(usize, usize, usize)>,
    value: OperandUse,
    part: usize,
}
impl AdmissionUse<'_> {
    fn copied(&self, meter: &Rc<RunMeter>) -> Result<Self, RunError> {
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
/// The projection a queued source work reads and the result it feeds.
#[derive(Clone, Copy)]
struct Demand<'f> {
    fields: &'f [usize],
    goal: usize,
}
struct SourceResult<'a> {
    values: Vec<ValueSource<'a>>,
    complete: bool,
    done: bool,
}
impl SourceResult<'_> {
    /// Share a whole-operand sub-query within this worklist, preserving readiness.
    fn query(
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
    fn outcome(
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

    fn reserve(fields: usize, meter: &RunMeter) -> Result<(), RunError> {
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
    fn read(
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
    fn emit(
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

/// Only authentic primitive scalar and Unit places omit value provenance.
/// Other types, including containers and opaque parameters, retain their source.
/// The argument holding a callback native's original collection, as the VM
/// natives read it (`fold init f items`, `sort by desc items`).
const fn collection_parameter(
    callback: crate::vm::admission::NativeCallback,
) -> usize {
    use crate::vm::admission::NativeCallback;
    match callback {
        NativeCallback::Fold | NativeCallback::Sort => 2,
        _ => 1,
    }
}

/// Whether `ty` is a meaning without constructors outside the prelude: a
/// Host value whose tag, whatever the Host built, decides what a walk over
/// it meets, not this type.
fn host_opaque(program: &crate::mir::Program, ty: &ir::Type) -> bool {
    let ir::Type::Meaning { index, .. } = ty else {
        return false;
    };
    let tables = program.tables.borrow();
    tables.meanings.get(*index).is_some_and(|meaning| {
        meaning.constructors.is_empty()
            && Some(meaning.namespace) != tables.prelude_namespace
    })
}

fn primitive_type(ty: &ir::Type, prelude: &Prelude) -> bool {
    matches!(ty, ir::Type::Unit)
        || matches!(ty, ir::Type::Meaning {index, arguments} if arguments.is_empty()
            && [prelude.bool, prelude.integer, prelude.f32, prelude.f64, prelude.string].contains(&Some(*index)))
}

/// A callee shape with the argument sources supplied to it.
#[derive(Clone, Copy)]
struct Application<'s, 'a> {
    shape: &'s Rc<crate::vm::admission::InvocationShape>,
    supplied: &'s [Option<ArgumentSource<'a>>],
}

/// One call terminator as its trace context reaches it.
#[derive(Clone, Copy)]
struct CallSite<'s> {
    context: usize,
    /// The call's block and the position of its terminator.
    site: (usize, usize),
    args: &'s [crate::mir::Operand],
    shape: &'s Rc<crate::vm::admission::InvocationShape>,
}

fn call_sources<'a>(
    trace: &mut Trace<'a>,
    program: &'a crate::mir::Program,
    references: &[(usize, usize)],
    at: CallSite<'_>,
    meter: &Rc<RunMeter>,
) -> Result<Vec<Option<ArgumentSource<'a>>>, RunError> {
    let CallSite {
        context,
        site,
        args,
        shape,
    } = at;
    let types = shape.parameters();
    if args.len() != types.len() {
        return Err(RunError::InvalidReference {
            at: Locator::default(),
        });
    }
    let prelude = Rc::clone(&trace.prelude);
    let count = args.len();
    meter.nodes(1)?;
    meter.edges(count)?;
    meter.work(
        u64::try_from(count)
            .map_err(|_| meter.refuse(super::RunBound::Work))?,
    )?;
    let mut result = Vec::new();
    for (operand, ty) in args.iter().zip(types) {
        if primitive_type(ty, &prelude) {
            result.push(None);
        } else {
            let query = OperandUse {
                default: None,
                context,
                block: site.0,
                before: site.1,
                operand: *operand,
                fields: Vec::new(),
            };
            let (sources, complete) =
                trace.sources(program, references, query.clone(), meter)?;
            if complete && !sources.is_empty() {
                result.push(Some(ArgumentSource::Sources(sources)));
            } else {
                result.push(Some(ArgumentSource::Operand(query)));
            }
        }
    }
    while result.last().is_some_and(Option::is_none) {
        result.pop();
    }
    Ok(result)
}

#[derive(Clone, Copy)]
enum GuardRoot<'a> {
    Retained(&'a crate::value::Guard),
    Entry {
        context: usize,
        entry: usize,
    },
    Receiver {
        context: usize,
        block: usize,
        statement: usize,
        entry: usize,
    },
    Dispatched {
        view: usize,
        entry: usize,
    },
}
impl PartialEq for GuardRoot<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Dispatched {
                    view: a0,
                    entry: a1,
                },
                Self::Dispatched {
                    view: b0,
                    entry: b1,
                },
            )
            | (
                Self::Entry {
                    context: a0,
                    entry: a1,
                },
                Self::Entry {
                    context: b0,
                    entry: b1,
                },
            ) => (a0, a1) == (b0, b1),
            (Self::Retained(a), Self::Retained(b)) => core::ptr::eq(*a, *b),
            (
                Self::Receiver {
                    context: a0,
                    block: a1,
                    statement: a2,
                    entry: a3,
                },
                Self::Receiver {
                    context: b0,
                    block: b1,
                    statement: b2,
                    entry: b3,
                },
            ) => (a0, a1, a2, a3) == (b0, b1, b2, b3),
            _ => false,
        }
    }
}
struct GuardSource<'a> {
    root: GuardRoot<'a>,
    path: Vec<bool>,
    spot: usize,
}
impl GuardSource<'_> {
    fn copied(&self, meter: &Rc<RunMeter>) -> Result<Self, RunBound> {
        meter.nodes(1)?;
        meter.edges(self.path.len())?;
        meter.work(
            u64::try_from(self.path.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(Self {
            root: self.root,
            path: self.path.clone(),
            spot: self.spot,
        })
    }
    fn same(
        &self,
        other: &Self,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        meter.work(
            u64::try_from(self.path.len())
                .map_err(|_| meter.refuse(RunBound::Work))?
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Work))?,
        )?;
        Ok(self.root == other.root
            && self.spot == other.spot
            && self.path == other.path)
    }
}
/// A private callable's changed supply/guard state. Its code, captures and
/// witnesses still belong to the original source and body Context.
struct CallableView<'a> {
    source: ValueSource<'a>,
    meanings: Rc<Forest>,
    supplied: usize,
    arguments: Vec<Option<ArgumentSource<'a>>>,
    guards: Vec<GuardSource<'a>>,
    captures: Vec<(usize, ValueSource<'a>)>,
}
impl CallableView<'_> {
    fn copied(&self, meter: &Rc<RunMeter>) -> Result<Self, RunBound> {
        meter.nodes(1)?;
        meter.edges(
            self.arguments
                .len()
                .checked_add(self.guards.len())
                .and_then(|count| count.checked_add(self.captures.len()))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
        )?;
        let mut arguments = Vec::new();
        for source in &self.arguments {
            meter.work(1)?;
            arguments.push(
                source
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?,
            );
        }
        let mut guards = Vec::new();
        for guard in &self.guards {
            guards.push(guard.copied(meter)?);
        }
        meter.work(
            u64::try_from(self.captures.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(Self {
            source: self.source,
            meanings: Rc::clone(&self.meanings),
            supplied: self.supplied,
            arguments,
            guards,
            captures: self.captures.clone(),
        })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum NativeOutputKind {
    RecordPassthrough,
    FilterSequence {
        input_extent: u64,
    },
    /// Sort returns a permutation: any position holds any original element.
    SortSequence {
        input_extent: u64,
    },
    /// Fold's initial accumulator, returned unchanged when no callback runs
    /// and threaded into the first callback entry.
    FoldInitial,
}
impl NativeOutputKind {
    /// The original input extent of a sequence of whole original elements.
    const fn selection(self) -> Option<u64> {
        match self {
            Self::FilterSequence { input_extent }
            | Self::SortSequence { input_extent } => Some(input_extent),
            _ => None,
        }
    }
    /// The callback whose invocation owns a selection's element schema.
    const fn selector(self) -> crate::vm::admission::NativeCallback {
        match self {
            Self::SortSequence { .. } => {
                crate::vm::admission::NativeCallback::Sort
            }
            _ => crate::vm::admission::NativeCallback::Filter,
        }
    }
}

/// The native call owns its result schema and relation to the original input.
#[derive(Clone, Copy)]
struct NativeOutput<'a> {
    call: usize,
    origin: usize,
    source: ValueSource<'a>,
    kind: NativeOutputKind,
}

// A Map result owns a physical layout, not the body it calls for each item.
#[derive(Clone, Copy, PartialEq)]
enum MapLayout {
    Sequence(u64),
    SequenceSelection(u64),
    Record { meaning: usize, constructor: usize },
}
struct MappedElement {
    // None shares the same invocation over every position of a repeated input.
    index: Option<usize>,
    results: Vec<CallResult>,
}
struct MappedOutput<'a> {
    call: usize,
    source: ValueSource<'a>,
    layout: MapLayout,
    elements: Vec<MappedElement>,
}

struct DefaultPart<'a> {
    call: usize,
    parent: Option<usize>,
    schema: Rc<Forest>,
    kind: crate::vm::admission::DefaultPartKind,
    selected: Option<Rc<(usize, crate::compile::dispatch::Selected)>>,
    intrinsic: Option<usize>,
    children: Vec<usize>,
    context: Option<usize>,
    function: Option<(usize, Rc<Forest>)>,
    declaration: Option<usize>,
    invocation: Option<Rc<crate::vm::admission::InvocationShape>>,
    global: Option<usize>,
    initializer_used: bool,
    values: Vec<ValueSource<'a>>,
    complete: bool,
    source_complete: bool,
}

/// Generation-checked constructor facts at the start of one run. Re-proofs
/// revisit main from its entry, so paused machine slots are not that entry.
#[derive(Default)]
pub(super) struct EntryFacts(Vec<(usize, usize)>);
impl EntryFacts {
    pub(super) fn collect(
        prepared: &crate::vm::admission::PreparedProgram,
        machine: &crate::vm::Machine,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let program = prepared.program();
        let mut facts = Self::default();
        if !crate::vm::admission::idle(machine)
            || prepared.has_initializers(machine, meter)?
        {
            return Ok(facts);
        }
        for global in crate::vm::admission::constructor_globals(
            program,
            program.main,
            meter,
        )? {
            meter.work(1)?;
            if let Some(key) = prepared
                .known_global(machine, program, global, meter)?
                .and_then(crate::vm::admission::switch_value_key)
            {
                if facts.0.is_empty() {
                    meter.nodes(1)?;
                }
                meter.edges(2)?;
                facts.0.push((global, key));
            }
        }
        Ok(facts)
    }
}

/// Settled constructor flow. An absent input is unreachable; an absent key in
/// an entered input is unknown. Joining different keys loses precision only.
#[derive(Default)]
struct Feasible {
    // None is the fast path for bodies without switches.
    blocks: Option<Vec<bool>>,
    edges: Vec<(usize, usize)>,
}
impl Feasible {
    fn block(&self, block: usize) -> bool {
        self.blocks
            .as_ref()
            .is_none_or(|blocks| blocks.get(block) == Some(&true))
    }
    fn edge(
        &self,
        from: usize,
        to: usize,
        meter: &RunMeter,
    ) -> Result<bool, RunError> {
        if self.blocks.is_none() {
            return Ok(true);
        }
        meter.work(
            u64::try_from(self.edges.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        Ok(self.edges.contains(&(from, to)))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one finite constructor-flow worklist"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn build(
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        meanings: &[ir::Type],
        index: usize,
        retained: Option<&EntryFacts>,
        meter: &Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        use crate::mir::{Operand, Rvalue, Statement, Terminator};
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(index),
                ..Locator::default()
            },
        };
        let body = program.bodies.get(index).ok_or_else(invalid)?;
        let mut switches = false;
        for block in &body.blocks {
            meter.work(1)?;
            switches |= matches!(block.terminator, Terminator::Switch { .. });
        }
        if !switches {
            return Ok(Self::default());
        }
        meter.nodes(1)?;
        let mut globals = Vec::new();
        for block in &body.blocks {
            for statement in &block.statements {
                meter.work(1)?;
                if let Statement::Store { definition, .. } = statement {
                    meter.work(
                        u64::try_from(globals.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if !globals.contains(definition) {
                        meter.edges(1)?;
                        globals.push(*definition);
                    }
                }
            }
        }
        if !globals.is_empty() || retained.is_some() {
            for global in crate::vm::admission::constructor_globals(
                program, index, meter,
            )? {
                meter.work(
                    u64::try_from(globals.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if !globals.contains(&global) {
                    meter.edges(1)?;
                    globals.push(global);
                }
            }
        }
        let extent = body
            .locals
            .len()
            .checked_add(globals.len())
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        let copy =
            |state: &[Option<usize>]| -> Result<Vec<Option<usize>>, RunError> {
                meter.nodes(1)?;
                meter.edges(state.len())?;
                meter.work(
                    u64::try_from(state.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                Ok(state.to_vec())
            };
        let operand = |value: Operand,
                       state: &[Option<usize>]|
         -> Result<Option<usize>, RunError> {
            meter.work(1)?;
            Ok(match value {
                Operand::Local(local) => {
                    *state.get(local).ok_or_else(invalid)?
                }
                Operand::Global(global) => {
                    meter.work(
                        u64::try_from(globals.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    globals
                        .iter()
                        .position(|index| *index == global)
                        .and_then(|slot| state[body.locals.len() + slot])
                }
                Operand::Const(constant) => {
                    crate::vm::admission::switch_value_key(
                        program.constants.get(constant).ok_or_else(invalid)?,
                    )
                }
                Operand::Capture(_) | Operand::Hidden(_) => None,
            })
        };
        let forget_globals =
            |state: &mut [Option<usize>]| -> Result<(), RunError> {
                meter.work(
                    u64::try_from(globals.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                state[body.locals.len()..].fill(None);
                Ok(())
            };
        meter.nodes(4)?;
        meter.edges(
            body.blocks
                .len()
                .checked_add(extent)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
        )?;
        let mut inputs = alloc::vec![None; body.blocks.len()];
        *inputs.first_mut().ok_or_else(invalid)? =
            Some(alloc::vec![None; extent]);
        if let Some(facts) = retained.filter(|_| index == program.main) {
            let state = inputs[0].as_mut().ok_or_else(invalid)?;
            for (slot, global) in globals.iter().enumerate() {
                meter.work(
                    u64::try_from(facts.0.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                state[body.locals.len() + slot] = facts
                    .0
                    .iter()
                    .find_map(|(index, key)| (index == global).then_some(*key));
            }
        }
        meter.edges(1)?;
        let mut pending = alloc::vec![0];
        let mut edges = Vec::new();
        let mut restricted = false;
        while let Some(from) = pending.pop() {
            meter.work(1)?;
            let block = body.blocks.get(from).ok_or_else(invalid)?;
            let mut state = copy(inputs[from].as_ref().ok_or_else(invalid)?)?;
            for statement in &block.statements {
                meter.work(1)?;
                if !globals.is_empty()
                    && crate::vm::admission::may_initialize(
                        program,
                        Some(statement),
                        &block.terminator,
                        meter,
                    )?
                {
                    forget_globals(&mut state)?;
                }
                match statement {
                    Statement::Assign(local, value) => {
                        let key = match value {
                            Rvalue::Use(value) => operand(*value, &state)?,
                            Rvalue::Construct { constructor, .. }
                            | Rvalue::Wrap { constructor, .. } => {
                                Some(*constructor)
                            }
                            _ => None,
                        };
                        if matches!(
                            value,
                            Rvalue::Admit { .. }
                                | Rvalue::Convert { .. }
                                | Rvalue::Cast { .. }
                                | Rvalue::Native { .. }
                        ) {
                            forget_globals(&mut state)?;
                        }
                        *state.get_mut(*local).ok_or_else(invalid)? = key;
                    }
                    Statement::Store { definition, value } => {
                        let key = operand(*value, &state)?;
                        meter.work(
                            u64::try_from(globals.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        let slot = globals
                            .iter()
                            .position(|index| index == definition)
                            .ok_or_else(invalid)?;
                        state[body.locals.len() + slot] = key;
                    }
                    Statement::Enter { .. } => forget_globals(&mut state)?,
                    _ => (),
                }
            }
            if !globals.is_empty()
                && crate::vm::admission::may_initialize(
                    program,
                    None,
                    &block.terminator,
                    meter,
                )?
            {
                forget_globals(&mut state)?;
            }
            meter.nodes(1)?;
            let mut targets = Vec::new();
            match &block.terminator {
                Terminator::Goto(target) => {
                    meter.edges(1)?;
                    targets.push(*target);
                }
                Terminator::Call {
                    callee,
                    dest,
                    target,
                    ..
                } => {
                    meter.work(
                        u64::try_from(globals.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    // A call cannot invalidate a global fact when none is known.
                    let preserves = state[body.locals.len()..]
                        .iter()
                        .all(Option::is_none)
                        || match callee {
                            crate::mir::Callee::Host(_) => true,
                            crate::mir::Callee::Native(declaration)
                                if shapes
                                    .get(index)
                                    .is_some_and(Option::is_some) =>
                            {
                                let shape = crate::vm::admission::call_context(
                                    program,
                                    shapes,
                                    (index, from),
                                    meanings,
                                    meter,
                                )?;
                                crate::vm::admission::native_callback(
                                    program,
                                    *declaration,
                                    meter,
                                )?
                                .is_none()
                                    && matches!(
                                    crate::vm::admission::native_members(
                                        program,
                                        *declaration,
                                        &shape,
                                        meter
                                    )?,
                                    crate::vm::admission::NativeMembers::None
                                )
                            }
                            _ => false,
                        };
                    if !preserves {
                        forget_globals(&mut state)?;
                    }
                    *state.get_mut(*dest).ok_or_else(invalid)? = None;
                    meter.edges(1)?;
                    targets.push(*target);
                }
                Terminator::Test { pass, fail, .. } => {
                    forget_globals(&mut state)?;
                    meter.edges(2)?;
                    targets.extend([*pass, *fail]);
                }
                Terminator::Switch {
                    value,
                    cases,
                    otherwise,
                } => {
                    meter.work(
                        u64::try_from(cases.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if let Some(key) = operand(*value, &state)? {
                        restricted = true;
                        if let Some(target) = cases
                            .iter()
                            .find_map(|(case, target)| {
                                (*case == key).then_some(*target)
                            })
                            .or(*otherwise)
                        {
                            meter.edges(1)?;
                            targets.push(target);
                        }
                    } else {
                        meter.edges(
                            cases
                                .len()
                                .checked_add(usize::from(otherwise.is_some()))
                                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
                        )?;
                        targets.extend(cases.iter().map(|case| case.1));
                        targets.extend(*otherwise);
                    }
                }
                Terminator::Return | Terminator::Unreachable => (),
            }
            for target in targets {
                meter.work(
                    u64::try_from(edges.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if !edges.contains(&(from, target)) {
                    meter.edges(1)?;
                    edges.push((from, target));
                }
                let input = inputs.get_mut(target).ok_or_else(invalid)?;
                let mut changed = false;
                if let Some(input) = input {
                    for (old, new) in input.iter_mut().zip(&state) {
                        meter.work(1)?;
                        if old.is_some() && old != new {
                            *old = None;
                            changed = true;
                        }
                    }
                } else {
                    *input = Some(copy(&state)?);
                    changed = true;
                }
                if changed {
                    meter.edges(1)?;
                    pending.push(target);
                }
            }
        }
        meter.nodes(1)?;
        meter.edges(inputs.len())?;
        meter.work(
            u64::try_from(inputs.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !restricted {
            meter.work(
                u64::try_from(inputs.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if inputs.iter().all(Option::is_some) {
                return Ok(Self::default());
            }
        }
        Ok(Self {
            blocks: Some(inputs.iter().map(Option::is_some).collect()),
            edges,
        })
    }
}

/// Incoming edges of authenticated blocks, in reference discovery order.
#[derive(Default)]
struct Predecessors {
    bodies: Vec<Vec<Vec<usize>>>,
}

impl Predecessors {
    fn add(
        &mut self,
        program: &crate::mir::Program,
        (body, block): (usize, usize),
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        use crate::mir::Terminator;
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(body),
                block: Some(block),
                ..Locator::default()
            },
        };
        meter.work(1)?;
        let blocks = &program.bodies.get(body).ok_or_else(invalid)?.blocks;
        let terminator = &blocks.get(block).ok_or_else(invalid)?.terminator;
        let mut edge = |target: usize| -> Result<(), RunError> {
            meter.work(1)?;
            if target >= blocks.len() {
                return Err(invalid());
            }
            if body >= self.bodies.len() {
                meter.nodes(body + 1 - self.bodies.len())?;
                self.bodies.resize_with(body + 1, Vec::new);
            }
            let targets = &mut self.bodies[body];
            if target >= targets.len() {
                meter.nodes(target + 1 - targets.len())?;
                targets.resize_with(target + 1, Vec::new);
            }
            let incoming = &mut targets[target];
            // Several switch arms (or both test arms) may lead here.
            if incoming.last() != Some(&block) {
                meter.edges(1)?;
                incoming.push(block);
            }
            Ok(())
        };
        match terminator {
            Terminator::Goto(target) | Terminator::Call { target, .. } => {
                edge(*target)?;
            }
            Terminator::Test { pass, fail, .. } => {
                edge(*pass)?;
                edge(*fail)?;
            }
            Terminator::Switch {
                cases, otherwise, ..
            } => {
                for (_, target) in cases {
                    edge(*target)?;
                }
                if let Some(target) = otherwise {
                    edge(*target)?;
                }
            }
            Terminator::Return | Terminator::Unreachable => (),
        }
        Ok(())
    }

    fn extend(
        mut index: Option<&mut OnceCell<Self>>,
        program: &crate::mir::Program,
        references: &mut Vec<(usize, usize)>,
        discovered: Vec<(usize, usize)>,
        meter: &RunMeter,
    ) -> Result<(), RunError> {
        for site in discovered {
            meter.work(
                u64::try_from(references.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !references.contains(&site) {
                meter.edges(1)?;
                if let Some(index) =
                    index.as_deref_mut().and_then(OnceCell::get_mut)
                {
                    index.add(program, site, meter)?;
                }
                references.push(site);
            }
        }
        Ok(())
    }

    fn get<'p>(
        index: Option<&'p OnceCell<Self>>,
        program: &'p crate::mir::Program,
        references: &'p [(usize, usize)],
        body: usize,
        target: usize,
        meter: &'p RunMeter,
    ) -> Result<impl Iterator<Item = Result<usize, RunError>> + 'p, RunError>
    {
        // Short lists can be scanned without allocating an incoming-edge table.
        let (scan, indexed): (&[_], &[usize]) =
            if let Some(cell) = index.filter(|_| references.len() > 32) {
                if cell.get().is_none() {
                    meter.nodes(1)?;
                    let mut incoming = Self::default();
                    for &site in references {
                        incoming.add(program, site, meter)?;
                    }
                    let _ = cell.set(incoming);
                }
                meter.work(1)?;
                (
                    &[],
                    cell.get()
                        .and_then(|index| index.bodies.get(body))
                        .and_then(|targets| targets.get(target))
                        .map_or(&[], Vec::as_slice),
                )
            } else {
                (references, &[])
            };
        let scanned = scan
            .iter()
            .map(move |&(owner, block)| {
                use crate::mir::Terminator;
                meter.work(1)?;
                if owner != body {
                    return Ok(None);
                }
                let prior = program
                    .bodies
                    .get(body)
                    .and_then(|b| b.blocks.get(block))
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?;
                let reaches = match &prior.terminator {
                    Terminator::Goto(to)
                    | Terminator::Call { target: to, .. } => *to == target,
                    Terminator::Test { pass, fail, .. } => {
                        *pass == target || *fail == target
                    }
                    Terminator::Switch {
                        cases, otherwise, ..
                    } => {
                        meter.work(
                            u64::try_from(cases.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        *otherwise == Some(target)
                            || cases.iter().any(|(_, to)| *to == target)
                    }
                    Terminator::Return | Terminator::Unreachable => false,
                };
                Ok(reaches.then_some(block))
            })
            .filter_map(Result::transpose);
        Ok(scanned.chain(indexed.iter().map(|&p| {
            meter.work(1)?;
            Ok(p)
        })))
    }
}

pub(super) struct Trace<'a> {
    predecessors: Option<OnceCell<Predecessors>>,
    program: &'a crate::mir::Program,
    pub(super) contexts: Vec<Context<'a>>,
    pub(super) calls: Vec<Call>,
    views: Vec<CallableView<'a>>,
    guard_entries: Vec<(usize, usize)>,
    outputs: Vec<NativeOutput<'a>>,
    mapped_outputs: Vec<MappedOutput<'a>>,
    defaults: Vec<DefaultPart<'a>>,
    shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
    machine: Option<&'a crate::vm::Machine>,
    prepared: Option<&'a crate::vm::admission::PreparedProgram>,
    facts: Option<Rc<EntryFacts>>,
    prelude: Rc<Prelude>,
    /// The input main's last line is applied to, and whether that
    /// application's targets are all known.
    input: Option<&'a Value>,
    input_complete: bool,
    /// Contexts of the input's and replies' callables: code the run may
    /// enter from outside the traced calls.
    roots: Vec<usize>,
    /// Global initializers a context's reads may run: (reader, initializer).
    global_entries: Vec<(usize, usize)>,
    /// Sites that run code the graph does not model: (context, site).
    unmodeled: Vec<(usize, Locator)>,
    /// `Admit` sites whose callee had no complete source when a pass read
    /// it: (context, (body, block, statement), still open). Every pass
    /// reads every site again, so a site a later pass completes is closed.
    unadmitted: Vec<(usize, (usize, usize, usize), bool)>,
    /// The contexts main's result is applied to the input in: code that
    /// runs only once main has returned.
    applied: Vec<usize>,
    /// Contexts that read a global main stores as main stored it
    /// ([`Self::stored_by_main`]); each must run only after main returned.
    stored_reads: Vec<usize>,
    /// Successful VM preflights only. These authentic values stay immutably
    /// borrowed with this proof's program, including each packed view's types.
    preflight_values: Vec<&'a Value>,
    stored_roots: Vec<StoredRoots<'a>>,
}

/// Successful value/type validation and retention under this proof's owners.
struct StoredRoots<'a> {
    value: &'a Value,
    expected: Forest,
}
/// Main's run context and the stores of one global in main: (block,
/// statement, stored value) each.
type MainStores = (usize, Vec<(usize, usize, crate::mir::Operand)>);

/// A witness of possible entry in this proof. Staging code creates no witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnteredBy {
    Run,
    Root,
    Global(usize),
    Call(usize),
    Predicate(usize),
}
pub(super) struct Context<'a> {
    pub(super) entered_by: Option<EnteredBy>,
    pub(super) returned_complete: bool,
    feasible: Rc<Feasible>,
    // Validated source/target schemas depend only on this context and copy site.
    outcome_copies: core::cell::RefCell<Vec<(usize, usize, Rc<Forest>)>>,
    pub(super) body: usize,
    pub(super) meanings: Rc<Forest>,
    origin: Option<ValueSource<'a>>,
    arguments: Vec<Option<ArgumentSource<'a>>>,
}
impl<'a> Trace<'a> {
    #[expect(
        clippy::too_many_lines,
        reason = "one plan step; selection, cycle check, owner and children share slot state"
    )]
    fn default_part(
        &mut self,
        program: &'a crate::mir::Program,
        call: usize,
        parent: Option<usize>,
        schema: Forest,
        slot: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        use crate::vm::admission::{DefaultPartKind as Kind, DefaultTarget};
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let site = self.calls.get(call).ok_or_else(invalid)?.site;
        let ty = schema.0.first().ok_or_else(invalid)?;
        let plan = crate::vm::admission::default_part_plan(
            program,
            self.shapes,
            site,
            ty,
            &self.prelude,
            meter,
            self.prepared,
        )?;
        let (kind, selected, intrinsic, mut parts) = match plan {
            Some(plan) => {
                (plan.kind, plan.selected, plan.intrinsic, plan.parts)
            }
            None => (Kind::Pending, None, None, Forest::default()),
        };
        // Only structural descent can cycle. Written selection precedes this
        // check, since an actual implementation may terminate recursive data.
        let mut cycle = false;
        if !matches!(kind, Kind::Written | Kind::Leaf(_) | Kind::Pending) {
            let mut prior = parent;
            while let Some(index) = prior {
                meter.work(1)?;
                let ancestor = self.defaults.get(index).ok_or_else(invalid)?;
                if crate::vm::admission::types_equal(
                    &ancestor.schema.0[0],
                    ty,
                    meter,
                )? {
                    cycle = true;
                    break;
                }
                prior = ancestor.parent;
            }
        }
        meter.nodes(4)?;
        meter.edges(parts.0.len())?;
        let index = slot.unwrap_or(self.defaults.len());
        let owner = DefaultPart {
            call,
            parent,
            schema: Rc::new(schema),
            kind: if cycle { Kind::Pending } else { kind },
            selected: selected.map(Rc::new),
            intrinsic,
            children: Vec::new(),
            context: None,
            function: None,
            declaration: None,
            invocation: None,
            global: None,
            initializer_used: false,
            values: Vec::new(),
            complete: false,
            source_complete: false,
        };
        if slot.is_some() {
            self.defaults[index] = owner;
        } else {
            self.defaults.push(owner);
        }
        if cycle {
            return Ok(index);
        }
        if matches!(kind, Kind::Written) {
            let selected = Rc::clone(
                self.defaults[index].selected.as_ref().ok_or_else(invalid)?,
            );
            if let Some(target) = crate::vm::admission::default_target(
                program,
                self.shapes,
                &selected,
                &self.defaults[index].schema.0[0],
                meter,
            )? {
                match target {
                    DefaultTarget::Definition {
                        body,
                        meanings,
                        invocation,
                    } => {
                        meter.nodes(2)?;
                        let context = self.insert(
                            body,
                            Rc::new(meanings),
                            Some(ValueSource::DefaultPart(index)),
                            Vec::new(),
                            meter,
                        )?;
                        self.defaults[index].context = Some(context);
                        self.defaults[index].invocation =
                            Some(Rc::new(invocation));
                    }
                    DefaultTarget::Function {
                        body,
                        meanings,
                        invocation,
                    } => {
                        meter.nodes(2)?;
                        self.defaults[index].function =
                            Some((body, Rc::new(meanings)));
                        self.defaults[index].invocation =
                            Some(Rc::new(invocation));
                    }
                    DefaultTarget::Declared {
                        declaration,
                        invocation,
                    } => {
                        meter.nodes(1)?;
                        self.defaults[index].declaration = Some(declaration);
                        self.defaults[index].invocation =
                            Some(Rc::new(invocation));
                    }
                    DefaultTarget::Global {
                        definition,
                        context,
                        invocation,
                    } => {
                        self.defaults[index].global = Some(definition);
                        self.defaults[index].invocation =
                            Some(Rc::new(invocation));
                        if let Some((body, meanings)) = context {
                            meter.nodes(1)?;
                            let context = self.insert(
                                body,
                                Rc::new(meanings),
                                Some(ValueSource::DefaultPart(index)),
                                Vec::new(),
                                meter,
                            )?;
                            self.defaults[index].context = Some(context);
                        }
                    }
                }
            }
        }
        // Children are queued by the owner loop, rather than recursively built.
        // Move their Forest into a flat temporary owner until that loop consumes it.
        meter.nodes(
            parts
                .0
                .len()
                .checked_mul(3)
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?,
        )?;
        meter.edges(parts.0.len())?;
        for ty in parts.0.drain(..) {
            let child = self.defaults.len();
            self.defaults.push(DefaultPart {
                call,
                parent: Some(index),
                schema: Rc::new(Forest(alloc::vec![ty])),
                kind: Kind::Pending,
                selected: None,
                intrinsic: None,
                children: Vec::new(),
                context: None,
                function: None,
                declaration: None,
                invocation: None,
                global: None,
                initializer_used: false,
                values: Vec::new(),
                complete: false,
                source_complete: false,
            });
            self.defaults[index].children.push(child);
        }
        Ok(index)
    }

    /// Build the flat default part tree of `call`'s output; returns its root.
    fn build_default(
        &mut self,
        program: &'a crate::mir::Program,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let owner = &self.calls[call];
        let schema = crate::vm::admission::default_output_type(
            program,
            self.shapes,
            owner.site,
            &self.contexts[owner.context].meanings.0,
            &owner.shape,
            meter,
            self.prepared,
        )?;
        let root =
            self.default_part(program, call, None, schema, None, meter)?;
        let mut cursor = root + 1;
        while cursor < self.defaults.len() {
            // Placeholder children keep occurrence identity while the same
            // flat builder processes arbitrary structural depth.
            let parent = self.defaults[cursor].parent;
            let schema = crate::vm::admission::copy_type(
                &self.defaults[cursor].schema.0[0],
                meter,
            )?;
            self.default_part(
                program,
                call,
                parent,
                schema,
                Some(cursor),
                meter,
            )?;
            cursor += 1;
        }
        Ok(root)
    }
    fn default_root(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, bool, Vec<usize>), RunError> {
        use crate::vm::admission::DefaultPartKind as Kind;
        let mut root = None;
        for (index, part) in self.defaults.iter().enumerate() {
            meter.work(1)?;
            if part.call == call && part.parent.is_none() {
                root = Some(index);
                break;
            }
        }
        let root = if let Some(root) = root {
            root
        } else {
            self.build_default(program, call, meter)?
        };
        meter.nodes(1)?;
        let mut targets = Vec::new();
        for index in (root..self.defaults.len()).rev() {
            meter.work(1)?;
            if self.defaults[index].call != call {
                continue;
            }
            let mut ready = match self.defaults[index].kind {
                Kind::Pending => false,
                Kind::Leaf(_) => {
                    self.defaults[index].intrinsic.is_none()
                        || self.prepared.is_some()
                }
                Kind::Written => {
                    self.defaults[index].function.is_some()
                        || self.defaults[index].declaration.is_some()
                }
                _ => true,
            };
            let mut source_ready = ready;
            if let Some(definition) = self.defaults[index].global {
                let owner = &self.calls[call];
                let site = owner.site;
                let context = owner.context;
                let before =
                    program.bodies[site.0].blocks[site.1].statements.len();
                self.defaults[index].initializer_used = false;
                let (values, complete) = self.sources(
                    program,
                    references,
                    OperandUse {
                        default: Some(index),
                        context,
                        block: site.1,
                        before,
                        operand: crate::mir::Operand::Global(definition),
                        fields: Vec::new(),
                    },
                    meter,
                )?;
                for value in values {
                    self.default_value(index, value, meter)?;
                }
                source_ready = complete;
                ready = complete || self.defaults[index].initializer_used;
                if let Some(context) = self.defaults[index].context {
                    // The actual unset initializer must enter; an initialized
                    // slot instead returns its stored value without applying it.
                    if self.defaults[index].values.iter().any(|source| {
                        matches!(source,
                        ValueSource::DefaultPart(part) if *part == index)
                    }) {
                        ready = false;
                    }
                    if self.defaults[index].initializer_used {
                        meter.edges(1)?;
                        targets.push(context);
                    }
                }
            } else if let Some(context) = self.defaults[index].context {
                meter.edges(1)?;
                targets.push(context);
                let (values, complete) =
                    self.return_sources(program, references, context, meter)?;
                for value in values {
                    self.default_value(index, value, meter)?;
                }
                source_ready = complete;
                ready = true;
            }
            if self.defaults[index].declaration.is_some() {
                source_ready = false;
            }
            for child in &self.defaults[index].children {
                meter.work(1)?;
                ready &= self.defaults[*child].complete;
                if !matches!(self.defaults[index].kind, Kind::Array(0)) {
                    source_ready &= self.defaults[*child].source_complete;
                }
            }
            self.defaults[index].complete = ready;
            self.defaults[index].source_complete = source_ready;
        }
        Ok((root, self.defaults[root].complete, targets))
    }

    fn default_value(
        &mut self,
        part: usize,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.defaults[part].values.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !self.defaults[part].values.contains(&source) {
            meter.edges(1)?;
            self.defaults[part].values.push(source);
        }
        Ok(())
    }

    fn default_facts(
        &self,
        meter: &RunMeter,
    ) -> Result<(usize, usize, usize, usize), RunError> {
        let mut values = 0usize;
        let mut ready = 0usize;
        let mut sources = 0usize;
        for part in &self.defaults {
            meter.work(1)?;
            values = values
                .checked_add(part.values.len())
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            ready = ready
                .checked_add(usize::from(part.complete))
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            sources = sources
                .checked_add(usize::from(part.source_complete))
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
        }
        Ok((self.defaults.len(), values, ready, sources))
    }

    #[cfg(test)]
    fn default_snapshot(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<DefaultPart<'a>>, RunError> {
        meter.nodes(1)?;
        meter.edges(self.defaults.len())?;
        let mut parts = Vec::new();
        for part in &self.defaults {
            meter.nodes(3)?;
            meter.edges(part.children.len() + part.values.len())?;
            meter.work(
                u64::try_from(part.children.len() + part.values.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            parts.push(DefaultPart {
                call: part.call,
                parent: part.parent,
                schema: Rc::clone(&part.schema),
                kind: part.kind,
                selected: part.selected.as_ref().map(Rc::clone),
                intrinsic: part.intrinsic,
                children: part.children.clone(),
                context: part.context,
                function: part
                    .function
                    .as_ref()
                    .map(|(body, meanings)| (*body, Rc::clone(meanings))),
                declaration: part.declaration,
                invocation: part.invocation.as_ref().map(Rc::clone),
                global: part.global,
                initializer_used: part.initializer_used,
                values: part.values.clone(),
                complete: part.complete,
                source_complete: part.source_complete,
            });
        }
        Ok(parts)
    }
    /// The first traced site whose walk the graph does not model: a call
    /// left incomplete, or, for an input run, main's result applied to the
    /// input with an unknown target. Only calls of live contexts count.
    pub(super) fn first_incomplete(
        &self,
        program: &crate::mir::Program,
        meter: &RunMeter,
    ) -> Result<Option<Locator>, RunError> {
        self.first_incomplete_using(program, true, meter)
    }

    /// Staging retains code without granting entry. Selected initializers
    /// still require closed executable contexts before a machine is published.
    pub(super) fn first_incomplete_staged(
        &self,
        program: &crate::mir::Program,
        meter: &RunMeter,
    ) -> Result<Option<Locator>, RunError> {
        self.first_incomplete_using(program, false, meter)
    }

    fn first_incomplete_using(
        &self,
        program: &crate::mir::Program,
        retained_roots: bool,
        meter: &RunMeter,
    ) -> Result<Option<Locator>, RunError> {
        let tables = program.tables.borrow();
        let locate = |body: usize, block: Option<usize>| {
            let node = block.and_then(|block| {
                program.bodies.get(body)?.blocks.get(block)?.nodes.last()
            });
            Locator {
                body: Some(body),
                block,
                node: node.copied(),
                span: node
                    .and_then(|node| tables.nodes.get(*node))
                    .map(|node| node.span)
                    .unwrap_or_default(),
                ..Locator::default()
            }
        };
        // Live code: what the run enters, and what a root's code reaches
        // through the same edges entry follows (traced calls, guard tests,
        // global initializers). Other contexts retain code for its bindings
        // only; whatever runs of it is entered through some traced call.
        meter.nodes(1)?;
        meter.edges(self.contexts.len())?;
        let mut live: Vec<bool> = self
            .contexts
            .iter()
            .map(|context| context.entered_by.is_some())
            .collect();
        for &root in &self.roots {
            meter.work(1)?;
            if retained_roots {
                live[root] = true;
            }
        }
        let mut progress = true;
        while progress {
            progress = false;
            for call in &self.calls {
                meter.work(1)?;
                if !live[call.context] {
                    continue;
                }
                for &target in &call.targets {
                    meter.work(1)?;
                    progress |= !core::mem::replace(&mut live[target], true);
                }
            }
            for &(owner, target) in
                self.guard_entries.iter().chain(&self.global_entries)
            {
                meter.work(1)?;
                if live[owner] {
                    progress |= !core::mem::replace(&mut live[target], true);
                }
            }
        }
        for call in &self.calls {
            meter.work(1)?;
            if live[call.context] && !call.complete {
                return Ok(Some(locate(call.site.0, Some(call.site.1))));
            }
        }
        for &(context, at) in &self.unmodeled {
            meter.work(1)?;
            if live[context] {
                return Ok(Some(at));
            }
        }
        for &(context, site, open) in &self.unadmitted {
            meter.work(1)?;
            if open && live[context] {
                return Ok(Some(site_locator(program, site)));
            }
        }
        if let Some(reader) = self.early_stored_read(retained_roots, meter)? {
            return Ok(Some(locate(self.contexts[reader].body, None)));
        }
        if !self.input_complete {
            return Ok(Some(locate(program.main, None)));
        }
        Ok(None)
    }

    /// Main's run context and each store of global `definition` in main,
    /// as (block, statement, value), when this run's main stores it on every
    /// path to its return and it has no initializer body: then nothing but
    /// main writes it. `None` otherwise, or outside a run.
    fn stored_by_main(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        if self.prepared.is_none()
            || program.globals.get(definition).copied().flatten().is_some()
        {
            return Ok(None);
        }
        let mut main = None;
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if context.body == program.main
                && context.entered_by == Some(EnteredBy::Run)
                && context.origin.is_none()
                && context.arguments.is_empty()
            {
                main = Some(index);
                break;
            }
        }
        let Some(main) = main else {
            return self.stored_by_initializer(program, definition, meter);
        };
        self.stores_in_entry(program, main, definition, meter)
    }

    fn stored_by_initializer(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        if !self
            .prepared
            .is_some_and(crate::vm::admission::PreparedProgram::retained)
        {
            return Ok(None);
        }
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if context.entered_by != Some(EnteredBy::Run)
                || context.origin.is_some()
                || !context.arguments.is_empty()
            {
                continue;
            }
            meter.work(
                u64::try_from(program.inits.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if program.inits.iter().any(|(_, body)| *body == context.body) {
                if let Some(stores) =
                    self.stores_in_entry(program, index, definition, meter)?
                {
                    return Ok(Some(stores));
                }
            }
        }
        Ok(None)
    }

    fn stores_in_entry(
        &self,
        program: &crate::mir::Program,
        main: usize,
        definition: usize,
        meter: &RunMeter,
    ) -> Result<Option<MainStores>, RunError> {
        use crate::mir::{Statement, Terminator};
        let body =
            program
                .bodies
                .get(self.contexts[main].body)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                })?;
        let mut stores = Vec::new();
        for (block, current) in body.blocks.iter().enumerate() {
            for (statement, kind) in current.statements.iter().enumerate() {
                meter.work(1)?;
                if let Statement::Store {
                    definition: stored,
                    value,
                } = kind
                {
                    if *stored == definition {
                        meter.edges(1)?;
                        stores.push((block, statement, *value));
                    }
                }
            }
        }
        // A return reached from the entry without passing a store would
        // leave the global unset.
        meter.nodes(1)?;
        meter.edges(body.blocks.len())?;
        let mut seen = alloc::vec![false; body.blocks.len()];
        let mut pending = alloc::vec![0usize];
        while let Some(block) = pending.pop() {
            meter.work(
                u64::try_from(stores.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?
                    .saturating_add(1),
            )?;
            if core::mem::replace(
                seen.get_mut(block).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?,
                true,
            ) || stores.iter().any(|store| store.0 == block)
            {
                continue;
            }
            match &body.blocks[block].terminator {
                Terminator::Return => return Ok(None),
                Terminator::Goto(target) | Terminator::Call { target, .. } => {
                    pending.push(*target);
                }
                Terminator::Switch {
                    cases, otherwise, ..
                } => {
                    meter.work(
                        u64::try_from(cases.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    pending.extend(cases.iter().map(|case| case.1));
                    pending.extend(*otherwise);
                }
                Terminator::Test { pass, fail, .. } => {
                    pending.push(*pass);
                    pending.push(*fail);
                }
                Terminator::Unreachable => (),
            }
        }
        Ok((!stores.is_empty()).then_some((main, stores)))
    }

    /// A context that reads a global as main stored it but may run before
    /// main returns: one reachable from main or a module init, or from a
    /// callable root, through the edges `first_incomplete` follows. Code
    /// reached only from main's result applied to the input runs after
    /// main returned, with each such global stored.
    fn early_stored_read(
        &self,
        retained_roots: bool,
        meter: &RunMeter,
    ) -> Result<Option<usize>, RunError> {
        if self.stored_reads.is_empty() {
            return Ok(None);
        }
        meter.nodes(1)?;
        meter.edges(self.contexts.len())?;
        let mut early: Vec<bool> = Vec::with_capacity(self.contexts.len());
        for (index, context) in self.contexts.iter().enumerate() {
            meter.work(
                u64::try_from(self.applied.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            early.push(
                context.entered_by == Some(EnteredBy::Run)
                    && !self.applied.contains(&index),
            );
        }
        for &root in &self.roots {
            meter.work(1)?;
            if !retained_roots {
                continue;
            }
            if self
                .prepared
                .is_some_and(crate::vm::admission::PreparedProgram::retained)
            {
                meter.work(
                    u64::try_from(self.applied.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                if self.applied.contains(&root) {
                    continue;
                }
            }
            early[root] = true;
        }
        let mut progress = true;
        while progress {
            progress = false;
            for call in &self.calls {
                meter.work(1)?;
                if !early[call.context] {
                    continue;
                }
                for &target in &call.targets {
                    meter.work(1)?;
                    progress |= !core::mem::replace(&mut early[target], true);
                }
            }
            for &(owner, target) in
                self.guard_entries.iter().chain(&self.global_entries)
            {
                meter.work(1)?;
                if early[owner] {
                    progress |= !core::mem::replace(&mut early[target], true);
                }
            }
        }
        for &reader in &self.stored_reads {
            meter.work(1)?;
            if early[reader] {
                return Ok(Some(reader));
            }
        }
        Ok(None)
    }

    /// For the run's main context, apply its result to the input: the
    /// VM's own call once main returns. Its targets are entered by the run;
    /// whether every one is known is the result.
    fn apply_input(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(input) = self.input else {
            return Ok(true);
        };
        let owner = &self.contexts[context];
        if owner.body != program.main
            || owner.entered_by != Some(EnteredBy::Run)
        {
            return Ok(self.input_complete);
        }
        // The VM tests the input against its spot's own limit before the
        // call (`Machine::apply_input`); those test bodies run here.
        if let Some(entry) = program.input {
            let tables = program.tables.borrow();
            let Some(ir::Predicate::Function { parameter, .. }) =
                tables.entries.get(entry).map(|entry| &entry.predicate)
            else {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            };
            self.enter_tests(
                program,
                context,
                (0, 0),
                (Some(entry), parameter, None),
                meter,
            )?;
        }
        let owner = &self.contexts[context];
        let ty = crate::vm::admission::local_context(
            program,
            self.shapes,
            owner.body,
            0,
            &owner.meanings.0,
            meter,
        )?;
        let shape = Rc::new(crate::vm::admission::input_application(
            ty.0.first().ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?,
            &program.tables.borrow(),
            meter,
        )?);
        let (sources, ready) =
            self.return_fields(program, references, context, &[], meter)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        let supplied = [Some(ArgumentSource::Sources(alloc::vec![
            ValueSource::Value(input)
        ]))];
        let (targets, _, applied) = self.apply_sources(
            program,
            references,
            context,
            Application {
                shape: &shape,
                supplied: &supplied,
            },
            sources,
            meter,
        )?;
        // Main's result is always applied: no known target is not complete.
        let known = !targets.is_empty();
        for target in targets {
            self.enter(target, EnteredBy::Run, meter)?;
            meter.work(
                u64::try_from(self.applied.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !self.applied.contains(&target) {
                meter.edges(1)?;
                self.applied.push(target);
            }
        }
        Ok(ready && applied && known)
    }

    pub(super) const fn default_operations(&self) -> usize {
        self.defaults.len()
    }

    pub(super) fn default_operation(
        &self,
        index: usize,
        meter: &RunMeter,
    ) -> Result<
        Option<(usize, usize, &crate::vm::admission::InvocationShape)>,
        RunError,
    > {
        meter.work(1)?;
        let Some(part) = self.defaults.get(index) else {
            return Ok(None);
        };
        Ok(part.intrinsic.or(part.declaration).map(|declaration| {
            (
                part.call,
                declaration,
                part.invocation
                    .as_deref()
                    .unwrap_or_else(|| self.calls[part.call].shape.as_ref()),
            )
        }))
    }

    /// The prelude declaration a `Self.x` dispatch at this traced call runs:
    /// the VM selects its row by the context's witness meaning alone
    /// (`x + 1` lowers `1` to `from_integer` on the operand's meaning).
    /// `None` for any other call; an unresolved row left the call incomplete.
    pub(super) fn meaning_intrinsic(
        &self,
        program: &crate::mir::Program,
        index: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let call = self.calls.get(index).ok_or_else(invalid)?;
        let block = program
            .bodies
            .get(call.site.0)
            .and_then(|body| body.blocks.get(call.site.1))
            .ok_or_else(invalid)?;
        if !matches!(
            block.terminator,
            crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Dispatch {
                    witness: crate::mir::Witness::Meaning(_),
                    ..
                },
                ..
            }
        ) {
            return Ok(None);
        }
        let meanings = &self
            .contexts
            .get(call.context)
            .ok_or_else(invalid)?
            .meanings;
        let selected = crate::vm::admission::dispatched_adapter_context(
            program,
            self.shapes,
            (call.site, &meanings.0),
            &call.shape,
            (None, None),
            &self.prelude,
            meter,
        )?;
        let Some(crate::vm::admission::DispatchedRow::Declared(declaration)) =
            selected
        else {
            return Ok(None);
        };
        let tables = program.tables.borrow();
        let namespace = tables
            .declarations
            .get(declaration)
            .ok_or_else(invalid)?
            .namespace;
        Ok(
            (Some(namespace) == tables.prelude_namespace)
                .then_some(declaration),
        )
    }

    fn default_leaf_schema(
        &self,
        source: DefaultSource,
        meter: &RunMeter,
    ) -> Result<(&ir::Type, bool), RunError> {
        meter.work(1)?;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let call = self.calls.get(source.call).ok_or_else(invalid)?;
        if let Some(index) = source.part {
            let part = self
                .defaults
                .get(index)
                .filter(|part| part.call == source.call)
                .ok_or_else(invalid)?;
            Ok((
                &part.schema.0[0],
                part.complete && part.source_complete && call.complete,
            ))
        } else {
            Ok((call.shape.result(), call.complete))
        }
    }

    #[cfg(test)]
    pub(super) fn default_pre_reply_sources(
        &mut self,
        call: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(usize, bool, bool), RunError> {
        let mut root = None;
        for (index, part) in self.defaults.iter().enumerate() {
            meter.work(1)?;
            if part.call == call && part.parent.is_none() {
                root = Some(index);
                break;
            }
        }
        let source = ValueSource::DefaultPart(root.ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?);
        let returned = self.source_work(
            program,
            references,
            SourceWork::Emit {
                source,
                fields: Vec::new(),
                goal: 0,
            },
            meter,
        )?;
        let preflight =
            self.preflight_source(source, program, references, meter)?;
        Ok((returned.values.len(), returned.complete, preflight))
    }

    #[cfg(test)]
    pub(super) fn default_intrinsic(
        &self,
        index: usize,
        meter: &RunMeter,
    ) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let call = self.calls.get(index).ok_or_else(invalid)?;
        let mut selected = None;
        for result in &call.results {
            meter.work(1)?;
            if let CallResult::DefaultLeaf(source) = result {
                if source.call != index {
                    return Err(invalid());
                }
                if let Some(declaration) = source.evidence.intrinsic {
                    if source.evidence.selected.is_none() {
                        return Err(invalid());
                    }
                    if selected.is_some_and(|prior| prior != declaration) {
                        return Err(invalid());
                    }
                    selected = Some(declaration);
                }
            }
        }
        for part in &self.defaults {
            meter.work(1)?;
            if part.call == index {
                if let Some(declaration) = part.intrinsic {
                    if selected.is_some_and(|prior| prior != declaration) {
                        return Err(invalid());
                    }
                    selected = Some(declaration);
                }
            }
        }
        Ok(selected)
    }

    /// Activation is monotone and independent of context canonicalization. An
    /// existing retained context must still progress when a real edge enters it.
    fn enter(
        &mut self,
        context: usize,
        by: EnteredBy,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let owner = self.contexts.get_mut(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        if owner.entered_by.is_some() {
            return Ok(false);
        }
        meter.edges(1)?;
        owner.entered_by = Some(by);
        Ok(true)
    }

    fn enter_call_targets(
        &mut self,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let owner =
            self.calls
                .get(call)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                })?;
        if self.contexts[owner.context].entered_by.is_none() {
            return Ok(false);
        }
        let mut progress = false;
        for index in 0..self.calls[call].targets.len() {
            meter.work(1)?;
            let target = self.calls[call].targets[index];
            progress |= self.enter(target, EnteredBy::Call(call), meter)?;
        }
        Ok(progress)
    }

    /// The code a referenced block runs besides its call, by `site_code`
    /// of every statement and the terminator: test bodies are entered as
    /// predicate contexts of `context`, an admitted spot's guards through
    /// the admitted callee, and an unmodeled form refuses at its site.
    fn site_code(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        (body, block): (usize, usize),
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use crate::vm::admission::SiteCode;
        let invalid = || RunError::InvalidReference {
            at: Locator {
                body: Some(body),
                block: Some(block),
                ..Locator::default()
            },
        };
        let current = program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .ok_or_else(invalid)?;
        let mut progress = false;
        for index in 0..=current.statements.len() {
            meter.work(1)?;
            let code = current.statements.get(index).map_or_else(
                || crate::vm::admission::terminator_code(&current.terminator),
                crate::vm::admission::statement_code,
            );
            match code {
                SiteCode::Nothing | SiteCode::Call => {}
                SiteCode::Entry { entry, value } => {
                    let tables = program.tables.borrow();
                    let entered =
                        tables.entries.get(entry).ok_or_else(invalid)?;
                    // A component the path reaches has no operand source.
                    let value = entered.path.is_empty().then_some(value);
                    progress |= self.enter_tests(
                        program,
                        context,
                        (block, index),
                        (Some(entry), &entered.predicate, value),
                        meter,
                    )?;
                }
                SiteCode::Test { predicate, value } => {
                    progress |= self.enter_tests(
                        program,
                        context,
                        (block, index),
                        (None, predicate, Some(value)),
                        meter,
                    )?;
                }
                SiteCode::Admit { dest } => {
                    // Reading the admitted callee admits the spot as the VM
                    // does here, entering its guards (`guard_argument`), even
                    // when no call reads it later.
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    let (_, complete) = self.sources(
                        program,
                        references,
                        OperandUse {
                            default: None,
                            context,
                            block,
                            before: index + 1,
                            operand: crate::mir::Operand::Local(dest),
                            fields: alloc::vec![0],
                        },
                        meter,
                    )?;
                    // The callee may be the result of a call a later pass
                    // completes, so this answer holds for this pass only.
                    self.settle_admit(
                        context,
                        (body, block, index),
                        complete,
                        meter,
                    )?;
                }
                SiteCode::Unmodeled => {
                    self.refuse_site(
                        program,
                        context,
                        (body, block, index),
                        meter,
                    )?;
                }
            }
        }
        Ok(progress)
    }
    /// Enter the test bodies a predicate runs on `value` at a site of
    /// `context` (`predicate_test_contexts`, as `guard_argument` does).
    fn enter_tests(
        &mut self,
        program: &'a crate::mir::Program,
        context: usize,
        (block, before): (usize, usize),
        (entry, predicate, value): (
            Option<usize>,
            &ir::Predicate,
            Option<crate::mir::Operand>,
        ),
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let owner = self.contexts.get(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        let witnesses = crate::vm::admission::site_witnesses(
            program,
            owner.body,
            &owner.meanings.0,
            predicate,
            meter,
        )?;
        let mut tests = Vec::new();
        crate::vm::admission::predicate_test_contexts(
            program,
            self.shapes,
            (entry, predicate, &witnesses),
            crate::vm::admission::TestReach::Value,
            meter,
            |body, meanings, _| {
                meter.nodes(1)?;
                meter.edges(1)?;
                tests.push((body, Rc::new(meanings)));
                Ok(())
            },
        )?;
        let known = self.guard_entries.len();
        for (body, meanings) in tests {
            let mut arguments = Vec::new();
            if let Some(operand) = value {
                meter.nodes(1)?;
                meter.edges(1)?;
                arguments.push(Some(ArgumentSource::Operand(OperandUse {
                    default: None,
                    context,
                    block,
                    before,
                    operand,
                    fields: Vec::new(),
                })));
            }
            let target = self.insert(body, meanings, None, arguments, meter)?;
            self.record_guard_entry(context, target, meter)?;
        }
        Ok(self.guard_entries.len() != known)
    }
    fn refuse_site(
        &mut self,
        program: &crate::mir::Program,
        context: usize,
        site: (usize, usize, usize),
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let at = site_locator(program, site);
        meter.work(
            u64::try_from(self.unmodeled.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !self.unmodeled.contains(&(context, at)) {
            meter.nodes(1)?;
            meter.edges(1)?;
            self.unmodeled.push((context, at));
        }
        Ok(())
    }
    /// Record this pass's answer for the `Admit` at `site` of `context`:
    /// open while its callee has no complete source, closed once it has.
    fn settle_admit(
        &mut self,
        context: usize,
        site: (usize, usize, usize),
        complete: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(
            u64::try_from(self.unadmitted.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some(known) = self
            .unadmitted
            .iter_mut()
            .find(|known| known.0 == context && known.1 == site)
        {
            known.2 = !complete;
        } else if !complete {
            meter.nodes(1)?;
            meter.edges(1)?;
            self.unadmitted.push((context, site, true));
        }
        Ok(())
    }
    fn record_guard_entry(
        &mut self,
        context: usize,
        target: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for edge in &self.guard_entries {
            meter.work(1)?;
            if *edge == (context, target) {
                return Ok(());
            }
        }
        meter.nodes(1)?;
        meter.edges(2)?;
        self.guard_entries.push((context, target));
        Ok(())
    }
    fn enter_guard_targets(
        &mut self,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut progress = false;
        for index in 0..self.guard_entries.len() {
            meter.work(1)?;
            let (context, target) = self.guard_entries[index];
            if self.contexts[context].entered_by.is_some() {
                progress |=
                    self.enter(target, EnteredBy::Predicate(context), meter)?;
            }
        }
        Ok(progress)
    }

    fn emit_completed(
        &self,
        result: CallResult,
        demand: Demand<'_>,
        pending: &mut Vec<SourceWork<'a>>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let source = match result {
            CallResult::Body(_) => None,
            CallResult::View(index) => Some(ValueSource::View(index)),
            CallResult::NativeOutput(index) => {
                let output = self.outputs.get(index).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                // The initial accumulator is the original value itself.
                Some(if output.kind == NativeOutputKind::FoldInitial {
                    output.source
                } else {
                    ValueSource::NativeOutput(index)
                })
            }
            CallResult::MappedOutput(index) => {
                Some(ValueSource::MappedOutput(index))
            }
            CallResult::DefaultLeaf(source) => {
                Some(ValueSource::DefaultLeaf(source))
            }
            CallResult::DefaultPart(part) => {
                Some(ValueSource::DefaultPart(part))
            }
            CallResult::Data => Some(ValueSource::Data),
        };
        let CallResult::Body(target) = result else {
            let source = source.expect("every other result is a source");
            SourceWork::emit(
                pending,
                source,
                demand.fields,
                demand.goal,
                meter,
            )?;
            return Ok(true);
        };
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let entered = self.contexts.get(target).ok_or_else(invalid)?;
        let mut found = false;
        for &(body, block) in references {
            meter.work(1)?;
            if body != entered.body || !entered.feasible.block(block) {
                continue;
            }
            let block_value = program
                .bodies
                .get(body)
                .and_then(|body| body.blocks.get(block))
                .ok_or_else(invalid)?;
            if matches!(block_value.terminator, crate::mir::Terminator::Return)
            {
                found = true;
                SourceWork::read(
                    pending,
                    target,
                    (block, block_value.statements.len()),
                    crate::mir::Operand::Local(0),
                    demand,
                    None,
                    meter,
                )?;
            }
        }
        Ok(found)
    }

    fn mapped_facts(&self, meter: &Rc<RunMeter>) -> Result<usize, RunError> {
        let mut count = self.mapped_outputs.len();
        for output in &self.mapped_outputs {
            meter.work(1)?;
            count = count
                .checked_add(output.elements.len())
                .ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            for element in &output.elements {
                meter.work(1)?;
                count = count
                    .checked_add(element.results.len())
                    .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            }
        }
        Ok(count)
    }

    /// Check an original map input source against the native's input type
    /// and `layout`; false when its readiness is not yet known.
    fn mapped_input_ready(
        &self,
        source: ValueSource<'a>,
        layout: MapLayout,
        input: &ir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        match source {
            ValueSource::Value(value) => {
                let mut roots = InputRoots::collect(
                    value,
                    input,
                    &program.tables.borrow(),
                    &self.prelude,
                    meter,
                )?;
                roots.closure_parts(
                    program,
                    self.shapes,
                    &self.prelude,
                    meter,
                )?;
            }
            ValueSource::Aggregate {
                context,
                block,
                statement,
                ..
            } => {
                let creator = self.contexts.get(context).ok_or_else(invalid)?;
                let (_, _, ready, _) = crate::vm::admission::aggregate_schema(
                    program,
                    self.shapes,
                    (creator.body, block, statement),
                    &creator.meanings.0,
                    input,
                    &self.prelude,
                    meter,
                )?;
                if !ready {
                    return Ok(false);
                }
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, producer_ready) =
                    self.default_leaf_schema(source, meter)?;
                if source.evidence.leaf
                    != crate::vm::admission::DefaultLeaf::Sequence
                    || layout != MapLayout::Sequence(0)
                    || !crate::vm::admission::types_equal(
                        producer_type,
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
                if !producer_ready {
                    return Ok(false);
                }
            }
            ValueSource::NativeOutput(index) => {
                let prior = self.outputs.get(index).ok_or_else(invalid)?;
                let Some(input_extent) = prior.kind.selection() else {
                    return Ok(false);
                };
                let producer =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if layout != MapLayout::SequenceSelection(input_extent)
                    || !crate::vm::admission::types_equal(
                        producer.shape.result(),
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            ValueSource::MappedOutput(index) => {
                let prior =
                    self.mapped_outputs.get(index).ok_or_else(invalid)?;
                let previous =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if prior.layout != layout
                    || !crate::vm::admission::types_equal(
                        previous.shape.result(),
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn create_mapped_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        layout: MapLayout,
        invocation: &crate::vm::admission::InvocationShape,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {
            self.native_base(source, meter)?
        } else {
            source
        };
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let owner = self.calls.get(call).ok_or_else(invalid)?;
        let input = owner.shape.parameters().get(1).ok_or_else(invalid)?;
        if !self.mapped_input_ready(source, layout, input, program, meter)? {
            return Ok(None);
        }
        if matches!(layout, MapLayout::SequenceSelection(_)) {
            meter.work(1)?;
            if !matches!(owner.shape.result(), ir::Type::Meaning {index, arguments}
                if [self.prelude.vec, self.prelude.deque].contains(&Some(*index)) && arguments.len() == 1)
            {
                return Err(invalid());
            }
        }
        let (record, length) = match layout {
            MapLayout::Sequence(length)
            | MapLayout::SequenceSelection(length) => (None, length),
            MapLayout::Record {
                meaning,
                constructor,
            } => (Some((meaning, constructor)), 1),
        };
        let fields = crate::vm::admission::mapped_output_fields(
            (input, owner.shape.result()),
            invocation,
            record,
            length,
            &self.prelude,
            &program.tables.borrow(),
            meter,
        )?;
        if fields.is_none() {
            return Ok(None);
        }
        self.mapped_output(call, source, layout, meter).map(Some)
    }

    fn mapped_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        layout: MapLayout,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        for (index, prior) in self.mapped_outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call && prior.source == source {
                if prior.layout != layout {
                    return Err(RunError::InvalidInputReference {
                        at: Locator::default(),
                    });
                }
                return Ok(index);
            }
        }
        meter.nodes(2)?;
        meter.edges(3)?;
        let index = self.mapped_outputs.len();
        self.mapped_outputs.push(MappedOutput {
            call,
            source,
            layout,
            elements: Vec::new(),
        });
        Ok(index)
    }

    fn mapped_results(
        &mut self,
        output: usize,
        index: Option<usize>,
        results: &[CallResult],
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let output = self.mapped_outputs.get_mut(output).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        let mut selected = None;
        for (position, prior) in output.elements.iter().enumerate() {
            meter.work(1)?;
            if prior.index == index {
                selected = Some(position);
                break;
            }
        }
        let selected = if let Some(selected) = selected {
            selected
        } else {
            meter.nodes(2)?;
            meter.edges(1)?;
            output.elements.push(MappedElement {
                index,
                results: Vec::new(),
            });
            output.elements.len() - 1
        };
        let element = &mut output.elements[selected];
        for result in results {
            meter.work(1)?;
            meter.work(
                u64::try_from(element.results.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if !element.results.contains(result) {
                meter.edges(1)?;
                element.results.push(*result);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn mapped_snapshot(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Vec<MappedOutput<'a>>, RunError> {
        meter.nodes(1)?;
        meter.edges(self.mapped_outputs.len())?;
        let mut outputs = Vec::new();
        for output in &self.mapped_outputs {
            meter.work(1)?;
            meter.nodes(2)?;
            meter.edges(output.elements.len())?;
            let mut elements = Vec::new();
            for element in &output.elements {
                meter.nodes(2)?;
                meter.edges(element.results.len())?;
                meter.work(
                    u64::try_from(element.results.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                elements.push(MappedElement {
                    index: element.index,
                    results: element.results.clone(),
                });
            }
            outputs.push(MappedOutput {
                call: output.call,
                source: output.source,
                layout: output.layout,
                elements,
            });
        }
        Ok(outputs)
    }

    fn native_base(
        &self,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<ValueSource<'a>, RunError> {
        meter.work(1)?;
        let source = if let ValueSource::NativeOutput(index) = source {
            let output = self.outputs.get(index).ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator::default(),
                }
            })?;
            if output.kind.selection().is_some() {
                return Ok(source);
            }
            if matches!(output.source, ValueSource::NativeOutput(_)) {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            output.source
        } else {
            source
        };
        if let ValueSource::DefaultPart(index) = source {
            let part = self.defaults.get(index).ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator::default(),
                }
            })?;
            let leaf = match part.kind {
                crate::vm::admission::DefaultPartKind::Leaf(leaf) => Some(leaf),
                crate::vm::admission::DefaultPartKind::Array(0) => {
                    Some(crate::vm::admission::DefaultLeaf::Sequence)
                }
                _ => None,
            };
            if let Some(leaf) = leaf {
                return Ok(ValueSource::DefaultLeaf(DefaultSource {
                    call: part.call,
                    part: Some(index),
                    evidence: crate::vm::admission::DefaultLeafEvidence {
                        leaf,
                        selected: part
                            .selected
                            .as_ref()
                            .map(|selected| (selected.0, selected.1.row)),
                        intrinsic: part.intrinsic,
                    },
                }));
            }
        }
        Ok(source)
    }

    /// Filter and Sort outputs hold only whole original input elements.
    /// Check an original filter or sort input source against the native's
    /// input type and extent; false when its readiness is not yet known.
    fn filtered_input_ready(
        &self,
        source: ValueSource<'a>,
        input_extent: u64,
        input: &ir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        match source {
            ValueSource::Value(value @ Value::Seq(values)) => {
                if u64::try_from(values.len())
                    .map_err(|_| meter.refuse(RunBound::Edges))?
                    != input_extent
                {
                    return Err(invalid());
                }
                let mut roots = InputRoots::collect(
                    value,
                    input,
                    &program.tables.borrow(),
                    &self.prelude,
                    meter,
                )?;
                roots.closure_parts(
                    program,
                    self.shapes,
                    &self.prelude,
                    meter,
                )?;
            }
            ValueSource::Aggregate {
                context,
                block,
                statement,
                kind: AggregateKind::Array | AggregateKind::Repeat,
            } => {
                let creator = self.contexts.get(context).ok_or_else(invalid)?;
                let (_, _, ready, _) = crate::vm::admission::aggregate_schema(
                    program,
                    self.shapes,
                    (creator.body, block, statement),
                    &creator.meanings.0,
                    input,
                    &self.prelude,
                    meter,
                )?;
                if !ready {
                    return Ok(false);
                }
            }
            ValueSource::NativeOutput(index) => {
                let prior = self.outputs.get(index).ok_or_else(invalid)?;
                if prior.kind.selection() != Some(input_extent) {
                    return Ok(false);
                }
                let producer =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if !crate::vm::admission::types_equal(
                    producer.shape.result(),
                    input,
                    meter,
                )? {
                    return Err(invalid());
                }
            }
            ValueSource::MappedOutput(index) => {
                let prior =
                    self.mapped_outputs.get(index).ok_or_else(invalid)?;
                let producer =
                    self.calls.get(prior.call).ok_or_else(invalid)?;
                if !matches!(prior.layout, MapLayout::Sequence(extent) | MapLayout::SequenceSelection(extent) if extent == input_extent)
                    || !crate::vm::admission::types_equal(
                        producer.shape.result(),
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, _) =
                    self.default_leaf_schema(source, meter)?;
                if source.evidence.leaf
                    != crate::vm::admission::DefaultLeaf::Sequence
                    || input_extent != 0
                    || !crate::vm::admission::types_equal(
                        producer_type,
                        input,
                        meter,
                    )?
                {
                    return Err(invalid());
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    fn insert_filtered_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        kind: NativeOutputKind,
        predicate: &crate::vm::admission::InvocationShape,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {
            self.native_base(source, meter)?
        } else {
            source
        };
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let input_extent = kind.selection().ok_or_else(invalid)?;
        let owner = self.calls.get(call).ok_or_else(invalid)?;
        let input = owner
            .shape
            .parameters()
            .get(collection_parameter(kind.selector()))
            .ok_or_else(invalid)?;
        if !self.filtered_input_ready(
            source,
            input_extent,
            input,
            program,
            meter,
        )? {
            return Ok(None);
        }
        if crate::vm::admission::filtered_output_element(
            (input, owner.shape.result()),
            predicate,
            kind.selector(),
            input_extent,
            &self.prelude,
            &program.tables.borrow(),
            meter,
        )?
        .is_none()
        {
            return Ok(None);
        }
        for (index, prior) in self.outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call
                && prior.source == source
                && prior.kind == kind
            {
                return Ok(Some(index));
            }
        }
        meter.nodes(1)?;
        meter.edges(4)?;
        let index = self.outputs.len();
        self.outputs.push(NativeOutput {
            call,
            origin: call,
            source,
            kind,
        });
        Ok(Some(index))
    }

    /// Check that an original record passthrough source fits both the
    /// native's input and its result.
    fn check_record_output(
        &self,
        source: ValueSource<'a>,
        input: &ir::Type,
        result: &ir::Type,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        match source {
            ValueSource::Value(value) => {
                // Relation checking never substitutes for actual value domains.
                for expected in [input, result] {
                    let mut roots = InputRoots::collect(
                        value,
                        expected,
                        &program.tables.borrow(),
                        &self.prelude,
                        meter,
                    )?;
                    roots.closure_parts(
                        program,
                        self.shapes,
                        &self.prelude,
                        meter,
                    )?;
                }
                crate::vm::admission::native_record_output_value(
                    value,
                    input,
                    result,
                    &program.tables.borrow(),
                    meter,
                )?;
            }
            ValueSource::Aggregate {
                kind: AggregateKind::Record,
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or_else(invalid)?;
                let _fields =
                    crate::vm::admission::native_record_output_fields(
                        program,
                        self.shapes,
                        (creator.body, block, statement),
                        &creator.meanings.0,
                        input,
                        result,
                        meter,
                    )?;
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, _) =
                    self.default_leaf_schema(source, meter)?;
                if !crate::vm::admission::types_equal(
                    producer_type,
                    input,
                    meter,
                )? {
                    return Err(invalid());
                }
                crate::vm::admission::native_record_output_leaf(
                    source.evidence.leaf,
                    input,
                    result,
                    &program.tables.borrow(),
                    meter,
                )?;
            }
            _ => return Err(invalid()),
        }
        Ok(())
    }
    fn insert_native_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {
            self.native_base(source, meter)?
        } else {
            source
        };
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let current = self.calls.get(call).ok_or_else(invalid)?;
        let input = current.shape.parameters().get(1).ok_or_else(invalid)?;
        let (origin, source) = if let ValueSource::NativeOutput(index) = source
        {
            meter.work(1)?;
            let prior = self.outputs.get(index).ok_or_else(invalid)?;
            let owner = self.calls.get(prior.call).ok_or_else(invalid)?;
            if prior.kind != NativeOutputKind::RecordPassthrough {
                return Err(invalid());
            }
            if !crate::vm::admission::types_equal(
                owner.shape.result(),
                input,
                meter,
            )? {
                return Err(invalid());
            }
            (prior.origin, prior.source)
        } else {
            (call, source)
        };
        if matches!(source, ValueSource::NativeOutput(_)) {
            return Err(invalid());
        }
        for (index, prior) in self.outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call
                && prior.origin == origin
                && prior.source == source
                && prior.kind == NativeOutputKind::RecordPassthrough
            {
                return Ok(index);
            }
        }
        let first = self.calls.get(origin).ok_or_else(invalid)?;
        let input = first.shape.parameters().get(1).ok_or_else(invalid)?;
        self.check_record_output(
            source,
            input,
            current.shape.result(),
            program,
            meter,
        )?;
        meter.nodes(1)?;
        meter.edges(4)?;
        let index = self.outputs.len();
        self.outputs.push(NativeOutput {
            call,
            origin,
            source,
            kind: NativeOutputKind::RecordPassthrough,
        });
        Ok(index)
    }

    fn retain_roots(
        &mut self,
        roots: &InputRoots<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        self.retain_roots_using(roots, None, meter)
    }
    fn retain_roots_using(
        &mut self,
        roots: &InputRoots<'a>,
        entry: Option<(&'a Value, Option<&'a Value>)>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        for root in &roots.callables {
            meter.work(1)?;
            let Value::Function(closure) = root.value else {
                unreachable!("collected callable")
            };
            let meanings = root.meanings.as_ref().ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
                }
            })?;
            let origin = (!closure.captures.is_empty()
                || !closure.guards.is_empty())
            .then_some(ValueSource::Value(root.value));
            meter.nodes(1)?;
            meter.edges(closure.filled.len())?;
            let mut arguments = Vec::new();
            for value in &closure.filled {
                meter.nodes(1)?;
                meter.edges(1)?;
                arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                    ValueSource::Value(value)
                ])));
            }
            let entering = entry.is_some_and(|(value, _)| {
                matches!(value, Value::Function(function) if Rc::ptr_eq(function, closure))
            });
            if let Some((_, Some(input))) = entry.filter(|_| entering) {
                meter.nodes(1)?;
                meter.edges(2)?;
                arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                    ValueSource::Value(input)
                ])));
            }
            let context = self.insert(
                closure.body,
                Rc::clone(meanings),
                origin,
                arguments,
                meter,
            )?;
            meter.edges(1)?;
            self.roots.push(context);
            if entering {
                self.enter(context, EnteredBy::Run, meter)?;
                meter.edges(1)?;
                self.applied.push(context);
            } else if self.prepared.is_some_and(|prepared| !prepared.retained())
            {
                // Ordinary proofs require retained roots to be complete too.
                self.enter(context, EnteredBy::Root, meter)?;
            }
        }
        Ok(())
    }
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
    fn view_body(
        &self,
        view: &CallableView<'a>,
        program: &crate::mir::Program,
    ) -> Result<usize, RunError> {
        match view.source {
            ValueSource::DefaultPart(index) => self
                .defaults
                .get(index)
                .and_then(|part| part.function.as_ref())
                .map(|(body, _)| *body)
                .ok_or_else(|| RunError::InvalidReference {
                    at: Locator::default(),
                }),
            ValueSource::Value(Value::Function(closure)) => Ok(closure.body),
            ValueSource::Dispatch { body, .. } => Ok(body),
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let Some(crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { body, .. },
                )) = program
                    .bodies
                    .get(creator.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(RunError::InvalidReference {
                        at: Locator::default(),
                    });
                };
                Ok(*body)
            }
            _ => Err(RunError::InvalidReference {
                at: Locator::default(),
            }),
        }
    }
    fn read_capture(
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
    fn replace_capture(
        view: &mut CallableView<'a>,
        slot: usize,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunBound> {
        let mut at = 0;
        while at < view.captures.len() {
            meter.work(1)?;
            if view.captures[at].0 >= slot {
                break;
            }
            at += 1;
        }
        if view
            .captures
            .get(at)
            .is_some_and(|(index, _)| *index == slot)
        {
            view.captures[at].1 = source;
        } else {
            meter.edges(1)?;
            meter.work(
                u64::try_from(view.captures.len() - at)
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            view.captures.insert(at, (slot, source));
        }
        Ok(())
    }
    fn guard_predicate<'b>(
        root: GuardRoot<'a>,
        path: &[bool],
        tables: &'b ir::Tables,
        meter: &Rc<RunMeter>,
    ) -> Result<&'b ir::Predicate, RunError>
    where
        'a: 'b,
    {
        let mut predicate = match root {
            GuardRoot::Retained(guard) => &guard.predicate,
            GuardRoot::Entry { entry, .. }
            | GuardRoot::Receiver { entry, .. }
            | GuardRoot::Dispatched { entry, .. } => {
                &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate
            }
        };
        for result in path {
            meter.work(1)?;
            let ir::Predicate::Function {
                parameter,
                result: tail,
            } = predicate
            else {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            };
            predicate = if *result { tail } else { parameter };
        }
        Ok(predicate)
    }
    fn guard_references(
        &self,
        root: GuardRoot<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        let tables = program.tables.borrow();
        let predicate = Self::guard_predicate(root, &[], &tables, meter)?;
        let witnesses = self.guard_witnesses(root, program, meter)?;
        crate::vm::admission::test_contexts(
            program,
            self.shapes,
            (Self::guard_entry(root), predicate, &witnesses),
            crate::vm::admission::TestReach::References,
            meter,
            |_, _, _| Ok(()),
        )
    }
    fn append_guards(
        &self,
        view: &mut CallableView<'a>,
        root: GuardRoot<'a>,
        path: &[bool],
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        self.guard_references(root, program, meter)?;
        let tables = program.tables.borrow();
        let mut predicate = Self::guard_predicate(root, path, &tables, meter)?;
        let mut depth = 0usize;
        let mut spot = view.supplied;
        while let ir::Predicate::Function { parameter, result } = predicate {
            meter.work(1)?;
            if !matches!(&**parameter,ir::Predicate::All(parts) if parts.is_empty())
            {
                let extent = path
                    .len()
                    .checked_add(depth)
                    .and_then(|n| n.checked_add(1))
                    .ok_or_else(|| meter.refuse(RunBound::Edges))?;
                meter.nodes(1)?;
                meter.edges(
                    extent
                        .checked_add(1)
                        .ok_or_else(|| meter.refuse(RunBound::Edges))?,
                )?;
                meter.work(
                    u64::try_from(extent)
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                let mut child = Vec::with_capacity(extent);
                child.extend_from_slice(path);
                child.resize(path.len() + depth, true);
                child.push(false);
                view.guards.push(GuardSource {
                    root,
                    path: child,
                    spot,
                });
            }
            depth = depth
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            spot = spot
                .checked_add(1)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            predicate = result;
        }
        Ok(())
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one match over source kinds; each arm builds the same view"
    )]
    fn view_state(
        &self,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<CallableView<'a>>, RunError> {
        meter.nodes(3)?;
        let mut view = match source {
            ValueSource::View(index) => {
                return Ok(Some(
                    self.views
                        .get(index)
                        .ok_or_else(|| RunError::InvalidReference {
                            at: Locator::default(),
                        })?
                        .copied(meter)?,
                ))
            }
            ValueSource::Value(Value::Function(closure)) => {
                let meanings = crate::vm::admission::closure_context(
                    program, shapes, closure, None, meter,
                )?;
                meter.nodes(1)?;
                meter.edges(
                    closure
                        .filled
                        .len()
                        .checked_add(closure.guards.len())
                        .ok_or_else(|| meter.refuse(RunBound::Edges))?,
                )?;
                let mut arguments = Vec::new();
                for value in &closure.filled {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    arguments.push(Some(ArgumentSource::Sources(alloc::vec![
                        ValueSource::Value(value)
                    ])));
                }
                let mut guards = Vec::new();
                for guard in &closure.guards {
                    self.guard_references(
                        GuardRoot::Retained(guard),
                        program,
                        meter,
                    )?;
                    meter.nodes(1)?;
                    guards.push(GuardSource {
                        root: GuardRoot::Retained(guard),
                        path: Vec::new(),
                        spot: guard.spot,
                    });
                }
                CallableView {
                    source,
                    meanings: Rc::new(meanings),
                    supplied: closure.filled.len(),
                    arguments,
                    guards,
                    captures: Vec::new(),
                }
            }
            ValueSource::DefaultPart(index) => {
                let part = self.defaults.get(index).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let Some((_, meanings)) = &part.function else {
                    return Ok(None);
                };
                meter.edges(1)?;
                CallableView {
                    source,
                    meanings: Rc::clone(meanings),
                    supplied: 0,
                    arguments: Vec::new(),
                    guards: Vec::new(),
                    captures: Vec::new(),
                }
            }
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let (_, meanings) = crate::vm::admission::emitted_body_context(
                    program,
                    shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    None,
                    meter,
                )?;
                meter.nodes(1)?;
                CallableView {
                    source,
                    meanings: Rc::new(meanings),
                    supplied: 0,
                    arguments: Vec::new(),
                    guards: Vec::new(),
                    captures: Vec::new(),
                }
            }
            _ => return Ok(None),
        };
        let body = self.view_body(&view, program)?;
        if let ValueSource::Closure {
            context,
            block,
            statement,
        } = source
        {
            if let Some(entry) = program
                .receiver_contexts
                .get(body)
                .and_then(Option::as_ref)
                .and_then(|context| context.input_contract)
            {
                self.append_guards(
                    &mut view,
                    GuardRoot::Receiver {
                        context,
                        block,
                        statement,
                        entry,
                    },
                    &[],
                    program,
                    meter,
                )?;
            }
        }
        Ok(Some(view))
    }
    /// The callee view of one selected dispatch row; `source` is its
    /// `ValueSource::Dispatch`.
    fn dispatch_view(
        &mut self,
        source: ValueSource<'a>,
        meanings: Forest,
        receiver: Option<Vec<ValueSource<'a>>>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<ValueSource<'a>, RunError> {
        let ValueSource::Dispatch { body, .. } = source else {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        };
        meter.nodes(1)?;
        let raw = Rc::new(meanings);
        let entry = program
            .receiver_contexts
            .get(body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let projected = crate::vm::admission::protocol_body_context(
            program, body, &raw.0, meter,
        )?;
        let owner = self.insert_view(
            CallableView {
                source,
                meanings: raw,
                supplied: 0,
                arguments: Vec::new(),
                guards: Vec::new(),
                captures: Vec::new(),
            },
            meter,
        )?;
        meter.nodes(1)?;
        let mut arguments = Vec::new();
        if let Some(receiver) = receiver {
            meter.nodes(2)?;
            meter.edges(2)?;
            arguments.push(Some(ArgumentSource::Sources(receiver)));
        }
        let mut view = CallableView {
            source,
            meanings: Rc::new(projected),
            supplied: 0,
            arguments,
            guards: Vec::new(),
            captures: Vec::new(),
        };
        if let Some(entry) = entry {
            self.append_guards(
                &mut view,
                GuardRoot::Dispatched { view: owner, entry },
                &[],
                program,
                meter,
            )?;
        }
        Ok(ValueSource::View(self.insert_view(view, meter)?))
    }
    /// Callee views for each row the receiver's actual sources select, the
    /// receiver field sources of selected field rows, and completeness.
    #[expect(
        clippy::too_many_lines,
        reason = "one worklist over receiver sources and the rows they select"
    )]
    fn dispatch_sources(
        &mut self,
        context: usize,
        block: usize,
        shape: &crate::vm::admission::InvocationShape,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, Vec<ValueSource<'a>>, bool), RunError>
    {
        use crate::{
            mir::{Operand, Rvalue, Statement},
            vm::admission::DispatchedRow,
        };
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let caller = self.contexts.get(context).ok_or_else(invalid)?;
        let body = caller.body;
        let meanings = Rc::clone(&caller.meanings);
        let current = program
            .bodies
            .get(body)
            .and_then(|body| body.blocks.get(block))
            .ok_or_else(invalid)?;
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Dispatch { witness, .. },
            args,
            ..
        } = &current.terminator
        else {
            return Ok((Vec::new(), Vec::new(), false));
        };
        let crate::mir::Witness::Value(operand) = witness else {
            // `Self.x` selects by its witness meaning alone. A receiverless
            // declared row runs as that native call, which retains each
            // argument's callable parts; any other row stays unmodeled.
            let Some(DispatchedRow::Declared(declaration)) =
                crate::vm::admission::dispatched_adapter_context(
                    program,
                    self.shapes,
                    ((body, block), &meanings.0),
                    shape,
                    (None, None),
                    &self.prelude,
                    meter,
                )?
            else {
                return Ok((Vec::new(), Vec::new(), false));
            };
            if args.len() != shape.parameters().len() {
                return Err(invalid());
            }
            // A host's declared row runs as a host call, not a native one;
            // the graph does not model it here.
            {
                let tables = program.tables.borrow();
                let namespace = tables
                    .declarations
                    .get(declaration)
                    .ok_or_else(invalid)?
                    .namespace;
                if Some(namespace) != tables.prelude_namespace {
                    return Ok((Vec::new(), Vec::new(), false));
                }
            }
            let mut complete = crate::vm::admission::native_callback(
                program,
                declaration,
                meter,
            )?
            .is_none();
            let before = current.statements.len();
            for (operand, expected) in args.iter().zip(shape.parameters()) {
                meter.work(1)?;
                complete &= self.retain_callable_parts(
                    program,
                    references,
                    crate::vm::admission::copy_type(expected, meter)?,
                    &CallableParts::Argument(OperandUse {
                        default: None,
                        context,
                        block,
                        before,
                        operand: *operand,
                        fields: Vec::new(),
                    }),
                    meter,
                )?;
            }
            return Ok((Vec::new(), Vec::new(), complete));
        };
        let (sources, ready) = self.sources(
            program,
            references,
            OperandUse {
                default: None,
                context,
                block,
                before: current.statements.len(),
                operand: *operand,
                fields: Vec::new(),
            },
            meter,
        )?;
        let prelude = Rc::clone(&self.prelude);
        let primitive = |ty: Option<&ir::Type>| {
            ty.is_some_and(|ty| primitive_type(ty, &prelude))
        };
        let mut complete = ready;
        let mut missing = false;
        // Each actual receiver, or `None` for a primitive scalar without a
        // value source, with the source type of a pack opened at the call.
        let mut pending: Vec<(Option<ValueSource<'a>>, Option<Rc<Forest>>)> =
            Vec::new();
        meter.nodes(1)?;
        meter.edges(sources.len())?;
        if sources.is_empty() {
            if primitive(shape.parameters().first()) {
                pending.push((None, None));
            } else {
                missing = true;
            }
        }
        for source in sources {
            pending.push((Some(source), None));
        }
        let mut result = Vec::new();
        let mut fields = Vec::new();
        while let Some((source, opened)) = pending.pop() {
            meter.work(1)?;
            let value = match source {
                Some(ValueSource::Value(value)) => Some(value),
                // A data-only receiver is never a pack: its static type
                // selects the row.
                None
                | Some(
                    ValueSource::Data
                    | ValueSource::Aggregate {
                        kind:
                            AggregateKind::Record
                            | AggregateKind::Tuple
                            | AggregateKind::Array
                            | AggregateKind::Repeat,
                        ..
                    },
                ) => None,
                Some(ValueSource::Aggregate {
                    kind: AggregateKind::Pack,
                    context: creator,
                    block,
                    statement,
                }) => {
                    // The VM selects by the packed payload; open the pack
                    // built here to its operand sources and source type.
                    let parent =
                        self.contexts.get(creator).ok_or_else(invalid)?;
                    let parent_body = parent.body;
                    let parent_meanings = Rc::clone(&parent.meanings);
                    let Some(Statement::Assign(
                        _,
                        Rvalue::Pack { value: packed, .. },
                    )) = program
                        .bodies
                        .get(parent_body)
                        .and_then(|body| body.blocks.get(block))
                        .and_then(|block| block.statements.get(statement))
                    else {
                        return Err(invalid());
                    };
                    let ty = match packed {
                        Operand::Local(local) => {
                            meter.nodes(1)?;
                            Some(Rc::new(crate::vm::admission::local_context(
                                program,
                                self.shapes,
                                parent_body,
                                *local,
                                &parent_meanings.0,
                                meter,
                            )?))
                        }
                        _ => None,
                    };
                    let (inner, ready) = self.sources(
                        program,
                        references,
                        OperandUse {
                            default: None,
                            context: creator,
                            block,
                            before: statement,
                            operand: *packed,
                            fields: Vec::new(),
                        },
                        meter,
                    )?;
                    complete &= ready;
                    meter.edges(inner.len())?;
                    if inner.is_empty() {
                        if primitive(ty.as_ref().map(|ty| &ty.0[0])) {
                            pending.push((None, ty.clone()));
                        } else {
                            missing = true;
                            complete = false;
                        }
                    }
                    for inner in inner {
                        pending.push((Some(inner), ty.clone()));
                    }
                    continue;
                }
                Some(_) => {
                    missing = true;
                    complete = false;
                    continue;
                }
            };
            let selected = crate::vm::admission::dispatched_adapter_context(
                program,
                self.shapes,
                ((body, block), &meanings.0),
                shape,
                (value, opened.as_ref().map(|ty| &ty.0[0])),
                &self.prelude,
                meter,
            )?;
            let (member, row, target, types) = match selected {
                Some(DispatchedRow::Adapter(member, row, target, types)) => {
                    (member, row, target, types)
                }
                Some(DispatchedRow::Field(index)) => {
                    // `field_call` reads the field of the actual receiver.
                    let Some(source) = source else {
                        complete = false;
                        continue;
                    };
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    let projected = self.source_work(
                        program,
                        references,
                        SourceWork::Emit {
                            source,
                            fields: alloc::vec![index],
                            goal: 0,
                        },
                        meter,
                    )?;
                    complete &= projected.complete
                        && (!projected.values.is_empty()
                            || (shape.parameters().len() == 1
                                && primitive(Some(shape.result()))));
                    meter.edges(projected.values.len())?;
                    fields.extend(projected.values);
                    continue;
                }
                Some(DispatchedRow::Declared(_)) => return Err(invalid()),
                None => {
                    complete = false;
                    continue;
                }
            };
            match source {
                Some(ValueSource::Aggregate {
                    kind: AggregateKind::Record,
                    context,
                    block,
                    statement,
                }) => {
                    let parent =
                        self.contexts.get(context).ok_or_else(invalid)?;
                    if !crate::vm::admission::constructed_receiver(
                        program,
                        self.shapes,
                        (parent.body, block, statement),
                        &parent.meanings.0,
                        target,
                        &types.0,
                        meter,
                    )? {
                        complete = false;
                        continue;
                    }
                    complete &= self.preflight_source(
                        source.expect("constructed receiver"),
                        program,
                        references,
                        meter,
                    )?;
                }
                Some(
                    source @ ValueSource::Aggregate {
                        kind:
                            AggregateKind::Tuple
                            | AggregateKind::Array
                            | AggregateKind::Repeat,
                        ..
                    },
                ) => {
                    complete &= self
                        .preflight_source(source, program, references, meter)?;
                }
                _ => (),
            }
            // A primitive receiver, possibly opened from a pack, has no
            // value source; it replaces the unopened supplied operand.
            let source = self.dispatch_view(
                ValueSource::Dispatch {
                    context,
                    block,
                    member,
                    row,
                    body: target,
                },
                types,
                Some(source.into_iter().collect()),
                program,
                meter,
            )?;
            meter.edges(1)?;
            result.push(source);
        }
        if missing {
            complete = false;
            if let Some(DispatchedRow::Adapter(member, row, target, types)) =
                crate::vm::admission::dispatched_adapter_context(
                    program,
                    self.shapes,
                    ((body, block), &meanings.0),
                    shape,
                    (None, None),
                    &self.prelude,
                    meter,
                )?
            {
                let source = self.dispatch_view(
                    ValueSource::Dispatch {
                        context,
                        block,
                        member,
                        row,
                        body: target,
                    },
                    types,
                    None,
                    program,
                    meter,
                )?;
                meter.edges(1)?;
                result.push(source);
            }
        }
        Ok((result, fields, complete))
    }
    fn prepare_view(
        &mut self,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        shape: &crate::vm::admission::InvocationShape,
        meter: &Rc<RunMeter>,
    ) -> Result<CallableView<'a>, RunError> {
        let mut view = self
            .view_state(source, program, self.shapes, meter)?
            .ok_or_else(|| RunError::InvalidInputReference {
                at: Locator::default(),
            })?;
        match view.source {
            ValueSource::Value(value @ Value::Function(closure))
                if view.supplied == closure.filled.len() =>
            {
                let expected = crate::vm::admission::invocation_callable(
                    shape,
                    &program.tables.borrow(),
                    meter,
                )?;
                let prelude = Rc::clone(&self.prelude);
                let mut admitted = InputRoots::typed(
                    value,
                    &expected.0[0],
                    &program.tables.borrow(),
                    &prelude,
                    meter,
                )
                .map_err(|error| {
                    if matches!(error, RunError::InputMismatch { .. }) {
                        RunError::InvalidInputReference {
                            at: Locator {
                                body: Some(closure.body),
                                ..Locator::default()
                            },
                        }
                    } else {
                        error
                    }
                })?;
                admitted.closure_parts(
                    program,
                    self.shapes,
                    &prelude,
                    meter,
                )?;
                for root in admitted.callables {
                    meter.work(1)?;
                    let meanings = root.meanings.expect("validated projection");
                    if core::ptr::eq(root.value, value) {
                        view.meanings = meanings;
                        continue;
                    }
                    // Nested retained code remains a root; it is not this call's
                    // entered target or completed result.
                    let Value::Function(inner) = root.value else {
                        unreachable!("validated callable")
                    };
                    meter.nodes(1)?;
                    meter.edges(inner.filled.len())?;
                    let mut arguments = Vec::new();
                    for value in &inner.filled {
                        meter.nodes(1)?;
                        meter.edges(1)?;
                        arguments.push(Some(ArgumentSource::Sources(
                            alloc::vec![ValueSource::Value(value)],
                        )));
                    }
                    let origin = (!inner.captures.is_empty()
                        || !inner.guards.is_empty())
                    .then_some(ValueSource::Value(root.value));
                    self.insert(
                        inner.body, meanings, origin, arguments, meter,
                    )?;
                }
            }
            ValueSource::Closure {
                context,
                block,
                statement,
            } if view.supplied == 0 => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let (_, meanings) = crate::vm::admission::emitted_body_context(
                    program,
                    self.shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    Some(shape),
                    meter,
                )?;
                meter.nodes(1)?;
                view.meanings = Rc::new(meanings);
            }
            _ => (),
        }
        Ok(view)
    }
    const fn guard_entry(root: GuardRoot<'a>) -> usize {
        match root {
            GuardRoot::Retained(guard) => guard.entry,
            GuardRoot::Entry { entry, .. }
            | GuardRoot::Receiver { entry, .. }
            | GuardRoot::Dispatched { entry, .. } => entry,
        }
    }
    fn guard_witnesses(
        &self,
        root: GuardRoot<'a>,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Witnesses, RunError> {
        match root {
            GuardRoot::Retained(guard) => {
                meter.work(1)?;
                Ok(Rc::clone(&guard.witnesses))
            }
            GuardRoot::Dispatched { view, entry } => {
                let view = self.views.get(view).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let body = self.view_body(view, program)?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                crate::vm::admission::entry_witnesses(
                    program,
                    body,
                    &view.meanings.0,
                    predicate,
                    meter,
                )
            }
            GuardRoot::Entry { context, entry } => {
                let context = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                crate::vm::admission::entry_witnesses(
                    program,
                    context.body,
                    &context.meanings.0,
                    predicate,
                    meter,
                )
            }
            GuardRoot::Receiver {
                context,
                block,
                statement,
                entry,
            } => {
                let creator = self.contexts.get(context).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                let (body, meanings) =
                    crate::vm::admission::emitted_body_context(
                        program,
                        self.shapes,
                        (creator.body, block),
                        Some(statement),
                        &creator.meanings.0,
                        None,
                        meter,
                    )?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                crate::vm::admission::entry_witnesses(
                    program,
                    body,
                    &meanings.0,
                    predicate,
                    meter,
                )
            }
        }
    }
    /// The body, meanings and copied arguments that enter a guarded view.
    fn view_entry(
        &self,
        view: &CallableView<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<ContextEntry<'a>, RunError> {
        let body = self.view_body(view, program)?;
        meter.nodes(1)?;
        meter.edges(view.arguments.len())?;
        let mut arguments = Vec::new();
        for source in &view.arguments {
            arguments.push(
                source
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?,
            );
        }
        Ok((body, Rc::clone(&view.meanings), arguments))
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn guard_argument(
        &mut self,
        job: &GuardSource<'a>,
        context: usize,
        mut source: Option<ArgumentSource<'a>>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Option<ArgumentSource<'a>>, bool), RunError> {
        let entry = Self::guard_entry(job.root);
        let tables = program.tables.borrow();
        let predicate =
            Self::guard_predicate(job.root, &job.path, &tables, meter)?;
        let mut ready = true;
        if matches!(predicate, ir::Predicate::Function { .. }) {
            if let Some(value) = source.take() {
                let (sources, complete) = match value {
                    ArgumentSource::Sources(sources) => (sources, true),
                    ArgumentSource::Operand(query) => {
                        self.sources(program, references, query, meter)?
                    }
                };
                ready = complete && !sources.is_empty();
                if !sources.is_empty() {
                    meter.nodes(1)?;
                    meter.edges(sources.len())?;
                    let mut guarded = Vec::new();
                    for source in sources {
                        if let Some(mut inner) = self.view_state(
                            source,
                            program,
                            self.shapes,
                            meter,
                        )? {
                            self.append_guards(
                                &mut inner, job.root, &job.path, program, meter,
                            )?;
                            let prototype = if complete {
                                None
                            } else {
                                Some(self.view_entry(&inner, program, meter)?)
                            };
                            let index = self.insert_view(inner, meter)?;
                            if let Some((body, meanings, arguments)) = prototype
                            {
                                self.insert(
                                    body,
                                    meanings,
                                    Some(ValueSource::View(index)),
                                    arguments,
                                    meter,
                                )?;
                            }
                            guarded.push(ValueSource::View(index));
                        } else {
                            guarded.push(source);
                        }
                    }
                    source = Some(ArgumentSource::Sources(guarded));
                }
            } else {
                ready = false;
            }
        } else {
            let witnesses = self.guard_witnesses(job.root, program, meter)?;
            let mut tests = Vec::new();
            meter.nodes(1)?;
            crate::vm::admission::test_contexts(
                program,
                self.shapes,
                (entry, predicate, &witnesses),
                crate::vm::admission::TestReach::Value,
                meter,
                |body, meanings, _| {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    tests.push((body, Rc::new(meanings)));
                    Ok(())
                },
            )?;
            for (body, meanings) in tests {
                let mut arguments = Vec::new();
                if let Some(source) = &source {
                    meter.nodes(1)?;
                    meter.edges(1)?;
                    arguments.push(Some(source.copied(meter)?));
                }
                let target =
                    self.insert(body, meanings, None, arguments, meter)?;
                self.record_guard_entry(context, target, meter)?;
            }
        }
        Ok((source, ready))
    }
    fn admission_jobs(
        &self,
        view: &CallableView<'a>,
        spot: usize,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<(usize, usize, Vec<GuardSource<'a>>)>, RunError> {
        let body = self.view_body(view, program)?;
        let position = spot
            .checked_add(view.supplied)
            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
        if position >= program.bodies[body].arity {
            return Ok(None);
        }
        let Some(entry) = program
            .receiver_contexts
            .get(body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract)
        else {
            return Ok(None);
        };
        meter.nodes(1)?;
        let mut jobs = Vec::new();
        for guard in &view.guards {
            meter.work(1)?;
            if Self::guard_entry(guard.root) == entry && guard.spot == position
            {
                let mut job = guard.copied(meter)?;
                job.spot = 1;
                meter.edges(1)?;
                jobs.push(job);
            }
        }
        Ok((!jobs.is_empty()).then_some((entry, position, jobs)))
    }
    fn retain_stored_roots(
        &mut self,
        value: &'a Value,
        expected: &ir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        meter.work(1)?;
        for prior in &self.stored_roots {
            meter.work(1)?;
            if core::ptr::eq(prior.value, value)
                && crate::vm::admission::types_equal(
                    &prior.expected.0[0],
                    expected,
                    meter,
                )?
            {
                return Ok(());
            }
        }
        let mut roots = InputRoots::collect(
            value,
            expected,
            &self.program.tables.borrow(),
            &self.prelude,
            meter,
        )?;
        roots.closure_parts(self.program, self.shapes, &self.prelude, meter)?;
        // Retention inserts immutable contexts that this proof never removes.
        self.retain_roots(&roots, meter)?;
        let expected = crate::vm::admission::copy_type(expected, meter)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.work(1)?;
        self.stored_roots.push(StoredRoots { value, expected });
        Ok(())
    }

    fn preflight_stored(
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
        crate::vm::admission::preflight_value(self.program, value, meter)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.work(1)?;
        self.preflight_values.push(value);
        Ok(())
    }
    fn preflight_source(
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
    fn open_receiver(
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
    #[expect(
        clippy::too_many_lines,
        reason = "one VM `admit_receiver_only` mirror; its early exits follow the VM order"
    )]
    fn open_resolved_receiver(
        &self,
        view: &mut CallableView<'a>,
        count: usize,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<bool>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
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
        if crate::vm::admission::primitive_local(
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
                for source in sources {
                    meter.work(1)?;
                    if !self
                        .constructed_fits(source, body, view, program, meter)?
                    {
                        return Ok(None);
                    }
                }
                None
            }
            _ => return Ok(None),
        };
        if !paired {
            let Some(receiver) = receiver else {
                return Ok(Some(true));
            };
            let Some(opened) = crate::vm::admission::receiver_openings(
                program,
                body,
                &view.meanings.0,
                &[receiver],
                meter,
            )?
            else {
                return Ok(Some(false));
            };
            for (index, value) in opened {
                let target =
                    view.arguments.get_mut(index).ok_or_else(invalid)?;
                meter.nodes(1)?;
                meter.edges(1)?;
                *target = Some(ArgumentSource::Sources(alloc::vec![
                    ValueSource::Value(value)
                ]));
            }
            return Ok(Some(true));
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
        let mut opened_receiver = None;
        let mut kept = Vec::new();
        for other in others.clone() {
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
                    if let Some(opened) =
                        crate::vm::admission::receiver_openings(
                            program,
                            body,
                            &view.meanings.0,
                            &[value, other],
                            meter,
                        )?
                    {
                        let mut pair = (value, other);
                        for (index, opened) in opened {
                            meter.work(1)?;
                            match index {
                                0 => pair.0 = opened,
                                1 => pair.1 = opened,
                                _ => return Err(invalid()),
                            }
                        }
                        opened_receiver = Some(pair.0);
                        kept.push(ValueSource::Value(pair.1));
                    }
                }
                (None, ValueSource::Value(other)) => {
                    if let Some(opened) =
                        crate::vm::admission::constructed_pair(
                            program,
                            body,
                            &view.meanings.0,
                            other,
                            meter,
                        )?
                    {
                        kept.push(ValueSource::Value(opened));
                    }
                }
                _ => return Ok(None),
            }
        }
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
        crate::vm::admission::constructed_receiver(
            program,
            self.shapes,
            (parent.body, block, statement),
            &parent.meanings.0,
            body,
            &view.meanings.0,
            meter,
        )
    }
    /// Resolve the argument of each guard job that `selected(entry, spot)`
    /// picks.
    fn guard_arguments(
        &mut self,
        view: &mut CallableView<'a>,
        context: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        selected: impl Fn(usize, usize) -> bool,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut ready = true;
        for index in 0..view.guards.len() {
            let job = &view.guards[index];
            let selected = selected(Self::guard_entry(job.root), job.spot);
            meter.work(1)?;
            if !selected {
                continue;
            }
            let job = job.copied(meter)?;
            let source = view
                .arguments
                .get(job.spot)
                .and_then(Option::as_ref)
                .map(|source| source.copied(meter))
                .transpose()?;
            let (source, complete) = self.guard_argument(
                &job, context, source, program, references, meter,
            )?;
            ready &= complete;
            if source.is_some() || complete {
                if let Some(target) = view.arguments.get_mut(job.spot) {
                    *target = source;
                }
            }
        }
        Ok(ready)
    }
    fn insert_view(
        &mut self,
        view: CallableView<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunBound> {
        for (index, prior) in self.views.iter().enumerate() {
            meter.work(1)?;
            if prior.source != view.source
                || prior.meanings.0.len() != view.meanings.0.len()
                || prior.supplied != view.supplied
                || prior.arguments.len() != view.arguments.len()
                || prior.guards.len() != view.guards.len()
                || prior.captures.len() != view.captures.len()
            {
                continue;
            }
            let mut same = true;
            for (a, b) in prior.meanings.0.iter().zip(&view.meanings.0) {
                if !crate::vm::admission::types_equal(a, b, meter)? {
                    same = false;
                    break;
                }
            }
            if !same {
                continue;
            }
            for (a, b) in prior.arguments.iter().zip(&view.arguments) {
                if !ArgumentSource::same(a.as_ref(), b.as_ref(), meter)? {
                    same = false;
                    break;
                }
            }
            if !same {
                continue;
            }
            for (a, b) in prior.guards.iter().zip(&view.guards) {
                if !a.same(b, meter)? {
                    same = false;
                    break;
                }
            }
            if !same {
                continue;
            }
            for (a, b) in prior.captures.iter().zip(&view.captures) {
                meter.work(1)?;
                if a != b {
                    same = false;
                    break;
                }
            }
            if same {
                return Ok(index);
            }
        }
        meter.nodes(1)?;
        meter.edges(1)?;
        let index = self.views.len();
        self.views.push(view);
        Ok(index)
    }
    fn insert(
        &mut self,
        body: usize,
        meanings: Rc<Forest>,
        origin: Option<ValueSource<'a>>,
        arguments: Vec<Option<ArgumentSource<'a>>>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        for (index, prior) in self.contexts.iter().enumerate() {
            meter.work(1)?;
            if prior.body != body
                || prior.origin != origin
                || prior.meanings.0.len() != meanings.0.len()
                || prior.arguments.len() != arguments.len()
            {
                continue;
            }
            let mut equal = true;
            for (a, b) in prior.arguments.iter().zip(&arguments) {
                let same = ArgumentSource::same(a.as_ref(), b.as_ref(), meter)?;
                if !same {
                    equal = false;
                    break;
                }
            }
            if !equal {
                continue;
            }
            for (a, b) in prior.meanings.0.iter().zip(&meanings.0) {
                if !crate::vm::admission::types_equal(a, b, meter)? {
                    equal = false;
                    break;
                }
            }
            if equal {
                return Ok(index);
            }
        }
        meter.nodes(1)?;
        meter.edges(1)?;
        meter.nodes(1)?;
        let feasible = Rc::new(Feasible::build(
            self.program,
            self.shapes,
            &meanings.0,
            body,
            self.facts
                .as_deref()
                .filter(|_| origin.is_none() && arguments.is_empty()),
            meter,
        )?);
        self.contexts.push(Context {
            feasible,
            entered_by: None,
            returned_complete: false,
            outcome_copies: core::cell::RefCell::default(),
            body,
            meanings,
            origin,
            arguments,
        });
        Ok(self.contexts.len() - 1)
    }

    fn switch_source_key(
        &self,
        source: ValueSource<'a>,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        Ok(match source {
            ValueSource::Value(value) => {
                crate::vm::admission::switch_value_key(value)
            }
            ValueSource::DefaultPart(index) => {
                use crate::vm::admission::{
                    DefaultLeaf, DefaultPartKind as Kind,
                };
                match self.defaults.get(index).ok_or_else(invalid)?.kind {
                    Kind::Record { constructor, .. }
                    | Kind::Leaf(DefaultLeaf::Record { constructor, .. }) => {
                        Some(constructor)
                    }
                    Kind::Leaf(DefaultLeaf::Integer) => Some(0),
                    _ => None,
                }
            }
            ValueSource::DefaultLeaf(source) => match source.evidence.leaf {
                crate::vm::admission::DefaultLeaf::Record {
                    constructor,
                    ..
                } => Some(constructor),
                crate::vm::admission::DefaultLeaf::Integer => Some(0),
                _ => None,
            },
            ValueSource::MappedOutput(index) => {
                let output =
                    self.mapped_outputs.get(index).ok_or_else(invalid)?;
                match output.layout {
                    MapLayout::Sequence(_)
                    | MapLayout::SequenceSelection(_) => None,
                    MapLayout::Record { constructor, .. } => Some(constructor),
                }
            }
            ValueSource::Aggregate {
                context,
                block,
                statement,
                ..
            } => {
                let parent = self.contexts.get(context).ok_or_else(invalid)?;
                crate::vm::admission::switch_aggregate_key(
                    program,
                    self.shapes,
                    (parent.body, block, statement),
                    &parent.meanings.0,
                    meter,
                )?
            }
            ValueSource::Outcome { key, .. } => Some(key),
            _ => None,
        })
    }

    fn outcome_schema(
        &self,
        context: usize,
        block: usize,
        statement: usize,
        program: &crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Rc<Forest>, RunError> {
        let parent = &self.contexts[context];
        let mut copies = parent.outcome_copies.borrow_mut();
        meter.work(
            u64::try_from(copies.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if let Some((_, _, schema)) =
            copies.iter().find(|(prior_block, prior_statement, _)| {
                (*prior_block, *prior_statement) == (block, statement)
            })
        {
            return Ok(Rc::clone(schema));
        }
        let schema = crate::vm::admission::outcome_copy_schema(
            program,
            self.shapes,
            (parent.body, block, statement),
            &parent.meanings.0,
            meter,
        )?;
        meter.nodes(1 + usize::from(copies.is_empty()))?;
        meter.edges(3)?;
        let schema = Rc::new(schema);
        copies.push((block, statement, Rc::clone(&schema)));
        Ok(schema)
    }

    /// A selected field row's value: the field itself for a receiver-only
    /// call, otherwise the field applied to the arguments after the receiver.
    fn field_results(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        applied: Application<'_, 'a>,
        fields: Vec<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let Application { shape, supplied } = applied;
        if shape.parameters().len() > 1 {
            meter.nodes(1)?;
            let rest = Rc::new(crate::vm::admission::remaining_invocation(
                shape,
                1,
                &program.tables.borrow(),
                meter,
            )?);
            return self.apply_sources(
                program,
                references,
                context,
                Application {
                    shape: &rest,
                    supplied: supplied.get(1..).unwrap_or(&[]),
                },
                fields,
                meter,
            );
        }
        let mut results = Vec::new();
        for source in fields {
            meter.work(1)?;
            if let Some(view) =
                self.view_state(source, program, self.shapes, meter)?
            {
                meter.edges(1)?;
                results.push(CallResult::View(self.insert_view(view, meter)?));
            }
        }
        Ok((Vec::new(), results, true))
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one worklist that applies each callee view to the supplied arguments"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn apply_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        applied: Application<'_, 'a>,
        sources: Vec<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        let Application {
            shape,
            supplied: supplied_arguments,
        } = applied;
        let argument_count = shape.parameters().len();
        if supplied_arguments.len() > argument_count {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        }
        let mut targets = Vec::new();
        let mut completed = Vec::new();
        let mut complete = true;
        meter.nodes(2)?;
        meter.edges(sources.len())?;
        let mut pending = Vec::new();
        for source in sources {
            pending.push((source, 0usize));
        }
        let mut visited = Vec::new();
        while let Some((source, applied)) = pending.pop() {
            meter.work(1)?;
            let shape = if applied == 0 {
                Rc::clone(shape)
            } else {
                meter.nodes(1)?;
                Rc::new(crate::vm::admission::remaining_invocation(
                    shape,
                    applied,
                    &program.tables.borrow(),
                    meter,
                )?)
            };
            let view = self.prepare_view(source, program, &shape, meter)?;
            let canonical = self.insert_view(view, meter)?;
            meter.work(
                u64::try_from(visited.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if visited.contains(&(canonical, applied)) {
                continue;
            }
            meter.edges(1)?;
            visited.push((canonical, applied));
            let source = ValueSource::View(canonical);
            let mut view = self
                .view_state(source, program, self.shapes, meter)?
                .ok_or_else(|| RunError::InvalidInputReference {
                    at: Locator::default(),
                })?;
            let target = self.view_body(&view, program)?;
            let arity = program.bodies[target].arity;
            let remaining =
                arity.checked_sub(view.supplied).ok_or_else(|| {
                    RunError::InvalidInputReference {
                        at: Locator::default(),
                    }
                })?;
            let count = remaining.min(argument_count - applied);
            let supplied = view
                .supplied
                .checked_add(count)
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.nodes(1)?;
            let meanings = Rc::new(crate::vm::admission::supplied_context(
                program,
                self.shapes,
                target,
                &view.meanings.0,
                view.supplied,
                &shape,
                meter,
            )?);
            meter.nodes(1)?;
            meter.edges(supplied)?;
            let mut arguments = Vec::with_capacity(supplied);
            arguments.resize_with(supplied, || None);
            for offset in 0..count {
                meter.work(1)?;
                arguments[view.supplied + offset] = supplied_arguments
                    .get(applied + offset)
                    .and_then(Option::as_ref)
                    .map(|source| source.copied(meter))
                    .transpose()?;
            }
            for (target, source) in arguments.iter_mut().zip(&view.arguments) {
                *target = source
                    .as_ref()
                    .map(|source| source.copied(meter))
                    .transpose()?;
            }
            view.arguments = arguments;
            view.meanings = Rc::clone(&meanings);
            let input = program
                .receiver_contexts
                .get(target)
                .and_then(Option::as_ref)
                .and_then(|context| context.input_contract);
            let old = view.supplied;
            let partial = supplied < arity;
            if !partial {
                match self.open_receiver(
                    &mut view, arity, program, references, meter,
                )? {
                    Some(true) => (),
                    Some(false) => continue,
                    None => {
                        complete = false;
                        continue;
                    }
                }
            }
            let selected = |entry, spot| {
                if partial {
                    input == Some(entry) && old <= spot && spot < supplied
                } else {
                    spot < supplied && (input != Some(entry) || spot >= old)
                }
            };
            if !self.guard_arguments(
                &mut view, context, program, references, selected, meter,
            )? {
                complete = false;
                continue;
            }
            if partial {
                view.supplied = supplied;
                // The retained raw body sees the receiver as the full call
                // opens it, never a package in place of its payload.
                let mut opened = view.copied(meter)?;
                if old == 0
                    && self.open_resolved_receiver(
                        &mut opened,
                        1,
                        program,
                        meter,
                    )? != Some(true)
                {
                    opened = view.copied(meter)?;
                }
                meter.nodes(1)?;
                meter.edges(view.arguments.len())?;
                let mut retained = Vec::new();
                for source in &opened.arguments {
                    retained.push(
                        source
                            .as_ref()
                            .map(|source| source.copied(meter))
                            .transpose()?,
                    );
                }
                let projection = Rc::clone(&view.meanings);
                let index = self.insert_view(view, meter)?;
                // Preserve retained code reach without calling the raw body.
                self.insert(
                    target,
                    projection,
                    Some(ValueSource::View(index)),
                    retained,
                    meter,
                )?;
                meter.edges(1)?;
                completed.push(CallResult::View(index));
            } else {
                meter.work(
                    u64::try_from(view.guards.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                let beyond =
                    view.guards.iter().any(|guard| guard.spot >= arity);
                let applied = applied + count;
                let excess = applied < argument_count;
                let mut owner = self
                    .view_state(source, program, self.shapes, meter)?
                    .ok_or_else(|| RunError::InvalidReference {
                        at: Locator::default(),
                    })?;
                owner.meanings = Rc::clone(&meanings);
                let projection = Rc::clone(&owner.meanings);
                let owner = self.insert_view(owner, meter)?;
                let target = self.insert(
                    target,
                    projection,
                    Some(ValueSource::View(owner)),
                    view.arguments,
                    meter,
                )?;
                meter.edges(1)?;
                targets.push(target);
                if !beyond && !excess {
                    meter.edges(1)?;
                    completed.push(CallResult::Body(target));
                } else {
                    let (returned, ready) = self
                        .return_sources(program, references, target, meter)?;
                    complete &= ready && !returned.is_empty();
                    for returned in returned {
                        let mut returned = self
                            .view_state(returned, program, self.shapes, meter)?
                            .ok_or_else(|| RunError::InvalidInputReference {
                                at: Locator::default(),
                            })?;
                        for guard in &self.views[owner].guards {
                            meter.work(1)?;
                            if guard.spot < arity {
                                continue;
                            }
                            let mut transferred = guard.copied(meter)?;
                            transferred.spot = guard
                                .spot
                                .checked_sub(arity)
                                .and_then(|spot| {
                                    spot.checked_add(returned.supplied)
                                })
                                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
                            meter.edges(1)?;
                            returned.guards.push(transferred);
                        }
                        let returned = self.insert_view(returned, meter)?;
                        meter.edges(1)?;
                        if excess {
                            pending
                                .push((ValueSource::View(returned), applied));
                        } else {
                            completed.push(CallResult::View(returned));
                        }
                    }
                }
            }
        }
        Ok((targets, completed, complete))
    }

    fn insert_fold_initial(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        for (index, prior) in self.outputs.iter().enumerate() {
            meter.work(1)?;
            if prior.call == call
                && prior.source == source
                && prior.kind == NativeOutputKind::FoldInitial
            {
                return Ok(index);
            }
        }
        meter.nodes(1)?;
        meter.edges(4)?;
        let index = self.outputs.len();
        self.outputs.push(NativeOutput {
            call,
            origin: call,
            source,
            kind: NativeOutputKind::FoldInitial,
        });
        Ok(index)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one native callback model; its outputs share the same input walk"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn native_callback_application(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        at: CallSite<'_>,
        callback: crate::vm::admission::NativeCallback,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        use crate::{
            mir::{Rvalue, Statement},
            vm::admission::NativeCallback,
        };
        let CallSite {
            context,
            site,
            args,
            shape,
        } = at;
        let sequence = matches!(
            callback,
            NativeCallback::Map
                | NativeCallback::Filter
                | NativeCallback::Fold
                | NativeCallback::Sort
        );
        let payload =
            matches!(callback, NativeCallback::Map | NativeCallback::Then);
        // Filter and Sort return whole original elements; their callback
        // returns only select or order them.
        let selects =
            matches!(callback, NativeCallback::Filter | NativeCallback::Sort);
        let selection = |input_extent| {
            if callback == NativeCallback::Sort {
                NativeOutputKind::SortSequence { input_extent }
            } else {
                NativeOutputKind::FilterSequence { input_extent }
            }
        };
        let input = collection_parameter(callback);
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let function = *args.get(callback.parameter()).ok_or_else(invalid)?;
        let collection = *args.get(input).ok_or_else(invalid)?;
        let query = |operand| OperandUse {
            default: None,
            context,
            block: site.0,
            before: site.1,
            operand,
            fields: Vec::new(),
        };
        let (functions, functions_ready) =
            self.sources(program, references, query(function), meter)?;
        let (collections, mut ready) =
            self.sources(program, references, query(collection), meter)?;
        meter.nodes(2)?;
        let invocation = Rc::new(crate::vm::admission::native_callback_shape(
            program, shape, callback, meter,
        )?);
        // Each element is the callback's last argument (after Fold's accumulator).
        let element = callback.arity() - 1;
        let primitive = primitive_type(
            invocation.parameters().get(element).ok_or_else(invalid)?,
            &self.prelude,
        );
        let mut inputs = Vec::new();
        meter.nodes(1)?;
        let mut passthrough = Vec::new();
        meter.nodes(1)?;
        let mut mapped = Vec::new();
        meter.nodes(1)?;
        let mut filtered = Vec::new();
        let mut data = false;
        for source in collections {
            let original = source;
            let source = self.native_base(source, meter)?;
            meter.work(1)?;
            match source {
                ValueSource::Value(value) => {
                    let items: &[Value] = match value {
                        Value::Seq(items) if sequence => items,
                        Value::Record(record)
                            if payload && record.constructor == 0 =>
                        {
                            record.fields.get(..1).ok_or_else(invalid)?
                        }
                        Value::Record(record)
                            if payload && record.constructor != 0 =>
                        {
                            meter.edges(1)?;
                            passthrough.push(original);
                            &[]
                        }
                        _ => &[],
                    };
                    if selects {
                        if let Value::Seq(items) = value {
                            let extent = u64::try_from(items.len())
                                .map_err(|_| meter.refuse(RunBound::Edges))?;
                            if let Some(output) = self.insert_filtered_output(
                                call,
                                original,
                                selection(extent),
                                &invocation,
                                program,
                                meter,
                            )? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {
                                ready = false;
                            }
                        } else {
                            ready = false;
                        }
                    }
                    let output = if callback == NativeCallback::Map {
                        let layout = match value {
                            Value::Seq(items) => Some(MapLayout::Sequence(
                                u64::try_from(items.len()).map_err(|_| {
                                    meter.refuse(RunBound::Edges)
                                })?,
                            )),
                            Value::Record(record)
                                if record.constructor == 0 =>
                            {
                                Some(MapLayout::Record {
                                    meaning: record.meaning,
                                    constructor: record.constructor,
                                })
                            }
                            _ => None,
                        };
                        if let Some(layout) = layout {
                            let output = self.create_mapped_output(
                                call,
                                original,
                                layout,
                                &invocation,
                                program,
                                meter,
                            )?;
                            if let Some(output) = output {
                                meter.edges(1)?;
                                mapped.push(output);
                            } else {
                                ready = false;
                            }
                            output
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if primitive {
                        if !items.is_empty() {
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, None)),
                                None,
                            ));
                        }
                    } else {
                        for (index, item) in items.iter().enumerate() {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.edges(2)?;
                            inputs.push((
                                output.map(|output| (output, Some(index))),
                                Some(ArgumentSource::Sources(alloc::vec![
                                    ValueSource::Value(item)
                                ])),
                            ));
                        }
                    }
                }
                ValueSource::Aggregate {
                    kind,
                    context: creator,
                    block,
                    statement,
                } => {
                    let owner =
                        self.contexts.get(creator).ok_or_else(invalid)?;
                    let Some(Statement::Assign(_, value)) = program
                        .bodies
                        .get(owner.body)
                        .and_then(|body| body.blocks.get(block))
                        .and_then(|block| block.statements.get(statement))
                    else {
                        return Err(invalid());
                    };
                    if AggregateKind::of(value) != Some(kind) {
                        return Err(invalid());
                    }
                    let (mut operands, known) =
                        crate::vm::admission::aggregate_operands(
                            value,
                            &owner.meanings.0,
                            meter,
                        )?;
                    match value {
                        Rvalue::Array(_) | Rvalue::Repeat { .. }
                            if sequence => {}
                        Rvalue::Construct { constructor: 0, .. }
                        | Rvalue::Wrap { constructor: 0, .. }
                            if payload =>
                        {
                            operands = operands.get(..1).ok_or_else(invalid)?;
                        }
                        Rvalue::Construct { constructor, .. }
                        | Rvalue::Wrap { constructor, .. }
                            if payload && *constructor != 0 =>
                        {
                            meter.edges(1)?;
                            passthrough.push(original);
                            continue;
                        }
                        _ => continue,
                    }
                    ready &= known;
                    if !known {
                        continue;
                    }
                    let repeated = matches!(value, Rvalue::Repeat { .. });
                    let layout = match value {
                        Rvalue::Array(parts) => Some(MapLayout::Sequence(
                            u64::try_from(parts.len())
                                .map_err(|_| meter.refuse(RunBound::Edges))?,
                        )),
                        Rvalue::Repeat { length, .. } => {
                            crate::vm::admission::repeat_length(
                                length,
                                &owner.meanings.0,
                                meter,
                            )?
                            .map(MapLayout::Sequence)
                        }
                        Rvalue::Construct {
                            meaning,
                            constructor,
                            ..
                        }
                        | Rvalue::Wrap {
                            meaning,
                            constructor,
                            ..
                        } => Some(MapLayout::Record {
                            meaning: *meaning,
                            constructor: *constructor,
                        }),
                        _ => None,
                    };
                    if selects {
                        if let Some(MapLayout::Sequence(extent)) = layout {
                            if let Some(output) = self.insert_filtered_output(
                                call,
                                original,
                                selection(extent),
                                &invocation,
                                program,
                                meter,
                            )? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {
                                ready = false;
                            }
                        } else {
                            ready = false;
                        }
                    }
                    let output = if callback == NativeCallback::Map {
                        if let Some(layout) = layout {
                            let output = self.create_mapped_output(
                                call,
                                original,
                                layout,
                                &invocation,
                                program,
                                meter,
                            )?;
                            if let Some(output) = output {
                                meter.edges(1)?;
                                mapped.push(output);
                            } else {
                                ready = false;
                            }
                            output
                        } else {
                            ready = false;
                            None
                        }
                    } else {
                        None
                    };
                    if primitive {
                        if !operands.is_empty() {
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, None)),
                                None,
                            ));
                        }
                    } else {
                        for (index, operand) in operands.iter().enumerate() {
                            meter.work(1)?;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| {
                                    (output, (!repeated).then_some(index))
                                }),
                                Some(ArgumentSource::Operand(OperandUse {
                                    default: None,
                                    context: creator,
                                    block,
                                    before: statement,
                                    operand: *operand,
                                    fields: Vec::new(),
                                })),
                            ));
                        }
                    }
                }
                ValueSource::MappedOutput(index) => {
                    let prior =
                        self.mapped_outputs.get(index).ok_or_else(invalid)?;
                    let previous =
                        self.calls.get(prior.call).ok_or_else(invalid)?;
                    if !crate::vm::admission::types_equal(
                        previous.shape.result(),
                        shape.parameters().get(input).ok_or_else(invalid)?,
                        meter,
                    )? {
                        return Err(invalid());
                    }
                    ready &= previous.complete;
                    let layout = prior.layout;
                    let count = match layout {
                        MapLayout::Sequence(count)
                        | MapLayout::SequenceSelection(count)
                            if sequence =>
                        {
                            count
                        }
                        MapLayout::Record { constructor: 0, .. } if payload => {
                            1
                        }
                        _ => {
                            ready = false;
                            continue;
                        }
                    };
                    meter.nodes(1)?;
                    meter.edges(prior.elements.len())?;
                    meter.work(
                        u64::try_from(prior.elements.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    let positions = prior
                        .elements
                        .iter()
                        .map(|element| element.index)
                        .collect::<Vec<_>>();
                    if selects {
                        if let Some(output) = self.insert_filtered_output(
                            call,
                            original,
                            selection(count),
                            &invocation,
                            program,
                            meter,
                        )? {
                            meter.edges(1)?;
                            filtered.push(output);
                        } else {
                            ready = false;
                        }
                    }
                    let output = if callback == NativeCallback::Map {
                        let output = self.create_mapped_output(
                            call,
                            original,
                            layout,
                            &invocation,
                            program,
                            meter,
                        )?;
                        if let Some(output) = output {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {
                            ready = false;
                        }
                        output
                    } else {
                        None
                    };
                    if count == 0 {
                        continue;
                    }
                    if primitive {
                        meter.edges(1)?;
                        inputs
                            .push((output.map(|output| (output, None)), None));
                    } else {
                        if positions.is_empty() {
                            ready = false;
                        }
                        for position in positions {
                            let field = position.unwrap_or(0);
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            let projected = self.source_work(
                                program,
                                references,
                                SourceWork::Emit {
                                    source: original,
                                    fields: alloc::vec![field],
                                    goal: 0,
                                },
                                meter,
                            )?;
                            ready &= projected.complete;
                            if projected.values.is_empty() {
                                ready = false;
                                continue;
                            }
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, position)),
                                Some(ArgumentSource::Sources(projected.values)),
                            ));
                        }
                    }
                }
                ValueSource::DefaultLeaf(source) => {
                    let (producer_type, producer_ready) =
                        self.default_leaf_schema(source, meter)?;
                    ready &= producer_ready;
                    let current_input =
                        shape.parameters().get(input).ok_or_else(invalid)?;
                    let original_input =
                        if let ValueSource::NativeOutput(index) = original {
                            let prior =
                                self.outputs.get(index).ok_or_else(invalid)?;
                            let owner = self
                                .calls
                                .get(prior.call)
                                .ok_or_else(invalid)?;
                            ready &= owner.complete;
                            if !crate::vm::admission::types_equal(
                                owner.shape.result(),
                                current_input,
                                meter,
                            )? {
                                return Err(invalid());
                            }
                            self.calls
                                .get(prior.origin)
                                .and_then(|call| call.shape.parameters().get(1))
                                .ok_or_else(invalid)?
                        } else {
                            current_input
                        };
                    if !crate::vm::admission::types_equal(
                        producer_type,
                        original_input,
                        meter,
                    )? {
                        return Err(invalid());
                    }
                    if matches!(source.evidence.leaf,
                        crate::vm::admission::DefaultLeaf::Record {constructor, ..} if constructor != 0)
                        && payload
                    {
                        meter.edges(1)?;
                        passthrough.push(original);
                    } else if source.evidence.leaf
                        == crate::vm::admission::DefaultLeaf::Sequence
                        && callback == NativeCallback::Map
                    {
                        if let Some(output) = self.create_mapped_output(
                            call,
                            original,
                            MapLayout::Sequence(0),
                            &invocation,
                            program,
                            meter,
                        )? {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {
                            ready = false;
                        }
                    } else if source.evidence.leaf
                        == crate::vm::admission::DefaultLeaf::Sequence
                        && callback == NativeCallback::Fold
                    {
                        // An empty default runs no callback.
                    } else if source.evidence.leaf
                        == crate::vm::admission::DefaultLeaf::Sequence
                        && selects
                    {
                        if let Some(output) = self.insert_filtered_output(
                            call,
                            original,
                            selection(0),
                            &invocation,
                            program,
                            meter,
                        )? {
                            meter.edges(1)?;
                            filtered.push(output);
                        } else {
                            ready = false;
                        }
                    } else {
                        ready = false;
                    }
                }
                ValueSource::NativeOutput(index) => {
                    let prior = self.outputs.get(index).ok_or_else(invalid)?;
                    let Some(input_extent) = prior.kind.selection() else {
                        return Err(invalid());
                    };
                    let producer =
                        self.calls.get(prior.call).ok_or_else(invalid)?;
                    if !sequence {
                        ready = false;
                        continue;
                    }
                    if !crate::vm::admission::types_equal(
                        producer.shape.result(),
                        shape.parameters().get(input).ok_or_else(invalid)?,
                        meter,
                    )? {
                        return Err(invalid());
                    }
                    ready &= producer.complete;
                    let output = if callback == NativeCallback::Map {
                        let output = self.create_mapped_output(
                            call,
                            original,
                            MapLayout::SequenceSelection(input_extent),
                            &invocation,
                            program,
                            meter,
                        )?;
                        if let Some(output) = output {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {
                            ready = false;
                        }
                        output
                    } else {
                        if selects {
                            if let Some(output) = self.insert_filtered_output(
                                call,
                                original,
                                selection(input_extent),
                                &invocation,
                                program,
                                meter,
                            )? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {
                                ready = false;
                            }
                        }
                        None
                    };
                    if input_extent == 0 {
                        continue;
                    }
                    if primitive {
                        meter.edges(1)?;
                        inputs
                            .push((output.map(|output| (output, None)), None));
                    } else {
                        for index in 0..input_extent {
                            meter.work(1)?;
                            let position = usize::try_from(index)
                                .map_err(|_| meter.refuse(RunBound::Work))?;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            let projected = self.source_work(
                                program,
                                references,
                                SourceWork::Emit {
                                    source: original,
                                    fields: alloc::vec![position],
                                    goal: 0,
                                },
                                meter,
                            )?;
                            ready &= projected.complete;
                            if projected.values.is_empty() {
                                ready = false;
                                continue;
                            }
                            meter.edges(1)?;
                            inputs.push((
                                output.map(|output| (output, Some(position))),
                                Some(ArgumentSource::Sources(projected.values)),
                            ));
                        }
                    }
                }
                ValueSource::DefaultPart(_) => ready = false,
                ValueSource::Data => data = true,
                _ => (),
            }
        }
        meter.nodes(2)?;
        let mut targets = Vec::new();
        let mut completed = Vec::new();
        // Data-only elements the graph does not enumerate: the callback is
        // entered once with a `Data` element, which holds no callable.
        // Filter and Sort return original (data-only) elements. A Map or
        // Then result made of its returns is data-only too, or unknown, as
        // those returns are not placed in an output.
        let elements =
            invocation.parameters().get(element).ok_or_else(invalid)?;
        // A collection of a written meaning is folded through its `Items`
        // implementation.
        if data
            && (!self.data_only(program, elements, meter)?
                || !Self::prelude_arguments(
                    program,
                    shape.parameters(),
                    meter,
                )?)
        {
            ready = false;
        } else if data {
            if selects
                || (payload
                    && self.data_only(program, shape.result(), meter)?)
            {
                meter.edges(1)?;
                completed.push(CallResult::Data);
            } else if payload {
                ready = false;
            }
            meter.nodes(1)?;
            meter.edges(2)?;
            inputs.push((
                None,
                Some(ArgumentSource::Sources(alloc::vec![ValueSource::Data])),
            ));
        }
        // Fold threads one accumulator: its initial value, then each actual
        // callback return. Both are read back through this call's own
        // result, which also holds the initial value for an empty input.
        let accumulator = if callback == NativeCallback::Fold {
            let init = *args.first().ok_or_else(invalid)?;
            let (initial, initial_ready) =
                self.sources(program, references, query(init), meter)?;
            ready &= initial_ready;
            for source in initial {
                let output = self.insert_fold_initial(call, source, meter)?;
                meter.edges(1)?;
                completed.push(CallResult::NativeOutput(output));
            }
            let owner = self.contexts.get(context).ok_or_else(invalid)?;
            let Some(crate::mir::Terminator::Call { dest, target, .. }) =
                program
                    .bodies
                    .get(owner.body)
                    .and_then(|body| body.blocks.get(site.0))
                    .map(|block| &block.terminator)
            else {
                return Err(invalid());
            };
            // A primitive scalar accumulator carries no callable
            // provenance, so its place needs no source.
            let accumulator =
                invocation.parameters().first().ok_or_else(invalid)?;
            let scalar = primitive_type(accumulator, &self.prelude)
                || self.data_only(program, accumulator, meter)?;
            meter.nodes(1)?;
            Some((!scalar).then(|| {
                ArgumentSource::Operand(OperandUse {
                    default: None,
                    context,
                    block: *target,
                    before: 0,
                    operand: crate::mir::Operand::Local(*dest),
                    fields: Vec::new(),
                })
            }))
        } else {
            None
        };
        for source in passthrough {
            let output =
                self.insert_native_output(call, source, program, meter)?;
            meter.edges(1)?;
            completed.push(CallResult::NativeOutput(output));
        }
        // The merge compares keys only when some input holds two elements;
        // an unknown extent has already left the call incomplete.
        let compares = data
            || filtered.is_empty()
            || filtered.iter().any(|output| {
                self.outputs
                    .get(*output)
                    .and_then(|output| output.kind.selection())
                    .is_none_or(|extent| extent > 1)
            });
        for output in filtered {
            meter.edges(1)?;
            completed.push(CallResult::NativeOutput(output));
        }
        for output in mapped {
            meter.edges(1)?;
            completed.push(CallResult::MappedOutput(output));
        }
        let mut keys = Vec::new();
        for (output, input) in inputs {
            meter.nodes(1)?;
            meter.edges(functions.len())?;
            meter.work(
                u64::try_from(functions.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            let mut supplied = Vec::with_capacity(2);
            if let Some(accumulator) = &accumulator {
                meter.edges(1)?;
                supplied.push(
                    accumulator
                        .as_ref()
                        .map(|source| source.copied(meter))
                        .transpose()?,
                );
            }
            supplied.push(input);
            let (entered, callback_results, complete) = self.apply_sources(
                program,
                references,
                context,
                Application {
                    shape: &invocation,
                    supplied: &supplied,
                },
                functions.clone(),
                meter,
            )?;
            if let Some((output, index)) = output {
                self.mapped_results(output, index, &callback_results, meter)?;
            }
            if matches!(callback, NativeCallback::Then | NativeCallback::Fold) {
                meter.edges(callback_results.len())?;
                meter.work(
                    u64::try_from(callback_results.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                completed.extend(callback_results);
            } else if callback == NativeCallback::Sort {
                meter.edges(callback_results.len())?;
                keys.extend(callback_results);
            }
            // Filter's selection provenance remains distinct from callback returns.
            ready &= complete && functions_ready && !functions.is_empty();
            meter.edges(entered.len())?;
            meter.work(
                u64::try_from(entered.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            targets.extend(entered);
        }
        if callback == NativeCallback::Sort
            && compares
            && !primitive_type(invocation.result(), &self.prelude)
        {
            let (entered, complete) = self.sort_comparisons(
                program,
                references,
                &invocation,
                keys,
                meter,
            )?;
            ready &= complete;
            meter.edges(entered.len())?;
            targets.extend(entered);
        }
        Ok((targets, completed, ready))
    }

    /// `Walk::cmp` orders each pair of actual keys through the written `cmp`
    /// row of the receiver key, as `member_invoke` calls it: enter that row's
    /// body with the receiver key at its spot and every key as the other.
    /// A key without a written root row is walked structurally, and every
    /// written row reachable below it is entered the same way with the keys'
    /// projected fields; a reachable row the graph cannot place leaves the
    /// Sort incomplete.
    /// The value sources of sort keys, and whether every key is modeled.
    fn key_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        keys: Vec<CallResult>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        let mut complete = true;
        let mut sources = Vec::new();
        for key in keys {
            meter.work(1)?;
            match key {
                CallResult::Body(target) => {
                    let (returned, ready) = self
                        .return_sources(program, references, target, meter)?;
                    complete &= ready && !returned.is_empty();
                    meter.edges(returned.len())?;
                    sources.extend(returned);
                }
                CallResult::View(view) => {
                    meter.edges(1)?;
                    sources.push(ValueSource::View(view));
                }
                _ => complete = false,
            }
        }
        Ok((sources, complete))
    }
    fn sort_comparisons(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        invocation: &crate::vm::admission::InvocationShape,
        keys: Vec<CallResult>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use crate::vm::admission::WalkedComparison;
        let (sources, mut complete) =
            self.key_sources(program, references, keys, meter)?;
        let mut targets = Vec::new();
        let mut structural = false;
        for receiver in sources.clone() {
            meter.work(1)?;
            let value = match receiver {
                ValueSource::Value(value) => Some(value),
                _ => None,
            };
            match crate::vm::admission::walked_comparison(
                program,
                self.shapes,
                invocation.result(),
                value,
                &self.prelude,
                meter,
            )? {
                WalkedComparison::Structural => structural = true,
                WalkedComparison::Unmodeled => complete = false,
                WalkedComparison::Definition(body, meanings, spot) => {
                    if let Some(target) = self.enter_comparison(
                        receiver,
                        &sources,
                        body,
                        Rc::new(meanings),
                        spot,
                        meter,
                    )? {
                        targets.push(target);
                    } else {
                        complete = false;
                    }
                }
            }
        }
        if !structural {
            return Ok((targets, complete));
        }
        let Some(nested) = crate::vm::admission::nested_comparisons(
            program,
            self.shapes,
            invocation.result(),
            &self.prelude,
            meter,
        )?
        else {
            return Ok((targets, false));
        };
        for row in nested {
            meter.work(1)?;
            let meanings = Rc::new(row.meanings);
            let mut fields = Vec::new();
            for source in &sources {
                meter.nodes(1)?;
                let projected = self.source_work(
                    program,
                    references,
                    SourceWork::Emit {
                        source: *source,
                        fields: row.fields.clone(),
                        goal: 0,
                    },
                    meter,
                )?;
                complete &= projected.complete && !projected.values.is_empty();
                for value in projected.values {
                    meter.work(
                        u64::try_from(fields.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if !fields.contains(&value) {
                        meter.edges(1)?;
                        fields.push(value);
                    }
                }
            }
            for receiver in fields.clone() {
                meter.work(1)?;
                if let Some(target) = self.enter_comparison(
                    receiver,
                    &fields,
                    row.body,
                    Rc::clone(&meanings),
                    row.spot,
                    meter,
                )? {
                    targets.push(target);
                } else {
                    complete = false;
                }
            }
        }
        Ok((targets, complete))
    }

    /// Enter a written `cmp` row's body for one receiver, paired with every
    /// operand of the same position. `None` when the pair is unmodeled.
    fn enter_comparison(
        &mut self,
        receiver: ValueSource<'a>,
        operands: &[ValueSource<'a>],
        body: usize,
        meanings: Rc<Forest>,
        spot: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        // The keys share the concrete key type, so every operand fits the
        // receiver's row as its paired operand unless it arrives packed.
        if operands.iter().any(|source| {
            matches!(source, ValueSource::Value(Value::Packed(_)))
        }) {
            return Ok(None);
        }
        meter.nodes(1)?;
        meter.edges(operands.len() + 1)?;
        let mut arguments = alloc::vec![
            Some(ArgumentSource::Sources(operands.to_vec())),
            Some(ArgumentSource::Sources(operands.to_vec())),
        ];
        arguments[spot] = Some(ArgumentSource::Sources(alloc::vec![receiver]));
        let target = self.insert(body, meanings, None, arguments, meter)?;
        meter.edges(1)?;
        Ok(Some(target))
    }

    fn retain_returned_functions(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let owner = self.contexts.get(context).ok_or_else(|| {
            RunError::InvalidReference {
                at: Locator::default(),
            }
        })?;
        let ty = crate::vm::admission::local_context(
            program,
            self.shapes,
            owner.body,
            0,
            &owner.meanings.0,
            meter,
        )?;
        self.retain_callable_parts(
            program,
            references,
            ty,
            &CallableParts::Return(context),
            meter,
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one worklist over callable parts of a type and their sources"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn retain_callable_parts(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        ty: Forest,
        root: &CallableParts,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.nodes(2)?;
        meter.edges(1)?;
        let mut pending = alloc::vec![(ty, Vec::new(), None)];
        meter.nodes(1)?;
        let mut visited: Vec<(ValueSource<'a>, Forest)> = Vec::new();
        let mut complete = true;
        while let Some((ty, fields, anchor)) = pending.pop() {
            meter.work(1)?;
            match &ty.0[0] {
                ir::Type::Tuple(parts) => {
                    for (field, ty) in parts.iter().enumerate() {
                        let length = fields
                            .len()
                            .checked_add(1)
                            .ok_or_else(|| meter.refuse(RunBound::Edges))?;
                        meter.nodes(2)?;
                        meter.edges(
                            length
                                .checked_add(1)
                                .ok_or_else(|| meter.refuse(RunBound::Edges))?,
                        )?;
                        meter.work(
                            u64::try_from(length)
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        let mut path = Vec::with_capacity(length);
                        path.push(field);
                        path.extend_from_slice(&fields);
                        pending.push((
                            crate::vm::admission::copy_type(ty, meter)?,
                            path,
                            anchor,
                        ));
                    }
                }
                expected => {
                    let (sources, ready) = if let Some(source) = anchor {
                        meter.edges(fields.len())?;
                        meter.work(
                            u64::try_from(fields.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        let result = self.source_work(
                            program,
                            references,
                            SourceWork::Emit {
                                source,
                                fields: fields.clone(),
                                goal: 0,
                            },
                            meter,
                        )?;
                        (result.values, result.complete)
                    } else {
                        match root {
                            CallableParts::Return(context) => self
                                .return_fields(
                                    program, references, *context, &fields,
                                    meter,
                                )?,
                            CallableParts::Argument(query) => {
                                SourceWork::reserve(fields.len(), meter)?;
                                self.sources(
                                    program,
                                    references,
                                    OperandUse {
                                        default: None,
                                        context: query.context,
                                        block: query.block,
                                        before: query.before,
                                        operand: query.operand,
                                        fields: fields.clone(),
                                    },
                                    meter,
                                )?
                            }
                        }
                    };
                    complete &= ready;
                    for source in sources {
                        meter.work(1)?;
                        // `Data` holds no callable; at a part that is not
                        // data-only the graph cannot follow it.
                        if source == ValueSource::Data {
                            complete &=
                                self.data_only(program, expected, meter)?;
                            continue;
                        }
                        let mut known = false;
                        for (prior, ty) in &visited {
                            meter.work(1)?;
                            if *prior == source
                                && crate::vm::admission::types_equal(
                                    &ty.0[0], expected, meter,
                                )?
                            {
                                known = true;
                                break;
                            }
                        }
                        if known {
                            continue;
                        }
                        meter.edges(1)?;
                        visited.push((
                            source,
                            crate::vm::admission::copy_type(expected, meter)?,
                        ));
                        if let ValueSource::Outcome {
                            context,
                            block,
                            statement,
                            ..
                        } = source
                        {
                            let schema = self.outcome_schema(
                                context, block, statement, program, meter,
                            )?;
                            if !crate::vm::admission::types_equal(
                                &schema.0[1],
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            let parent = &self.contexts[context];
                            let Some(crate::mir::Statement::Assign(
                                _,
                                crate::mir::Rvalue::Use(operand),
                            )) = program.bodies[parent.body].blocks[block]
                                .statements
                                .get(statement)
                            else {
                                return Err(RunError::InvalidReference {
                                    at: Locator::default(),
                                });
                            };
                            let (sources, ready) = self.sources(
                                program,
                                references,
                                OperandUse {
                                    default: None,
                                    context,
                                    block,
                                    before: statement,
                                    operand: *operand,
                                    fields: Vec::new(),
                                },
                                meter,
                            )?;
                            complete &= ready;
                            for original in sources {
                                meter.nodes(1)?;
                                pending.push((
                                    crate::vm::admission::copy_type(
                                        &schema.0[0],
                                        meter,
                                    )?,
                                    Vec::new(),
                                    Some(original),
                                ));
                            }
                            continue;
                        }
                        if let ValueSource::DefaultPart(index) = source {
                            let part =
                                self.defaults.get(index).ok_or_else(|| {
                                    RunError::InvalidReference {
                                        at: Locator::default(),
                                    }
                                })?;
                            if !crate::vm::admission::types_equal(
                                &part.schema.0[0],
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= part.complete
                                && part.source_complete
                                && self.calls[part.call].complete;
                            for child in part.children.iter().filter(|_| !matches!(part.kind, crate::vm::admission::DefaultPartKind::Array(0))) {
                                meter.nodes(1)?;
                                pending.push((crate::vm::admission::copy_type(&self.defaults[*child].schema.0[0], meter)?,
                                    Vec::new(), Some(ValueSource::DefaultPart(*child))));
                            }
                            for value in &part.values {
                                meter.nodes(1)?;
                                pending.push((
                                    crate::vm::admission::copy_type(
                                        expected, meter,
                                    )?,
                                    Vec::new(),
                                    Some(*value),
                                ));
                            }
                            if part.function.is_none() {
                                continue;
                            }
                        }
                        if let ValueSource::DefaultLeaf(source) = source {
                            let (producer_type, ready) =
                                self.default_leaf_schema(source, meter)?;
                            if !crate::vm::admission::types_equal(
                                producer_type,
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= ready;
                            continue;
                        }
                        if let ValueSource::MappedOutput(index) = source {
                            let output = self
                                .mapped_outputs
                                .get(index)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            let owner = self
                                .calls
                                .get(output.call)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            if !crate::vm::admission::types_equal(
                                owner.shape.result(),
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= owner.complete;
                            let invocation =
                                crate::vm::admission::native_callback_shape(
                                    program,
                                    &owner.shape,
                                    crate::vm::admission::NativeCallback::Map,
                                    meter,
                                )?;
                            let (record, length) = match output.layout {
                                MapLayout::Sequence(length)
                                | MapLayout::SequenceSelection(length) => {
                                    (None, length)
                                }
                                MapLayout::Record {
                                    meaning,
                                    constructor,
                                } => (Some((meaning, constructor)), 1),
                            };
                            let fields =
                                crate::vm::admission::mapped_output_fields(
                                    (
                                        owner
                                            .shape
                                            .parameters()
                                            .get(1)
                                            .ok_or_else(|| {
                                                RunError::InvalidReference {
                                                    at: Locator::default(),
                                                }
                                            })?,
                                        expected,
                                    ),
                                    &invocation,
                                    record,
                                    length,
                                    &self.prelude,
                                    &program.tables.borrow(),
                                    meter,
                                )?;
                            let Some(fields) = fields else {
                                complete = false;
                                continue;
                            };
                            if length == 0 {
                                continue;
                            }
                            if output.elements.is_empty() {
                                complete = false;
                            }
                            for element in &output.elements {
                                meter.work(1)?;
                                meter.nodes(2)?;
                                meter.edges(2)?;
                                pending.push((
                                    crate::vm::admission::copy_type(
                                        &fields.0[0],
                                        meter,
                                    )?,
                                    alloc::vec![element.index.unwrap_or(0)],
                                    Some(source),
                                ));
                            }
                            continue;
                        }
                        let native = if let ValueSource::NativeOutput(index) =
                            source
                        {
                            meter.work(1)?;
                            let output =
                                *self.outputs.get(index).ok_or_else(|| {
                                    RunError::InvalidReference {
                                        at: Locator::default(),
                                    }
                                })?;
                            let owner = self
                                .calls
                                .get(output.call)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            if !crate::vm::admission::types_equal(
                                owner.shape.result(),
                                expected,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= owner.complete;
                            Some(output)
                        } else {
                            None
                        };
                        if let Some(output) = native {
                            if let Some(input_extent) = output.kind.selection()
                            {
                                let selector = output.kind.selector();
                                let owner =
                                    self.calls.get(output.call).ok_or_else(
                                        || RunError::InvalidReference {
                                            at: Locator::default(),
                                        },
                                    )?;
                                let invocation = crate::vm::admission::native_callback_shape(program, &owner.shape,
                                    selector, meter)?;
                                let fields = crate::vm::admission::filtered_output_element(
                                    (owner.shape.parameters().get(collection_parameter(selector)).ok_or_else(|| RunError::InvalidReference {at: Locator::default()})?,
                                    expected), &invocation, selector, input_extent, &self.prelude, &program.tables.borrow(), meter)?;
                                let Some(fields) = fields else {
                                    complete = false;
                                    continue;
                                };
                                if input_extent != 0 {
                                    meter.nodes(1)?;
                                    meter.edges(2)?;
                                    pending.push((
                                        fields,
                                        alloc::vec![0],
                                        Some(source),
                                    ));
                                }
                                continue;
                            }
                        }
                        let source =
                            native.map_or(source, |output| output.source);
                        if let (
                            Some(native),
                            ValueSource::DefaultLeaf(source),
                        ) = (native, source)
                        {
                            let (producer_type, producer_ready) =
                                self.default_leaf_schema(source, meter)?;
                            let first = self
                                .calls
                                .get(native.origin)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            let input =
                                first.shape.parameters().get(1).ok_or_else(
                                    || RunError::InvalidReference {
                                        at: Locator::default(),
                                    },
                                )?;
                            if !crate::vm::admission::types_equal(
                                producer_type,
                                input,
                                meter,
                            )? {
                                return Err(RunError::InvalidInputReference {
                                    at: Locator::default(),
                                });
                            }
                            complete &= producer_ready;
                            crate::vm::admission::native_record_output_leaf(
                                source.evidence.leaf,
                                input,
                                expected,
                                &program.tables.borrow(),
                                meter,
                            )?;
                            continue;
                        }
                        if matches!(expected, ir::Type::Function { .. }) {
                            let shape =
                                crate::vm::admission::callable_expectation(
                                    expected, meter,
                                )?;
                            let view = self
                                .prepare_view(source, program, &shape, meter)?;
                            let body = self.view_body(&view, program)?;
                            meter.nodes(1)?;
                            meter.edges(view.arguments.len())?;
                            let mut arguments = Vec::new();
                            for argument in &view.arguments {
                                meter.work(1)?;
                                arguments.push(
                                    argument
                                        .as_ref()
                                        .map(|source| source.copied(meter))
                                        .transpose()?,
                                );
                            }
                            meter.edges(1)?;
                            let meanings = Rc::clone(&view.meanings);
                            let view = self.insert_view(view, meter)?;
                            self.insert(
                                body,
                                meanings,
                                Some(ValueSource::View(view)),
                                arguments,
                                meter,
                            )?;
                        } else if let ValueSource::Aggregate {
                            kind,
                            context: creator,
                            block,
                            statement,
                        } = source
                        {
                            let parent = self
                                .contexts
                                .get(creator)
                                .ok_or_else(|| RunError::InvalidReference {
                                    at: Locator::default(),
                                })?;
                            let value = program
                                .bodies
                                .get(parent.body)
                                .and_then(|body| body.blocks.get(block))
                                .and_then(|block| {
                                    block.statements.get(statement)
                                });
                            if !matches!(value, Some(crate::mir::Statement::Assign(_, value)) if AggregateKind::of(value) == Some(kind))
                            {
                                return Err(RunError::InvalidReference {
                                    at: Locator::default(),
                                });
                            }
                            let (mut fields, operands, ready, identity_layer) =
                                if let Some(output) = native {
                                    let input = self
                                        .calls
                                        .get(output.origin)
                                        .and_then(|call| {
                                            call.shape.parameters().get(1)
                                        })
                                        .ok_or_else(|| {
                                            RunError::InvalidReference {
                                                at: Locator::default(),
                                            }
                                        })?;
                                    let (fields, operands) = crate::vm::admission::native_record_output_fields(
                                    program, self.shapes, (parent.body, block, statement),
                                    &parent.meanings.0, input, expected, meter)?;
                                    (fields, operands, true, false)
                                } else {
                                    crate::vm::admission::aggregate_schema(
                                        program,
                                        self.shapes,
                                        (parent.body, block, statement),
                                        &parent.meanings.0,
                                        expected,
                                        &self.prelude,
                                        meter,
                                    )?
                                };
                            complete &= ready;
                            if fields.0.len() != operands.len() {
                                return Err(RunError::InvalidReference {
                                    at: Locator::default(),
                                });
                            }
                            for field in (0..fields.0.len()).rev() {
                                meter.nodes(1)?;
                                meter.edges(1)?;
                                let ty = Forest(alloc::vec![fields
                                    .0
                                    .pop()
                                    .expect("actual aggregate member")]);
                                let (members, ready) = self.sources(
                                    program,
                                    references,
                                    OperandUse {
                                        default: None,
                                        context: creator,
                                        block,
                                        before: statement,
                                        operand: operands[field],
                                        fields: Vec::new(),
                                    },
                                    meter,
                                )?;
                                complete &= ready;
                                for member in members {
                                    if kind == AggregateKind::Pack {
                                        let valid = self.packed_payload_link(
                                            program,
                                            &ty.0[0],
                                            member,
                                            identity_layer,
                                            meter,
                                        )?;
                                        if !valid {
                                            return Err(RunError::InvalidInputReference {at: Locator::default()});
                                        }
                                    }
                                    meter.nodes(1)?;
                                    meter.edges(1)?;
                                    pending.push((
                                        crate::vm::admission::copy_type(
                                            &ty.0[0], meter,
                                        )?,
                                        Vec::new(),
                                        Some(member),
                                    ));
                                }
                            }
                        } else if let ValueSource::Value(value) = source {
                            self.retain_stored_roots(value, expected, meter)?;
                        }
                    }
                }
            }
        }
        Ok(complete)
    }

    fn packed_payload_link(
        &self,
        program: &crate::mir::Program,
        source: &ir::Type,
        payload: ValueSource<'_>,
        identity_layer: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        match payload {
            ValueSource::Aggregate {
                kind: AggregateKind::Pack,
                context,
                block,
                statement,
            } => {
                let invalid = || RunError::InvalidReference {
                    at: Locator::default(),
                };
                let parent = self.contexts.get(context).ok_or_else(invalid)?;
                let Some(crate::mir::Statement::Assign(
                    local,
                    crate::mir::Rvalue::Pack { .. },
                )) = program
                    .bodies
                    .get(parent.body)
                    .and_then(|body| body.blocks.get(block))
                    .and_then(|block| block.statements.get(statement))
                else {
                    return Err(invalid());
                };
                let target = crate::vm::admission::local_context(
                    program,
                    self.shapes,
                    parent.body,
                    *local,
                    &parent.meanings.0,
                    meter,
                )?;
                crate::vm::admission::types_equal(source, &target.0[0], meter)
                    .map_err(Into::into)
            }
            ValueSource::Value(Value::Packed(inner)) => {
                crate::vm::admission::packed_source_link(
                    program, source, inner, meter,
                )
            }
            _ => Ok(!identity_layer),
        }
    }

    fn return_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, bool), RunError> {
        self.return_fields(program, references, context, &[], meter)
    }
    fn return_fields(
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
    fn sources(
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
    fn preserved_global_initializers(
        &self,
        program: &crate::mir::Program,
        site: (usize, usize),
        definition: usize,
        pending: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        if let Some((prepared, machine)) = self.prepared.zip(self.machine) {
            let mut ready = true;
            prepared.visit_global_entries(
                machine,
                site,
                meter,
                |target, _| {
                    // Prospective live state does not establish a reaching Store.
                    if program.globals.get(definition) == Some(&Some(target)) {
                        ready = false;
                        return Ok(());
                    }
                    let mut found = false;
                    for (index, candidate) in self.contexts.iter().enumerate() {
                        meter.work(1)?;
                        if candidate.body == target {
                            found = true;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            pending.push(index);
                        }
                    }
                    ready &= found;
                    Ok(())
                },
            )?;
            Ok(ready)
        } else {
            // No authenticated prospective initializer owner is available.
            for global in &program.globals {
                meter.work(1)?;
                if global.is_some() {
                    return Ok(false);
                }
            }
            Ok(true)
        }
    }

    // Follow established execution edges before carrying a global source
    // through a call; unresolved writes cannot preserve its earlier value.
    #[expect(
        clippy::too_many_lines,
        reason = "one worklist over execution edges and the writes they reach"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn call_preserves_global(
        &self,
        program: &crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        definition: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use crate::mir::{Callee, Rvalue, Statement, Terminator};
        fn push(
            queue: &mut Vec<usize>,
            context: usize,
            meter: &RunMeter,
        ) -> Result<(), RunError> {
            meter.nodes(1)?;
            meter.edges(1)?;
            queue.push(context);
            Ok(())
        }
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        meter.nodes(2)?;
        let mut queue = Vec::new();
        let mut seen = Vec::new();
        let first = self.calls.get(call).ok_or_else(invalid)?;
        meter.nodes(1)?;
        meter.edges(1)?;
        let mut calls = alloc::vec![call];
        // Selected admission jobs may execute before the body itself.
        for &(owner, target) in &self.guard_entries {
            meter.work(1)?;
            if owner == first.context {
                push(&mut queue, target, meter)?;
            }
        }
        loop {
            while let Some(index) = calls.pop() {
                meter.work(1)?;
                let call = self.calls.get(index).ok_or_else(invalid)?;
                let block = program
                    .bodies
                    .get(call.site.0)
                    .and_then(|body| body.blocks.get(call.site.1))
                    .ok_or_else(invalid)?;
                let Terminator::Call { callee, .. } = &block.terminator else {
                    return Err(invalid());
                };
                // Arguments can trigger a lazy initializer before body entry.
                if !self.preserved_global_initializers(
                    program, call.site, definition, &mut queue, meter,
                )? {
                    return Ok(false);
                }
                if matches!(callee, Callee::Host(_)) {
                    continue;
                }
                if let Callee::Native(declaration) = callee {
                    let callback = crate::vm::admission::native_callback(
                        program,
                        *declaration,
                        meter,
                    )?;
                    // A complete call has entered every row it can run:
                    // callbacks and `sort`'s `cmp` rows in
                    // `native_callback_application`, walked, member and
                    // `read` rows in `native_walk_rows`. Those rows are
                    // its targets; the worklist below visits each.
                    let closed = callback.is_some()
                        || !matches!(
                            crate::vm::admission::native_members(
                                program,
                                *declaration,
                                &call.shape,
                                meter,
                            )?,
                            crate::vm::admission::NativeMembers::Unmodeled
                        );
                    if call.complete && closed {
                        // These operations write no globals themselves. Their
                        // actual callback and guard/initializer effects remain
                        // in the same selected-target worklist below.
                        for &target in &call.targets {
                            push(&mut queue, target, meter)?;
                        }
                        continue;
                    }
                }
                if matches!(
                    callee,
                    Callee::Derived {
                        kind: ir::Derived::Default,
                        ..
                    }
                ) && call.complete
                {
                    let mut closed = !call.results.is_empty();
                    for result in &call.results {
                        meter.work(1)?;
                        closed &= matches!(result, CallResult::DefaultLeaf(source)
                            if source.call == index && source.evidence.intrinsic.is_none());
                    }
                    let mut composite = false;
                    for result in &call.results {
                        meter.work(1)?;
                        if let CallResult::DefaultPart(part) = result {
                            let part =
                                self.defaults.get(*part).ok_or_else(invalid)?;
                            composite |= part.call == index && part.complete;
                        }
                    }
                    if closed || composite {
                        for &target in &call.targets {
                            push(&mut queue, target, meter)?;
                        }
                        continue;
                    }
                }

                if !matches!(
                    callee,
                    Callee::Body(_)
                        | Callee::Value(_)
                        | Callee::Dispatch { .. }
                ) || !call.complete
                    || (call.targets.is_empty() && call.results.is_empty())
                {
                    return Ok(false);
                }
                for &target in &call.targets {
                    meter.work(1)?;
                    push(&mut queue, target, meter)?;
                }
            }
            let Some(context) = queue.pop() else {
                return Ok(true);
            };
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if seen.contains(&context) {
                continue;
            }
            meter.nodes(1)?;
            seen.push(context);
            let body = self.contexts.get(context).ok_or_else(invalid)?.body;
            for &(owner, target) in &self.guard_entries {
                meter.work(1)?;
                if owner == context {
                    push(&mut queue, target, meter)?;
                }
            }
            for &(current, block_index) in references {
                meter.work(1)?;
                if current != body {
                    continue;
                }
                let block = program
                    .bodies
                    .get(body)
                    .and_then(|body| body.blocks.get(block_index))
                    .ok_or_else(invalid)?;
                for statement in &block.statements {
                    meter.work(1)?;
                    match statement {
                        Statement::Store {
                            definition: written,
                            ..
                        } if *written == definition => return Ok(false),
                        Statement::Assign(_, Rvalue::Native { .. }) => {
                            return Ok(false)
                        }
                        _ => (),
                    }
                }
                if !matches!(block.terminator, Terminator::Call { .. })
                    && !self.preserved_global_initializers(
                        program,
                        (body, block_index),
                        definition,
                        &mut queue,
                        meter,
                    )?
                {
                    return Ok(false);
                }
                match &block.terminator {
                    Terminator::Call { .. } => {
                        let mut found = false;
                        for (index, call) in self.calls.iter().enumerate() {
                            meter.work(1)?;
                            if call.context == context
                                && call.site == (body, block_index)
                            {
                                found = true;
                                meter.nodes(1)?;
                                meter.edges(1)?;
                                calls.push(index);
                            }
                        }
                        if !found {
                            return Ok(false);
                        }
                    }
                    Terminator::Test { .. } => return Ok(false),
                    _ => (),
                }
            }
        }
    }

    /// Whether a native can reach no written row the graph does not enter.
    /// Its member use comes from `native_members`, which classifies every
    /// prelude native: one that walks its operands must meet no written row
    /// of those members at any position of an operand type; `read` must
    /// meet none on its target; one the graph does not model is incomplete.
    fn native_walk_rows(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        call: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use crate::vm::admission::{NativeMembers, WalkedMember};
        let owner = &self.calls[call];
        let site = owner.site;
        let shape = Rc::clone(&owner.shape);
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Native(declaration),
            ..
        } = program.bodies[site.0].blocks[site.1].terminator
        else {
            return Err(RunError::InvalidReference {
                at: Locator::default(),
            });
        };
        let parameters = shape.parameters();
        match crate::vm::admission::native_members(
            program,
            declaration,
            &shape,
            meter,
        )? {
            // The sort callback models its key comparisons (`sort_comparisons`).
            NativeMembers::None | NativeMembers::Sort => Ok((Vec::new(), true)),
            NativeMembers::Unmodeled => Ok((Vec::new(), false)),
            NativeMembers::Walk(["add", "zero"]) => {
                self.sum_rows(program, live, site, &shape, meter)
            }
            NativeMembers::Walk(labels) => {
                self.walk_rows(program, live, labels, parameters, meter)
            }
            // A sequence or text extent is read without a member.
            NativeMembers::Member(WalkedMember::Len)
                if parameters.first().is_some_and(|ty| {
                    matches!(ty, ir::Type::Array { .. })
                        || matches!(ty, ir::Type::Meaning { index, .. }
                            if [self.prelude.vec, self.prelude.string].contains(&Some(*index)))
                }) =>
            {
                Ok((Vec::new(), true))
            }
            NativeMembers::Member(member) => {
                self.member_row(program, live, member, &shape, meter)
            }
            // `written_read` selects the target's row by its type and
            // calls it with the text, a primitive needing no source.
            NativeMembers::Read(target) => {
                use crate::vm::admission::{WalkedComparison, WalkedMember};
                let ir::Type::Meaning { index, .. } = target else {
                    return Ok((Vec::new(), false));
                };
                let Some(written) =
                    Self::written_receivers(program, &["read"], meter)?
                else {
                    return Ok((Vec::new(), false));
                };
                if !written.contains(&index) {
                    return Ok((Vec::new(), true));
                }
                if !crate::vm::admission::concrete_type(shape.result(), meter)? {
                    return Ok((Vec::new(), false));
                }
                match crate::vm::admission::walked_row(
                    program,
                    self.shapes,
                    (WalkedMember::Read, shape.result()),
                    &target,
                    None,
                    &self.prelude,
                    meter,
                )? {
                    WalkedComparison::Structural => Ok((Vec::new(), true)),
                    WalkedComparison::Unmodeled => Ok((Vec::new(), false)),
                    WalkedComparison::Definition(body, meanings, _) => {
                        let entered = self.enter_row(
                            program, live, body, meanings, meter,
                        )?;
                        Ok(entered.map_or_else(
                            || (Vec::new(), false),
                            |target| (alloc::vec![target], true),
                        ))
                    }
                }
            }
        }
    }

    /// The one row `len` or `concat` calls on its receiver (`member_call`
    /// in immediate.rs), selected by the receiver's type as the value's
    /// tag selects it: a meaning without arguments, every argument
    /// data-only. Any other receiver type falls back to
    /// [`Self::walk_modeled`].
    fn member_row(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        member: crate::vm::admission::WalkedMember,
        shape: &crate::vm::admission::InvocationShape,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use crate::vm::admission::WalkedComparison;
        let labels = member.labels();
        let parameters = shape.parameters();
        let Some(written) = Self::written_receivers(program, labels, meter)?
        else {
            return Ok((Vec::new(), false));
        };
        let receiver = parameters.get(member.arity() - 1).filter(|ty| {
            matches!(ty, ir::Type::Meaning { index, arguments }
                if arguments.is_empty() && written.contains(index))
        });
        let Some(receiver) = receiver else {
            return Ok((
                Vec::new(),
                self.walk_modeled(program, labels, parameters, meter)?,
            ));
        };
        if !crate::vm::admission::concrete_type(shape.result(), meter)? {
            return Ok((Vec::new(), false));
        }
        // The row is entered with no argument sources.
        for ty in parameters {
            if !self.data_only(program, ty, meter)? {
                return Ok((Vec::new(), false));
            }
        }
        match crate::vm::admission::walked_row(
            program,
            self.shapes,
            (member, shape.result()),
            receiver,
            None,
            &self.prelude,
            meter,
        )? {
            WalkedComparison::Structural => Ok((Vec::new(), true)),
            WalkedComparison::Unmodeled => Ok((Vec::new(), false)),
            WalkedComparison::Definition(body, meanings, _) => {
                let entered =
                    self.enter_row(program, live, body, meanings, meter)?;
                Ok(entered.map_or_else(
                    || (Vec::new(), false),
                    |target| (alloc::vec![target], true),
                ))
            }
        }
    }

    /// Both possible sum routes are entered. Data-only accumulators keep no
    /// callable provenance, including when an add result becomes the receiver.
    fn sum_rows(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        site: (usize, usize),
        shape: &crate::vm::admission::InvocationShape,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use crate::vm::admission::{
            DefaultTarget, WalkedComparison, WalkedMember,
        };
        let result = shape.result();
        let Some(written) =
            Self::written_receivers(program, &["add", "zero"], meter)?
        else {
            return Ok((Vec::new(), false));
        };
        if !matches!(result, ir::Type::Meaning { index, .. } if written.contains(index))
        {
            return Ok((
                Vec::new(),
                self.walk_modeled(
                    program,
                    &["add", "zero"],
                    shape.parameters(),
                    meter,
                )?,
            ));
        }
        if !matches!(result, ir::Type::Meaning { arguments, .. } if arguments.is_empty())
            || !self.data_only(program, result, meter)?
            || crate::vm::admission::opaque_meaning(program, result)
            || !Self::prelude_arguments(program, shape.parameters(), meter)?
        {
            return Ok((Vec::new(), false));
        }
        let WalkedComparison::Definition(body, meanings, _) =
            crate::vm::admission::walked_row(
                program,
                self.shapes,
                (WalkedMember::Add, result),
                result,
                None,
                &self.prelude,
                meter,
            )?
        else {
            return Ok((Vec::new(), false));
        };
        let Some(add) = self.enter_row(program, live, body, meanings, meter)?
        else {
            return Ok((Vec::new(), false));
        };
        let zero = crate::vm::admission::sum_zero_target(
            program,
            self.shapes,
            site,
            result,
            &self.prelude,
            meter,
            self.prepared,
        )?;
        let Some(
            DefaultTarget::Definition { body, meanings, .. }
            | DefaultTarget::Global {
                context: Some((body, meanings)),
                ..
            },
        ) = zero
        else {
            return Ok((alloc::vec![add], false));
        };
        // Local entries need the initializer's value provenance, not just its type.
        for block in &program.bodies[body].blocks {
            meter.work(1)?;
            for statement in &block.statements {
                meter.work(1)?;
                if matches!(statement, crate::mir::Statement::Enter { .. }) {
                    return Ok((alloc::vec![add], false));
                }
            }
        }
        let Some(zero) =
            self.enter_row(program, live, body, meanings, meter)?
        else {
            return Ok((alloc::vec![add], false));
        };
        meter.nodes(1)?;
        meter.edges(2)?;
        Ok((alloc::vec![add, zero], true))
    }

    /// The context of a written row's function `body` a native calls,
    /// with no argument sources: its data-only parameters read as `Data`.
    /// `None` for a row that admits its input by a contract, whose guards
    /// the graph does not attach here. Ordinary runs require an entered
    /// caller; retained prepares also collect unentered rows as evidence for
    /// the frozen environment and its destination profile proof.
    fn enter_row(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        body: usize,
        meanings: Forest,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        meter.work(1)?;
        if (!live
            && !self
                .prepared
                .is_some_and(crate::vm::admission::PreparedProgram::retained))
            || program
                .receiver_contexts
                .get(body)
                .and_then(Option::as_ref)
                .is_some_and(|context| context.input_contract.is_some())
        {
            return Ok(None);
        }
        meter.nodes(1)?;
        let target =
            self.insert(body, Rc::new(meanings), None, Vec::new(), meter)?;
        meter.edges(1)?;
        Ok(Some(target))
    }

    /// The meanings with a written or host row of the `labels` members;
    /// `None` when such a row's receiver is not a meaning, as it may match
    /// any type. Prelude-native and derived rows are not written.
    fn written_receivers(
        program: &crate::mir::Program,
        labels: &[&str],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<Vec<usize>>, RunError> {
        let tables = program.tables.borrow();
        let mut written = Vec::new();
        for member in &tables.dispatch {
            meter.work(1)?;
            if !labels.contains(&member.label.as_str()) {
                continue;
            }
            for row in &member.rows {
                meter.work(1)?;
                let prelude_native = matches!(row.target, ir::Implementation::Declared(index)
                    if tables.declarations.get(index).is_some_and(|declared|
                        Some(declared.namespace) == tables.prelude_namespace));
                if prelude_native
                    || matches!(row.target, ir::Implementation::Derived { .. })
                {
                    continue;
                }
                match row.receiver {
                    ir::Type::Meaning { index, .. } => {
                        meter.edges(1)?;
                        written.push(index);
                    }
                    _ => return Ok(None),
                }
            }
        }
        Ok(Some(written))
    }

    /// Whether a structural walk over values of the `parameters` types can
    /// select no written row of the `labels` members at any position: no
    /// position is a written receiver or a [`host_opaque`] type.
    fn walk_modeled(
        &self,
        program: &crate::mir::Program,
        labels: &[&str],
        parameters: &[ir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        // ponytail: a fixed visit cap stands in for a finite-shape proof of
        // non-uniform recursive types; past it the native stays incomplete.
        const VISITS: usize = 64;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let Some(written) = Self::written_receivers(program, labels, meter)?
        else {
            return Ok(false);
        };
        let tables = program.tables.borrow();
        let mut seen: Vec<ir::Type> = Vec::new();
        let mut pending = Vec::new();
        for ty in parameters {
            pending.append(&mut crate::vm::admission::copy_type(ty, meter)?.0);
        }
        while let Some(ty) = pending.pop() {
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if primitive_type(&ty, &self.prelude)
                || matches!(ty, ir::Type::Number(_))
                || seen.contains(&ty)
            {
                continue;
            }
            if seen.len() == VISITS {
                return Ok(false);
            }
            meter.nodes(1)?;
            seen.push(ty.clone());
            let mut push = |ty: &ir::Type,
                            parameters: &[usize],
                            arguments: &[ir::Type]| {
                let mut ty = crate::vm::admission::project_type(
                    ty, parameters, arguments, &tables, meter,
                )?;
                pending.append(&mut ty.0);
                Ok::<_, RunError>(())
            };
            match &ty {
                ir::Type::Tuple(parts) => {
                    for part in parts {
                        push(part, &[], &[])?;
                    }
                }
                ir::Type::Array { element, .. } => push(element, &[], &[])?,
                ir::Type::Meaning { index, arguments } => {
                    if written.contains(index) || host_opaque(program, &ty) {
                        return Ok(false);
                    }
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    if Some(*index) == self.prelude.vec
                        || Some(*index) == self.prelude.deque
                    {
                        for argument in arguments {
                            push(argument, &[], &[])?;
                        }
                    }
                    for constructor in &meaning.constructors {
                        for field in &constructor.fields {
                            push(&field.ty, &meaning.parameters, arguments)?;
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// The written rows a structural `eq`, `cmp` or `show` walk (`walk.rs`)
    /// over values of the `parameters` types can enter, and whether every
    /// one is modelled. The walk selects a row by a value's tag; the tag of a
    /// data-only value of a meaning without arguments is its static type, so
    /// each row is selected by the type at its position and its body entered
    /// with no argument sources, where a data-only parameter reads as
    /// `Data`. Positions below a written row are walked too, an
    /// over-approximation. Any other member falls back to
    /// [`Self::walk_modeled`]. A [`host_opaque`] position, a host row, a
    /// row at a generic instance or at a type that is not data-only, and a
    /// row that is not a plain function or that admits its input by a
    /// contract stay unmodelled.
    #[expect(
        clippy::too_many_lines,
        reason = "one explicit-stack walk over the walked types' positions"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn walk_rows(
        &mut self,
        program: &crate::mir::Program,
        live: bool,
        labels: &[&str],
        parameters: &[ir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use crate::vm::admission::{WalkedComparison, WalkedMember};
        // ponytail: the same visit cap as `walk_modeled`.
        const VISITS: usize = 64;
        let member = match labels {
            [label] => WalkedMember::of(label),
            _ => None,
        };
        let Some(member) = member else {
            return Ok((
                Vec::new(),
                self.walk_modeled(program, labels, parameters, meter)?,
            ));
        };
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let Some(written) = Self::written_receivers(program, labels, meter)?
        else {
            return Ok((Vec::new(), false));
        };
        let result = member.result(&self.prelude).ok_or_else(invalid)?;
        let mut targets = Vec::new();
        let mut seen: Vec<ir::Type> = Vec::new();
        let mut pending = Vec::new();
        for ty in parameters {
            pending.append(&mut crate::vm::admission::copy_type(ty, meter)?.0);
        }
        while let Some(ty) = pending.pop() {
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if primitive_type(&ty, &self.prelude)
                || matches!(ty, ir::Type::Number(_))
                || seen.contains(&ty)
            {
                continue;
            }
            if seen.len() == VISITS {
                return Ok((targets, false));
            }
            meter.nodes(1)?;
            seen.push(ty.clone());
            if host_opaque(program, &ty) {
                return Ok((targets, false));
            }
            if let ir::Type::Meaning { index, arguments } = &ty {
                if written.contains(index) {
                    // Without a static type the walk selects by the tag
                    // alone, which names an instance only when it has no
                    // arguments.
                    if !arguments.is_empty() {
                        return Ok((targets, false));
                    }
                    match crate::vm::admission::walked_row(
                        program,
                        self.shapes,
                        (member, &result),
                        &ty,
                        None,
                        &self.prelude,
                        meter,
                    )? {
                        WalkedComparison::Structural => (),
                        WalkedComparison::Unmodeled => {
                            return Ok((targets, false));
                        }
                        WalkedComparison::Definition(body, meanings, _) => {
                            if !self.data_only(program, &ty, meter)? {
                                return Ok((targets, false));
                            }
                            let Some(target) = self.enter_row(
                                program, live, body, meanings, meter,
                            )?
                            else {
                                return Ok((targets, false));
                            };
                            targets.push(target);
                        }
                    }
                }
            }
            let tables = program.tables.borrow();
            let mut push = |ty: &ir::Type,
                            parameters: &[usize],
                            arguments: &[ir::Type]| {
                let mut ty = crate::vm::admission::project_type(
                    ty, parameters, arguments, &tables, meter,
                )?;
                pending.append(&mut ty.0);
                Ok::<_, RunError>(())
            };
            match &ty {
                ir::Type::Tuple(parts) => {
                    for part in parts {
                        push(part, &[], &[])?;
                    }
                }
                ir::Type::Array { element, .. } => push(element, &[], &[])?,
                ir::Type::Meaning { index, arguments } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    if Some(*index) == self.prelude.vec
                        || Some(*index) == self.prelude.deque
                    {
                        for argument in arguments {
                            push(argument, &[], &[])?;
                        }
                    }
                    for constructor in &meaning.constructors {
                        for field in &constructor.fields {
                            push(&field.ty, &meaning.parameters, arguments)?;
                        }
                    }
                }
                _ => return Ok((targets, false)),
            }
        }
        Ok((targets, true))
    }

    /// Whether every value of type `ty` projected through `fields` (the
    /// outermost field last, as `SourceWork` pops them) is a primitive
    /// scalar, on each constructor that has the projected field.
    fn projected_primitive(
        &self,
        program: &crate::mir::Program,
        ty: &ir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        Ok(self
            .projected(program, ty, fields, meter)?
            .is_some_and(|types| {
                !types.is_empty()
                    && types.iter().all(|ty| primitive_type(ty, &self.prelude))
            }))
    }

    /// Whether no argument type is a meaning outside the prelude at its
    /// top: a native reads prelude values directly, but folds a written
    /// meaning through its `Items` implementation.
    fn prelude_arguments(
        program: &crate::mir::Program,
        types: &[ir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let tables = program.tables.borrow();
        for ty in types {
            meter.work(1)?;
            if let ir::Type::Meaning { index, .. } = ty {
                let meaning = tables.meanings.get(*index).ok_or_else(|| {
                    RunError::InvalidReference {
                        at: Locator::default(),
                    }
                })?;
                if Some(meaning.namespace) != tables.prelude_namespace {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Whether the monomorphic global `definition`, projected through
    /// `fields`, is [`Self::data_only`].
    fn data_global(
        &self,
        program: &crate::mir::Program,
        definition: usize,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let ty = {
            let tables = program.tables.borrow();
            let Some(definition) = tables.definitions.get(definition) else {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            };
            if !definition.parameters.is_empty()
                || !definition.hidden.is_empty()
            {
                return Ok(false);
            }
            crate::vm::admission::copy_type(&definition.ty, meter)?
        };
        self.projected_data_only(program, &ty.0[0], fields, meter)
    }

    /// Whether parameter `local` of `body` in the `meanings` context,
    /// projected through `fields`, is [`Self::data_only`] and not a
    /// primitive scalar (which needs no source at all).
    fn data_local(
        &self,
        program: &crate::mir::Program,
        place: (usize, usize),
        meanings: &[ir::Type],
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(ty) = crate::vm::admission::parameter_type(
            program,
            self.shapes,
            place.0,
            place.1,
            meanings,
            meter,
        )?
        else {
            return Ok(false);
        };
        Ok(!(fields.is_empty() && primitive_type(&ty, &self.prelude))
            && self.projected_data_only(program, &ty, fields, meter)?)
    }

    /// Whether every value of type `ty` projected through `fields` is
    /// [`Self::data_only`], on each constructor that has the field.
    fn projected_data_only(
        &self,
        program: &crate::mir::Program,
        ty: &ir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(types) = self.projected(program, ty, fields, meter)? else {
            return Ok(false);
        };
        if types.is_empty() {
            return Ok(false);
        }
        for ty in &types {
            if !self.data_only(program, ty, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether a Host reply part of type `ty` needs no value source: a
    /// callable, which the reply gate traces and binds, data-only
    /// ([`Self::data_only`]), or a tuple of those. A callable inside other
    /// data stays unknown.
    fn reply_gated(
        &self,
        program: &crate::mir::Program,
        ty: &ir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        match ty {
            ir::Type::Function { .. } => Ok(true),
            ir::Type::Tuple(parts) => {
                for part in parts {
                    if !self.reply_gated(program, part, meter)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            ty => self.data_only(program, ty, meter),
        }
    }

    /// Whether every type `fields` can project out of a Host reply of type
    /// `ty` is [`Self::reply_gated`].
    fn reply_part_gated(
        &self,
        program: &crate::mir::Program,
        ty: &ir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let Some(types) = self.projected(program, ty, fields, meter)? else {
            return Ok(false);
        };
        if types.is_empty() {
            return Ok(false);
        }
        for ty in &types {
            if !self.reply_gated(program, ty, meter)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether every value of the concrete type `ty` is plain data: built
    /// only from scalars, tuples, arrays, `Vec`/`Deque`, non-resource
    /// meanings with constructors and opaque non-resource meanings outside
    /// the prelude, so no part of it is a callable, a packed witness or a
    /// resource that code can reach. Such a value selects no code, so a
    /// reader of it needs no value source: the reply gate refuses any
    /// value that does not fit its result type. An opaque value is the
    /// Host's own and no code can open it, but its tag is whatever the
    /// Host built, so `walked_row` leaves a row the ordinary machine
    /// selects by tag unmodelled at such a type. A parameter (an open
    /// generic) is not data-only.
    fn data_only(
        &self,
        program: &crate::mir::Program,
        ty: &ir::Type,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        // ponytail: the same visit cap as `walk_modeled` stands in for a
        // finite-shape proof of non-uniform recursive types.
        const VISITS: usize = 64;
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let tables = program.tables.borrow();
        let mut seen: Vec<ir::Type> = Vec::new();
        let mut pending =
            core::mem::take(&mut crate::vm::admission::copy_type(ty, meter)?.0);
        while let Some(ty) = pending.pop() {
            meter.work(
                u64::try_from(seen.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            if primitive_type(&ty, &self.prelude)
                || matches!(ty, ir::Type::Number(_))
                || seen.contains(&ty)
            {
                continue;
            }
            if seen.len() == VISITS {
                return Ok(false);
            }
            meter.nodes(1)?;
            seen.push(ty.clone());
            let mut push = |ty: &ir::Type,
                            parameters: &[usize],
                            arguments: &[ir::Type]| {
                let mut ty = crate::vm::admission::project_type(
                    ty, parameters, arguments, &tables, meter,
                )?;
                pending.append(&mut ty.0);
                Ok::<_, RunError>(())
            };
            match &ty {
                ir::Type::Tuple(parts) => {
                    for part in parts {
                        push(part, &[], &[])?;
                    }
                }
                ir::Type::Array { element, .. } => push(element, &[], &[])?,
                ir::Type::Meaning { index, arguments } => {
                    let meaning =
                        tables.meanings.get(*index).ok_or_else(invalid)?;
                    if meaning.resource {
                        return Ok(false);
                    }
                    if Some(*index) == self.prelude.vec
                        || Some(*index) == self.prelude.deque
                    {
                        for argument in arguments {
                            push(argument, &[], &[])?;
                        }
                    } else if meaning.constructors.is_empty()
                        && Some(meaning.namespace) == tables.prelude_namespace
                    {
                        return Ok(false);
                    }
                    for constructor in &meaning.constructors {
                        for field in &constructor.fields {
                            push(&field.ty, &meaning.parameters, arguments)?;
                        }
                    }
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    /// Every type `fields` (innermost last) can project out of `ty`, or
    /// `None` where a projection is not a field of it.
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn projected(
        &self,
        program: &crate::mir::Program,
        ty: &ir::Type,
        fields: &[usize],
        meter: &Rc<RunMeter>,
    ) -> Result<Option<Vec<ir::Type>>, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let tables = program.tables.borrow();
        let mut current =
            core::mem::take(&mut crate::vm::admission::copy_type(ty, meter)?.0);
        for field in fields.iter().rev() {
            let mut next = Vec::new();
            for ty in &current {
                meter.work(1)?;
                let mut projected =
                    |ty: &ir::Type,
                     parameters: &[usize],
                     arguments: &[ir::Type]| {
                        let mut ty = crate::vm::admission::project_type(
                            ty, parameters, arguments, &tables, meter,
                        )?;
                        next.append(&mut ty.0);
                        Ok::<_, RunError>(())
                    };
                match ty {
                    ir::Type::Tuple(parts) => match parts.get(*field) {
                        Some(part) => projected(part, &[], &[])?,
                        None => return Ok(None),
                    },
                    ir::Type::Array { element, .. } => {
                        projected(element, &[], &[])?;
                    }
                    ir::Type::Meaning { index, arguments }
                        if Some(*index) == self.prelude.vec
                            || Some(*index) == self.prelude.deque =>
                    {
                        projected(
                            arguments.first().ok_or_else(invalid)?,
                            &[],
                            &[],
                        )?;
                    }
                    ir::Type::Meaning { index, arguments } => {
                        let meaning =
                            tables.meanings.get(*index).ok_or_else(invalid)?;
                        for constructor in &meaning.constructors {
                            if let Some(original) =
                                constructor.fields.get(*field)
                            {
                                projected(
                                    &original.ty,
                                    &meaning.parameters,
                                    arguments,
                                )?;
                            }
                        }
                    }
                    _ => return Ok(None),
                }
            }
            current = next;
        }
        Ok(Some(current))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the source interpreter: one worklist whose arms share pending and results"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn source_work(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        initial: SourceWork<'a>,
        meter: &Rc<RunMeter>,
    ) -> Result<SourceResult<'a>, RunError> {
        use crate::mir::{Operand, Rvalue, Statement, Terminator};
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        meter.nodes(4)?;
        meter.edges(1)?;
        let mut results = alloc::vec![SourceResult {
            values: Vec::new(),
            complete: true,
            done: false
        }];
        let mut pending = Vec::new();
        let mut visited = alloc::collections::VecDeque::new();
        let mut preflight: Vec<(ValueSource<'a>, usize)> = Vec::new();
        let mut receivers: Vec<(usize, usize, usize)> = Vec::new();
        meter.nodes(1)?;
        let mut switch_inputs: Vec<(OperandUse, usize)> = Vec::new();
        meter.nodes(1)?;
        let mut outcome_inputs: Vec<(OperandUse, usize)> = Vec::new();
        // A default's global slot as (initialized by an earlier read, unset)
        // on some path; both mean no single slot state dominates the site.
        let mut slot_paths = (false, false);
        SourceWork::reserve(0, meter)?;
        pending.push(SourceWork::Done { goal: 0 });
        let extent = if let SourceWork::Read { value, .. } = &initial {
            value.fields.len()
        } else {
            0
        };
        SourceWork::reserve(extent, meter)?;
        pending.push(initial);
        'work: while let Some(job) = pending.pop() {
            meter.work(1)?;
            let (mut item, goal) = match job {
                SourceWork::Done { goal } => {
                    results[goal].done = true;
                    continue;
                }
                SourceWork::Readiness { goal, prior } => {
                    results[goal].complete &=
                        results[prior].done && results[prior].complete;
                    continue;
                }
                SourceWork::Receiver {
                    mut view,
                    count,
                    goal,
                } => {
                    let body = self.view_body(&view, program)?;
                    if count > program.bodies[body].arity {
                        return Err(invalid());
                    }
                    let canonical = self.insert_view(view, meter)?;
                    meter.work(
                        u64::try_from(receivers.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if let Some((_, _, prior)) =
                        receivers.iter().find(|(index, extent, _)| {
                            *index == canonical && *extent == count
                        })
                    {
                        let prior = *prior;
                        let ready =
                            results[prior].done && results[prior].complete;
                        results[goal].complete &= ready;
                        let count = results[prior].values.len();
                        meter.edges(count)?;
                        meter.work(
                            u64::try_from(count)
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        for index in 0..count {
                            let value = results[prior].values[index];
                            results[goal].values.push(value);
                        }
                        continue;
                    }
                    meter.edges(1)?;
                    receivers.push((canonical, count, goal));
                    view = self.views[canonical].copied(meter)?;
                    meter.nodes(1)?;
                    meter.edges(count)?;
                    let mut arguments = Vec::new();
                    let before = pending.len();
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
                        let child = results.len();
                        arguments.push(child);
                        match view.arguments[index].take() {
                            Some(ArgumentSource::Operand(query)) => {
                                results.push(SourceResult {
                                    values: Vec::new(),
                                    complete: true,
                                    done: false,
                                });
                                SourceWork::reserve(0, meter)?;
                                pending.push(SourceWork::Done { goal: child });
                                SourceWork::reserve(query.fields.len(), meter)?;
                                pending.push(SourceWork::Read {
                                    value: query,
                                    goal: child,
                                });
                            }
                            source => {
                                let mut values = match source {
                                    Some(ArgumentSource::Sources(values)) => {
                                        values
                                    }
                                    _ => Vec::new(),
                                };
                                let mut complete = !values.is_empty()
                                    || crate::vm::admission::primitive_local(
                                        program,
                                        self.shapes,
                                        body,
                                        index + 1,
                                        &view.meanings.0,
                                        &self.prelude,
                                        meter,
                                    )?;
                                if !complete
                                    && self.data_local(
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
                                results.push(SourceResult {
                                    values,
                                    complete,
                                    done: true,
                                });
                            }
                        }
                    }
                    SourceWork::reserve(0, meter)?;
                    meter.work(
                        u64::try_from(pending.len() - before)
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    pending.insert(
                        before,
                        SourceWork::ReceiverReads {
                            view,
                            count,
                            goal,
                            arguments,
                        },
                    );
                    continue;
                }
                SourceWork::ReceiverReads {
                    mut view,
                    count,
                    goal,
                    arguments,
                } => {
                    meter.nodes(2)?;
                    meter.edges(1)?;
                    let ready = results.len();
                    results.push(SourceResult {
                        values: Vec::new(),
                        complete: true,
                        done: false,
                    });
                    let before = pending.len();
                    SourceWork::reserve(0, meter)?;
                    pending.push(SourceWork::Done { goal: ready });
                    for (index, child) in arguments.into_iter().enumerate() {
                        meter.work(1)?;
                        results[ready].complete &=
                            results[child].done && results[child].complete;
                        let values =
                            core::mem::take(&mut results[child].values);
                        for source in &values {
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {
                                source: *source,
                                goal: ready,
                            });
                        }
                        view.arguments[index] = (!values.is_empty())
                            .then_some(ArgumentSource::Sources(values));
                    }
                    SourceWork::reserve(0, meter)?;
                    meter.work(
                        u64::try_from(pending.len() - before)
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    pending.insert(
                        before,
                        SourceWork::FinishReceiver {
                            view,
                            count,
                            goal,
                            ready,
                        },
                    );
                    continue;
                }
                SourceWork::FinishReceiver {
                    mut view,
                    count,
                    goal,
                    ready,
                } => {
                    if !results[ready].done || !results[ready].complete {
                        results[goal].complete = false;
                        continue;
                    }
                    match self.open_resolved_receiver(
                        &mut view, count, program, meter,
                    )? {
                        Some(true) => {
                            let view = self.insert_view(view, meter)?;
                            meter.edges(1)?;
                            results[goal].values.push(ValueSource::View(view));
                        }
                        Some(false) => (),
                        None => results[goal].complete = false,
                    }
                    continue;
                }
                SourceWork::FinishAdmitReceiver {
                    mut value,
                    jobs,
                    entry,
                    position,
                    receiver,
                } => {
                    let goal = value.goal;
                    if !results[receiver].done || !results[receiver].complete {
                        results[goal].complete = false;
                        continue;
                    }
                    let Some(source) =
                        results[receiver].values.first().copied()
                    else {
                        if value.part == 0 {
                            SourceWork::emit(
                                &mut pending,
                                value.original,
                                &value.value.fields,
                                goal,
                                meter,
                            )?;
                        } else {
                            SourceWork::read(
                                &mut pending,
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
                        continue;
                    };
                    let mut view = self
                        .view_state(source, program, self.shapes, meter)?
                        .ok_or_else(invalid)?;
                    meter.work(
                        u64::try_from(view.guards.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    view.guards.retain(|guard| {
                        Self::guard_entry(guard.root) != entry
                            || guard.spot != position
                    });
                    let mut source =
                        ValueSource::View(self.insert_view(view, meter)?);
                    for (parent, capture, _) in value.path.drain(..).rev() {
                        let mut view = self
                            .view_state(
                                ValueSource::View(parent),
                                program,
                                self.shapes,
                                meter,
                            )?
                            .ok_or_else(invalid)?;
                        Self::replace_capture(
                            &mut view, capture, source, meter,
                        )?;
                        source =
                            ValueSource::View(self.insert_view(view, meter)?);
                    }
                    meter.nodes(2)?;
                    meter.edges(1)?;
                    let argument = results.len();
                    results.push(SourceResult {
                        values: Vec::new(),
                        complete: true,
                        done: false,
                    });
                    SourceWork::reserve(value.value.fields.len(), meter)?;
                    pending.push(SourceWork::FinishAdmitJobs {
                        context: value.value.context,
                        goal,
                        argument,
                        source,
                        jobs,
                        part: value.part,
                        fields: value.value.fields,
                    });
                    SourceWork::reserve(0, meter)?;
                    pending.push(SourceWork::Done { goal: argument });
                    SourceWork::read(
                        &mut pending,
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
                    continue;
                }
                SourceWork::OutcomeSources {
                    sources,
                    goal,
                    context,
                    block,
                    statement,
                } => {
                    let mut complete = results[goal].complete
                        && results[sources].done
                        && results[sources].complete;
                    for source in &results[sources].values {
                        meter.work(1)?;
                        let original = self.native_base(*source, meter)?;
                        if original == ValueSource::Data {
                            SourceWork::emit(
                                &mut pending,
                                ValueSource::Data,
                                &[],
                                goal,
                                meter,
                            )?;
                        } else if let Some(key) =
                            self.switch_source_key(original, program, meter)?
                        {
                            SourceWork::emit(
                                &mut pending,
                                ValueSource::Outcome {
                                    context,
                                    block,
                                    statement,
                                    key,
                                },
                                &[],
                                goal,
                                meter,
                            )?;
                        } else {
                            complete = false;
                        }
                    }
                    results[goal].complete = complete;
                    continue;
                }
                SourceWork::SwitchSources {
                    sources,
                    goal,
                    context,
                    block,
                    target,
                    fields,
                } => {
                    let mut complete = results[goal].complete
                        && results[sources].done
                        && results[sources].complete;
                    let parent =
                        self.contexts.get(context).ok_or_else(invalid)?;
                    let Some(Terminator::Switch {
                        cases, otherwise, ..
                    }) = program
                        .bodies
                        .get(parent.body)
                        .and_then(|body| body.blocks.get(block))
                        .map(|block| &block.terminator)
                    else {
                        return Err(invalid());
                    };
                    for source in &results[sources].values {
                        meter.work(1)?;
                        let physical = self.native_base(*source, meter)?;
                        // Data-only values may take any case; every part
                        // of them is data-only.
                        if physical == ValueSource::Data {
                            SourceWork::emit(
                                &mut pending,
                                ValueSource::Data,
                                &[],
                                goal,
                                meter,
                            )?;
                            continue;
                        }
                        let key =
                            self.switch_source_key(physical, program, meter)?;
                        if let Some(key) = key {
                            meter.work(
                                u64::try_from(cases.len()).map_err(|_| {
                                    meter.refuse(RunBound::Work)
                                })?,
                            )?;
                            let selected = cases
                                .iter()
                                .find(|(case, _)| *case == key)
                                .map(|(_, block)| *block)
                                .or(*otherwise);
                            if selected != Some(target) {
                                continue;
                            }
                        } else {
                            complete = false;
                        }
                        SourceWork::emit(
                            &mut pending,
                            *source,
                            &fields,
                            goal,
                            meter,
                        )?;
                    }
                    results[goal].complete = complete;
                    continue;
                }
                SourceWork::PreflightSources {
                    sources,
                    goal,
                    allow_empty,
                } => {
                    if results[sources].values.is_empty() && !allow_empty {
                        results[goal].complete = false;
                    }
                    results[goal].complete &=
                        results[sources].done && results[sources].complete;
                    for source in &results[sources].values {
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Preflight {
                            source: *source,
                            goal,
                        });
                    }
                    continue;
                }
                SourceWork::Preflight { source, goal } => {
                    if let ValueSource::NativeOutput(index) = source {
                        let output =
                            self.outputs.get(index).ok_or_else(invalid)?;
                        results[goal].complete &= self
                            .calls
                            .get(output.call)
                            .ok_or_else(invalid)?
                            .complete;
                    }
                    let source = self.native_base(source, meter)?;
                    meter.work(
                        u64::try_from(preflight.len())
                            .map_err(|_| meter.refuse(RunBound::Work))?,
                    )?;
                    if let Some((_, prior)) =
                        preflight.iter().find(|(prior, _)| *prior == source)
                    {
                        results[goal].complete &=
                            results[*prior].done && results[*prior].complete;
                        continue;
                    }
                    meter.nodes(2)?;
                    meter.edges(2)?;
                    let owner = results.len();
                    results.push(SourceResult {
                        values: Vec::new(),
                        complete: true,
                        done: false,
                    });
                    preflight.push((source, owner));
                    SourceWork::reserve(0, meter)?;
                    pending.push(SourceWork::PreflightSources {
                        sources: owner,
                        goal,
                        allow_empty: true,
                    });
                    SourceWork::reserve(0, meter)?;
                    pending.push(SourceWork::Done { goal: owner });
                    if let ValueSource::NativeOutput(index) = source {
                        let output =
                            self.outputs.get(index).ok_or_else(invalid)?;
                        if output.kind.selection().is_some() {
                            results[owner].complete &= self
                                .calls
                                .get(output.call)
                                .ok_or_else(invalid)?
                                .complete;
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {
                                source: output.source,
                                goal: owner,
                            });
                            continue;
                        }
                    }
                    if let ValueSource::DefaultPart(index) = source {
                        let part =
                            self.defaults.get(index).ok_or_else(invalid)?;
                        results[owner].complete &= part.complete
                            && part.source_complete
                            && self.calls[part.call].complete;
                        for child in part.children.iter().filter(|_| {
                            !matches!(
                                part.kind,
                                crate::vm::admission::DefaultPartKind::Array(0)
                            )
                        }) {
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {
                                source: ValueSource::DefaultPart(*child),
                                goal: owner,
                            });
                        }
                        for value in &part.values {
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {
                                source: *value,
                                goal: owner,
                            });
                        }
                        if part.function.is_none() {
                            continue;
                        }
                    }
                    if let ValueSource::DefaultLeaf(source) = source {
                        results[owner].complete &=
                            self.default_leaf_schema(source, meter)?.1;
                        continue;
                    }
                    if let ValueSource::MappedOutput(index) = source {
                        let output = self
                            .mapped_outputs
                            .get(index)
                            .ok_or_else(invalid)?;
                        let call =
                            self.calls.get(output.call).ok_or_else(invalid)?;
                        results[owner].complete &= call.complete;
                        let invocation =
                            crate::vm::admission::native_callback_shape(
                                program,
                                &call.shape,
                                crate::vm::admission::NativeCallback::Map,
                                meter,
                            )?;
                        let primitive =
                            primitive_type(invocation.result(), &self.prelude);
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Preflight {
                            source: output.source,
                            goal: owner,
                        });
                        if !matches!(
                            output.layout,
                            MapLayout::Sequence(0)
                                | MapLayout::SequenceSelection(0)
                        ) && output.elements.is_empty()
                        {
                            results[owner].complete = false;
                        }
                        for element in &output.elements {
                            meter.work(1)?;
                            meter.nodes(2)?;
                            meter.edges(1)?;
                            let child = results.len();
                            results.push(SourceResult {
                                values: Vec::new(),
                                complete: !element.results.is_empty(),
                                done: false,
                            });
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::PreflightSources {
                                sources: child,
                                goal: owner,
                                allow_empty: primitive,
                            });
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Done { goal: child });
                            for result in &element.results {
                                results[child].complete &= self
                                    .emit_completed(
                                        *result,
                                        Demand {
                                            fields: &[],
                                            goal: child,
                                        },
                                        &mut pending,
                                        program,
                                        references,
                                        meter,
                                    )?;
                            }
                        }
                        continue;
                    }
                    if let ValueSource::Value(value) = source {
                        self.preflight_stored(value, meter)?;
                        continue;
                    }
                    // Data-only values hold no code to preflight; the reply
                    // gate checks a reply's value against its result type.
                    if source == ValueSource::Data {
                        continue;
                    }
                    meter.nodes(1)?;
                    let mut queries = Vec::new();
                    if let ValueSource::Aggregate {
                        kind,
                        context,
                        block,
                        statement,
                    } = source
                    {
                        let parent =
                            self.contexts.get(context).ok_or_else(invalid)?;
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
                        let (fields, ready) =
                            crate::vm::admission::aggregate_operands(
                                value,
                                &parent.meanings.0,
                                meter,
                            )?;
                        results[owner].complete &= ready;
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
                    } else {
                        let Some(view) = self.view_state(
                            source,
                            program,
                            self.shapes,
                            meter,
                        )?
                        else {
                            results[owner].complete = false;
                            continue;
                        };
                        let body = self.view_body(&view, program)?;
                        for (index, argument) in view
                            .arguments
                            .iter()
                            .enumerate()
                            .take(view.supplied)
                        {
                            meter.work(1)?;
                            match argument {
                                Some(ArgumentSource::Sources(sources)) => {
                                    if sources.is_empty() {
                                        results[owner].complete &= crate::vm::admission::primitive_local(program,self.shapes,body,index+1,&view.meanings.0,&self.prelude,meter)?
                                            || self.data_local(program, (body, index + 1), &view.meanings.0, &[], meter)?;
                                    }
                                    for source in sources {
                                        SourceWork::reserve(0, meter)?;
                                        pending.push(SourceWork::Preflight {
                                            source: *source,
                                            goal: owner,
                                        });
                                    }
                                }
                                Some(ArgumentSource::Operand(query)) => {
                                    SourceWork::reserve(
                                        query.fields.len(),
                                        meter,
                                    )?;
                                    queries.push(query.clone());
                                }
                                None => {
                                    results[owner].complete &=
                                        crate::vm::admission::primitive_local(
                                            program,
                                            self.shapes,
                                            body,
                                            index + 1,
                                            &view.meanings.0,
                                            &self.prelude,
                                            meter,
                                        )? || self.data_local(
                                            program,
                                            (body, index + 1),
                                            &view.meanings.0,
                                            &[],
                                            meter,
                                        )?;
                                }
                            }
                        }
                        match view.source {
                            ValueSource::Closure {
                                context,
                                block,
                                statement,
                            } => {
                                let parent = self
                                    .contexts
                                    .get(context)
                                    .ok_or_else(invalid)?;
                                let Some(Statement::Assign(
                                    _,
                                    Rvalue::Closure { captures, .. },
                                )) = program
                                    .bodies
                                    .get(parent.body)
                                    .and_then(|body| body.blocks.get(block))
                                    .and_then(|block| {
                                        block.statements.get(statement)
                                    })
                                else {
                                    return Err(invalid());
                                };
                                meter.nodes(captures.len())?;
                                meter.edges(captures.len())?;
                                for (index, operand) in
                                    captures.iter().enumerate()
                                {
                                    meter.work(
                                        u64::try_from(view.captures.len())
                                            .map_err(|_| {
                                                meter.refuse(RunBound::Work)
                                            })?
                                            .checked_add(1)
                                            .ok_or_else(|| {
                                                meter.refuse(RunBound::Work)
                                            })?,
                                    )?;
                                    if let Some((_, source)) = view
                                        .captures
                                        .iter()
                                        .find(|(slot, _)| *slot == index)
                                    {
                                        SourceWork::reserve(0, meter)?;
                                        pending.push(SourceWork::Preflight {
                                            source: *source,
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
                            }
                            ValueSource::Value(Value::Function(closure)) => {
                                for (index, value) in
                                    closure.captures.iter().enumerate()
                                {
                                    meter.work(
                                        u64::try_from(view.captures.len())
                                            .map_err(|_| {
                                                meter.refuse(RunBound::Work)
                                            })?
                                            .checked_add(1)
                                            .ok_or_else(|| {
                                                meter.refuse(RunBound::Work)
                                            })?,
                                    )?;
                                    let source = view
                                        .captures
                                        .iter()
                                        .find(|(slot, _)| *slot == index)
                                        .map_or(
                                            ValueSource::Value(value),
                                            |(_, source)| *source,
                                        );
                                    SourceWork::reserve(0, meter)?;
                                    pending.push(SourceWork::Preflight {
                                        source,
                                        goal: owner,
                                    });
                                }
                            }
                            ValueSource::Dispatch { .. }
                            | ValueSource::DefaultPart(_) => (),
                            _ => results[owner].complete = false,
                        }
                    }
                    for query in queries {
                        meter.nodes(2)?;
                        meter.edges(1)?;
                        let child = results.len();
                        // Any primitive scalar place, not only a parameter,
                        // holds no callable part to preflight.
                        let empty = if query.fields.is_empty() {
                            if let Operand::Local(local) = query.operand {
                                let context = self
                                    .contexts
                                    .get(query.context)
                                    .ok_or_else(invalid)?;
                                meter.nodes(1)?;
                                primitive_type(
                                    &crate::vm::admission::local_context(
                                        program,
                                        self.shapes,
                                        context.body,
                                        local,
                                        &context.meanings.0,
                                        meter,
                                    )?
                                    .0[0],
                                    &self.prelude,
                                )
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        results.push(SourceResult {
                            values: Vec::new(),
                            complete: true,
                            done: false,
                        });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::PreflightSources {
                            sources: child,
                            goal: owner,
                            allow_empty: empty,
                        });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done { goal: child });
                        SourceWork::reserve(query.fields.len(), meter)?;
                        pending.push(SourceWork::Read {
                            value: query,
                            goal: child,
                        });
                    }
                    continue;
                }
                SourceWork::Emit {
                    mut source,
                    mut fields,
                    goal,
                } => {
                    if let ValueSource::DefaultPart(index) = source {
                        use crate::vm::admission::DefaultPartKind as Kind;
                        let part =
                            self.defaults.get(index).ok_or_else(invalid)?;
                        results[goal].complete &= part.complete
                            && part.source_complete
                            && self.calls[part.call].complete;
                        if matches!(part.kind, Kind::Written)
                            && part.function.is_none()
                        {
                            if part.values.is_empty() {
                                results[goal].complete = false;
                            }
                            for value in &part.values {
                                SourceWork::emit(
                                    &mut pending,
                                    *value,
                                    &fields,
                                    goal,
                                    meter,
                                )?;
                            }
                            continue;
                        }
                        if let Some(field) = fields.pop() {
                            let child = match part.kind {
                                Kind::Array(length) if field < length => {
                                    part.children.first().copied()
                                }
                                Kind::Tuple | Kind::Record { .. } => {
                                    part.children.get(field).copied()
                                }
                                _ => None,
                            };
                            if let Some(child) = child {
                                SourceWork::emit(
                                    &mut pending,
                                    ValueSource::DefaultPart(child),
                                    &fields,
                                    goal,
                                    meter,
                                )?;
                            } else {
                                results[goal].complete = false;
                            }
                            continue;
                        }
                    }
                    // Every part of a data-only value is data-only.
                    if source == ValueSource::Data {
                        fields.clear();
                    }
                    let input = match source {
                        ValueSource::MappedOutput(index) => Some(
                            self.mapped_outputs
                                .get(index)
                                .ok_or_else(invalid)?
                                .source,
                        ),
                        ValueSource::NativeOutput(index)
                            if fields.is_empty() =>
                        {
                            let output =
                                self.outputs.get(index).ok_or_else(invalid)?;
                            output
                                .kind
                                .selection()
                                .is_some()
                                .then_some(output.source)
                        }
                        _ => None,
                    };
                    if let Some(source) = input {
                        meter.nodes(2)?;
                        let input = results.len();
                        results.push(SourceResult {
                            values: Vec::new(),
                            complete: true,
                            done: false,
                        });
                        SourceWork::reserve(0, meter)?;
                        pending
                            .push(SourceWork::Readiness { goal, prior: input });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done { goal: input });
                        SourceWork::emit(
                            &mut pending,
                            source,
                            &[],
                            input,
                            meter,
                        )?;
                    }
                    if let ValueSource::NativeOutput(index) = source {
                        let output =
                            self.outputs.get(index).ok_or_else(invalid)?;
                        results[goal].complete &= self
                            .calls
                            .get(output.call)
                            .ok_or_else(invalid)?
                            .complete;
                    }
                    if let ValueSource::DefaultLeaf(source) = source {
                        results[goal].complete &=
                            self.default_leaf_schema(source, meter)?.1;
                        if !fields.is_empty() {
                            results[goal].complete = false;
                            continue;
                        }
                    }
                    if let ValueSource::MappedOutput(index) = source {
                        let output = self
                            .mapped_outputs
                            .get(index)
                            .ok_or_else(invalid)?;
                        results[goal].complete &= self
                            .calls
                            .get(output.call)
                            .ok_or_else(invalid)?
                            .complete;
                        if let Some(field) = fields.pop() {
                            let valid = match output.layout {
                                MapLayout::Sequence(length)
                                | MapLayout::SequenceSelection(length) => {
                                    u64::try_from(field)
                                        .is_ok_and(|field| field < length)
                                }
                                MapLayout::Record { .. } => field == 0,
                            };
                            if !valid {
                                results[goal].complete = false;
                                continue;
                            }
                            let mut found = false;
                            for element in &output.elements {
                                meter.work(1)?;
                                if element
                                    .index
                                    .is_some_and(|index| index != field)
                                {
                                    continue;
                                }
                                for result in &element.results {
                                    found = true;
                                    results[goal].complete &= self
                                        .emit_completed(
                                            *result,
                                            Demand {
                                                fields: &fields,
                                                goal,
                                            },
                                            &mut pending,
                                            program,
                                            references,
                                            meter,
                                        )?;
                                }
                            }
                            if !found {
                                results[goal].complete = false;
                            }
                            continue;
                        }
                        // Publishing the known layout does not certify unknown
                        // callback returns; resolve their original result sources.
                        meter.nodes(2)?;
                        let ready = results.len();
                        let empty = matches!(
                            output.layout,
                            MapLayout::Sequence(0)
                                | MapLayout::SequenceSelection(0)
                        );
                        results.push(SourceResult {
                            values: Vec::new(),
                            complete: empty || !output.elements.is_empty(),
                            done: false,
                        });
                        SourceWork::reserve(0, meter)?;
                        pending
                            .push(SourceWork::Readiness { goal, prior: ready });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done { goal: ready });
                        for element in &output.elements {
                            meter.work(1)?;
                            if element.results.is_empty() {
                                results[ready].complete = false;
                            }
                            for result in &element.results {
                                results[ready].complete &= self
                                    .emit_completed(
                                        *result,
                                        Demand {
                                            fields: &[],
                                            goal: ready,
                                        },
                                        &mut pending,
                                        program,
                                        references,
                                        meter,
                                    )?;
                            }
                        }
                    }
                    if !fields.is_empty() {
                        if let ValueSource::NativeOutput(index) = source {
                            let output =
                                self.outputs.get(index).ok_or_else(invalid)?;
                            if let Some(input_extent) = output.kind.selection()
                            {
                                let field = u64::try_from(
                                    fields.pop().ok_or_else(invalid)?,
                                )
                                .map_err(|_| meter.refuse(RunBound::Work))?;
                                // Filter compacts later elements forward; Sort
                                // may move any original element to any position.
                                let first = if matches!(
                                    output.kind,
                                    NativeOutputKind::SortSequence { .. }
                                ) {
                                    0
                                } else {
                                    field
                                };
                                if field >= input_extent {
                                    results[goal].complete = false;
                                } else {
                                    for index in first..input_extent {
                                        meter.work(1)?;
                                        fields.push(
                                            usize::try_from(index).map_err(
                                                |_| {
                                                    meter.refuse(RunBound::Work)
                                                },
                                            )?,
                                        );
                                        SourceWork::emit(
                                            &mut pending,
                                            output.source,
                                            &fields,
                                            goal,
                                            meter,
                                        )?;
                                        fields.pop();
                                    }
                                }
                            } else {
                                SourceWork::emit(
                                    &mut pending,
                                    output.source,
                                    &fields,
                                    goal,
                                    meter,
                                )?;
                            }
                            continue;
                        }
                    }
                    if let ValueSource::Outcome {
                        context,
                        block,
                        statement,
                        ..
                    } = source
                    {
                        if !fields.is_empty() {
                            let parent = self
                                .contexts
                                .get(context)
                                .ok_or_else(invalid)?;
                            let Some(Statement::Assign(
                                _,
                                Rvalue::Use(operand),
                            )) = program
                                .bodies
                                .get(parent.body)
                                .and_then(|body| body.blocks.get(block))
                                .and_then(|block| {
                                    block.statements.get(statement)
                                })
                            else {
                                return Err(invalid());
                            };
                            SourceWork::read(
                                &mut pending,
                                context,
                                (block, statement),
                                *operand,
                                Demand {
                                    fields: &fields,
                                    goal,
                                },
                                None,
                                meter,
                            )?;
                            continue;
                        }
                    }
                    if let ValueSource::Aggregate {
                        kind,
                        context,
                        block,
                        statement,
                    } = source
                    {
                        if !fields.is_empty() {
                            let parent = self
                                .contexts
                                .get(context)
                                .ok_or_else(invalid)?;
                            let Some(Statement::Assign(local, value)) = program
                                .bodies
                                .get(parent.body)
                                .and_then(|body| body.blocks.get(block))
                                .and_then(|block| {
                                    block.statements.get(statement)
                                })
                            else {
                                return Err(invalid());
                            };
                            if AggregateKind::of(value) != Some(kind) {
                                return Err(invalid());
                            }
                            SourceWork::read(
                                &mut pending,
                                context,
                                (block, statement + 1),
                                Operand::Local(*local),
                                Demand {
                                    fields: &fields,
                                    goal,
                                },
                                None,
                                meter,
                            )?;
                            continue;
                        }
                    }
                    if !fields.is_empty()
                        && matches!(
                            source,
                            ValueSource::View(_)
                                | ValueSource::Closure { .. }
                                | ValueSource::Dispatch { .. }
                        )
                    {
                        results[goal].complete = false;
                        continue;
                    }
                    if let ValueSource::Value(mut value) = source {
                        for field in fields.iter().rev() {
                            meter.work(1)?;
                            let next = match value {
                                Value::Record(record) => {
                                    record.fields.get(*field)
                                }
                                Value::Tuple(parts) | Value::Seq(parts) => {
                                    parts.get(*field)
                                }
                                Value::Packed(packed) => Some(packed.value()),
                                Value::Text(_) => {
                                    results[goal].complete = false;
                                    None
                                }
                                _ => None,
                            };
                            let Some(next) = next else {
                                results[goal].complete = false;
                                continue 'work;
                            };
                            value = next;
                        }
                        source = ValueSource::Value(value);
                    } else if !fields.is_empty() {
                        continue;
                    }
                    meter.work(
                        u64::try_from(results[goal].values.len())
                            .map_err(|_| meter.refuse(super::RunBound::Work))?,
                    )?;
                    if !results[goal].values.contains(&source) {
                        meter.edges(1)?;
                        results[goal].values.push(source);
                    }
                    continue;
                }
                SourceWork::FinishEntry {
                    goal,
                    sources,
                    context,
                    entry,
                    fields,
                } => {
                    if !results[sources].done || !results[sources].complete {
                        results[goal].complete = false;
                    }
                    for index in 0..results[sources].values.len() {
                        meter.work(1)?;
                        let source = results[sources].values[index];
                        if let Some(mut view) = self.view_state(
                            source,
                            program,
                            self.shapes,
                            meter,
                        )? {
                            self.append_guards(
                                &mut view,
                                GuardRoot::Entry { context, entry },
                                &[],
                                program,
                                meter,
                            )?;
                            let view = self.insert_view(view, meter)?;
                            SourceWork::emit(
                                &mut pending,
                                ValueSource::View(view),
                                &fields,
                                goal,
                                meter,
                            )?;
                        } else {
                            SourceWork::emit(
                                &mut pending,
                                source,
                                &fields,
                                goal,
                                meter,
                            )?;
                        }
                    }
                    continue;
                }
                SourceWork::FinishAdmission {
                    goal,
                    callee,
                    value,
                    part,
                    spot,
                } => {
                    // A complete callee without values is a callable a Host
                    // reply carries, gated when it arrives: nothing to admit.
                    if !results[callee].done || !results[callee].complete {
                        results[goal].complete = false;
                    }
                    for index in 0..results[callee].values.len() {
                        meter.work(1)?;
                        let source = results[callee].values[index];
                        SourceWork::reserve(value.fields.len(), meter)?;
                        meter.nodes(1)?;
                        pending.push(SourceWork::Admit(AdmissionUse {
                            goal,
                            original: source,
                            source,
                            spot,
                            path: Vec::new(),
                            value: value.clone(),
                            part,
                        }));
                    }
                    continue;
                }
                SourceWork::Admit(mut item) => {
                    let goal = item.goal;
                    let mut view = self.view_state(
                        item.source,
                        program,
                        self.shapes,
                        meter,
                    )?;
                    let binding = if let Some(view) = &view {
                        let body = self.view_body(view, program)?;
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
                                            (
                                                relative,
                                                binding.callee_capture,
                                                position,
                                            )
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
                        let parent = self.insert_view(
                            view.take().expect("binding has a callable view"),
                            meter,
                        )?;
                        meter.work(
                            u64::try_from(item.path.len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        if item.path.contains(&(parent, capture, position)) {
                            results[goal].complete = false;
                            continue;
                        }
                        meter.edges(1)?;
                        item.path.push((parent, capture, position));
                        item.source = ValueSource::View(parent);
                        item.spot = relative;
                        meter.nodes(2)?;
                        meter.edges(1)?;
                        let sources = results.len();
                        results.push(SourceResult {
                            values: Vec::new(),
                            complete: true,
                            done: false,
                        });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::FinishAdmitCapture {
                            value: item,
                            sources,
                        });
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done { goal: sources });
                        if !self.read_capture(
                            &mut pending,
                            ValueSource::View(parent),
                            capture,
                            Demand {
                                fields: &[],
                                goal: sources,
                            },
                            program,
                            meter,
                        )? {
                            results[sources].complete = false;
                        }
                        continue;
                    }
                    let plan = if let Some(view) = &view {
                        self.admission_jobs(view, item.spot, program, meter)?
                    } else {
                        None
                    };
                    let Some((entry, position, jobs)) = plan else {
                        if item.part == 0 {
                            SourceWork::emit(
                                &mut pending,
                                item.original,
                                &item.value.fields,
                                goal,
                                meter,
                            )?;
                        } else {
                            SourceWork::read(
                                &mut pending,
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
                        continue;
                    };
                    let view = view
                        .take()
                        .expect("guard jobs belong to a callable view");
                    let count = view.supplied;
                    meter.nodes(2)?;
                    meter.edges(1)?;
                    let receiver = results.len();
                    results.push(SourceResult {
                        values: Vec::new(),
                        complete: true,
                        done: false,
                    });
                    SourceWork::reserve(item.value.fields.len(), meter)?;
                    pending.push(SourceWork::FinishAdmitReceiver {
                        value: item,
                        jobs,
                        entry,
                        position,
                        receiver,
                    });
                    SourceWork::reserve(0, meter)?;
                    pending.push(SourceWork::Done { goal: receiver });
                    SourceWork::reserve(0, meter)?;
                    pending.push(SourceWork::Receiver {
                        view,
                        count,
                        goal: receiver,
                    });
                    continue;
                }
                SourceWork::FinishAdmitCapture { value, sources } => {
                    if !results[sources].done
                        || !results[sources].complete
                        || results[sources].values.is_empty()
                    {
                        results[value.goal].complete = false;
                    }
                    for source in &results[sources].values {
                        meter.work(1)?;
                        let mut child = value.copied(meter)?;
                        child.source = *source;
                        pending.push(SourceWork::Admit(child));
                    }
                    continue;
                }
                SourceWork::FinishAdmitJobs {
                    context,
                    goal,
                    argument,
                    source,
                    jobs,
                    part,
                    fields,
                } => {
                    if !results[argument].done || !results[argument].complete {
                        results[goal].complete = false;
                    }
                    meter.nodes(1)?;
                    meter.edges(results[argument].values.len())?;
                    let mut value = Some(ArgumentSource::Sources(
                        results[argument].values.clone(),
                    ));
                    let mut ready = true;
                    for job in jobs {
                        let (next, complete) = self.guard_argument(
                            &job, context, value, program, references, meter,
                        )?;
                        value = next;
                        ready &= complete;
                    }
                    if !ready {
                        results[goal].complete = false;
                    }
                    if part == 0 {
                        SourceWork::emit(
                            &mut pending,
                            source,
                            &fields,
                            goal,
                            meter,
                        )?;
                    } else if let Some(ArgumentSource::Sources(sources)) = value
                    {
                        for source in sources {
                            SourceWork::emit(
                                &mut pending,
                                source,
                                &fields,
                                goal,
                                meter,
                            )?;
                        }
                    } else {
                        results[goal].complete = false;
                    }
                    continue;
                }
                SourceWork::Read { value, goal } => (value, goal),
            };
            // Both active and finished reads already contribute to their goal.
            if !item.visit(goal, &mut visited, meter)? {
                continue;
            }
            let context =
                self.contexts.get(item.context).ok_or_else(invalid)?;
            let body = program.bodies.get(context.body).ok_or_else(invalid)?;
            let block = body.blocks.get(item.block).ok_or_else(invalid)?;
            if item.before > block.statements.len() {
                return Err(invalid());
            }
            match item.operand {
                Operand::Const(index) => SourceWork::emit(
                    &mut pending,
                    ValueSource::Value(
                        program.constants.get(index).ok_or_else(invalid)?,
                    ),
                    &item.fields,
                    goal,
                    meter,
                )?,
                Operand::Capture(index) => {
                    if let Some(origin) = context.origin {
                        if !self.read_capture(
                            &mut pending,
                            origin,
                            index,
                            Demand {
                                fields: &item.fields,
                                goal,
                            },
                            program,
                            meter,
                        )? {
                            results[goal].complete = false;
                        }
                    } else {
                        results[goal].complete = false;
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
                            &mut pending,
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
                        continue;
                    }
                    // An earlier read ran any unset initializer and stored its
                    // result, so this read returns that slot as the earlier
                    // reader saw it, without entering the initializer again.
                    if let Some(before) = read {
                        slot_paths.0 = true;
                        SourceWork::read(
                            &mut pending,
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
                        continue;
                    }
                    if item.block != 0 {
                        let mut found = false;
                        for predecessor in Predecessors::get(
                            self.predecessors.as_ref(),
                            program,
                            references,
                            context.body,
                            item.block,
                            meter,
                        )? {
                            let predecessor = predecessor?;
                            let prior = body
                                .blocks
                                .get(predecessor)
                                .ok_or_else(invalid)?;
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
                                        &mut switch_inputs,
                                        &mut results,
                                        meter,
                                    )?;
                                    SourceWork::reserve(
                                        item.fields.len(),
                                        meter,
                                    )?;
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
                                        pending.push(SourceWork::Done {
                                            goal: sources,
                                        });
                                        SourceWork::reserve(0, meter)?;
                                        pending.push(SourceWork::Read {
                                            value: query,
                                            goal: sources,
                                        });
                                    }
                                    continue;
                                }
                            }

                            if matches!(
                                prior.terminator,
                                Terminator::Call { .. }
                            ) {
                                let mut safe = false;
                                for (call, value) in
                                    self.calls.iter().enumerate()
                                {
                                    meter.work(1)?;
                                    if value.context == item.context
                                        && value.site
                                            == (context.body, predecessor)
                                    {
                                        safe = self.call_preserves_global(
                                            program, references, call, index,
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
                                    && !self.data_global(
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
                                        &mut pending,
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
                                if !self.data_global(
                                    program,
                                    index,
                                    &item.fields,
                                    meter,
                                )? {
                                    results[goal].complete = false;
                                    continue;
                                }
                                SourceWork::emit(
                                    &mut pending,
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
                                slot_paths.0 = true;
                                None
                            } else {
                                item.default
                            };
                            SourceWork::read(
                                &mut pending,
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
                        continue;
                    }
                    let value = self
                        .machine
                        .map(|machine| {
                            self.prepared.map_or_else(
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
                            &mut pending,
                            ValueSource::Value(value),
                            &item.fields,
                            goal,
                            meter,
                        )?;
                    } else if let Some(target) = {
                        if let Some(part) = item
                            .default
                            .and_then(|part| self.defaults.get(part))
                            .filter(|part| part.global == Some(index))
                        {
                            part.context
                        } else if let Some((target, meanings)) = self
                            .prepared
                            .zip(self.machine)
                            .map(|(prepared, machine)| {
                                prepared.global_context(machine, index, meter)
                            })
                            .transpose()?
                            .flatten()
                        {
                            meter.nodes(1)?;
                            Some(self.insert(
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
                            slot_paths.1 = true;
                            let owner = self
                                .defaults
                                .get_mut(part)
                                .ok_or_else(invalid)?;
                            if owner.global == Some(index)
                                && owner.context == Some(target)
                            {
                                owner.initializer_used = true;
                            }
                            let call = owner.call;
                            if self.contexts[self.calls[call].context]
                                .entered_by
                                .is_some()
                            {
                                self.enter(
                                    target,
                                    EnteredBy::Call(call),
                                    meter,
                                )?;
                            }
                        }
                        let mut found = false;
                        for &(body_index, returned) in references {
                            meter.work(1)?;
                            if body_index != self.contexts[target].body
                                || !self.contexts[target]
                                    .feasible
                                    .block(returned)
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
                                    &mut pending,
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
                        results[goal].complete &= found;
                    } else if let Some((main, stores)) =
                        self.stored_by_main(program, index, meter)?
                    {
                        // Main stores this global on every path to its
                        // return and nothing else writes it, so after main
                        // returned the slot holds what main stored.
                        // `early_stored_read` refuses a reader that may run
                        // before, unless the read is data-only: that holds
                        // no code whenever it runs, and a slot without an
                        // initializer body runs none when read.
                        if !self.data_global(
                            program,
                            index,
                            &item.fields,
                            meter,
                        )? {
                            meter.work(
                                u64::try_from(self.stored_reads.len())
                                    .map_err(|_| {
                                        meter.refuse(RunBound::Work)
                                    })?,
                            )?;
                            if !self.stored_reads.contains(&item.context) {
                                meter.edges(1)?;
                                self.stored_reads.push(item.context);
                            }
                        }
                        for (block, statement, value) in stores {
                            SourceWork::read(
                                &mut pending,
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
                        results[goal].complete = false;
                    }
                }
                Operand::Hidden(_) => results[goal].complete = false,
                Operand::Local(local) => {
                    if local >= body.locals.len() {
                        return Err(invalid());
                    }
                    let mut defined = false;
                    for index in (0..item.before).rev() {
                        meter.work(1)?;
                        match &block.statements[index] {
                            Statement::Assign(target, value)
                                if *target == local =>
                            {
                                defined = true;
                                match value {
                                    Rvalue::Use(operand) => {
                                        let site =
                                            (context.body, item.block, index);
                                        let copied = crate::vm::admission::outcome_passthrough(
                                            program, site, meter,
                                        )?.is_some();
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
                                                    &mut pending,
                                                    &mut outcome_inputs,
                                                    &mut results,
                                                    &item,
                                                    (index, *operand),
                                                    goal,
                                                    meter,
                                                )?;
                                                break;
                                            }
                                        }
                                        SourceWork::read(
                                            &mut pending,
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
                                            &mut pending,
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
                                            && AggregateKind::of(value)
                                                .is_some() =>
                                    {
                                        SourceWork::emit(
                                            &mut pending,
                                            ValueSource::Aggregate {
                                                kind: AggregateKind::of(value)
                                                    .expect(
                                                    "matched actual aggregate",
                                                ),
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
                                    | Rvalue::Construct {
                                        fields: parts, ..
                                    } => {
                                        if let Some(field) = item.fields.pop() {
                                            if let Some(operand) =
                                                parts.get(field)
                                            {
                                                SourceWork::read(
                                                    &mut pending,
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
                                            let length = crate::vm::admission::repeat_length(length, &context.meanings.0, meter)?;
                                            if length.is_none() {
                                                results[goal].complete = false;
                                            }
                                            if length.is_none_or(|length| {
                                                u64::try_from(field).is_ok_and(
                                                    |field| field < length,
                                                )
                                            }) {
                                                SourceWork::read(
                                                    &mut pending,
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
                                                &mut pending,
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
                                                &mut pending,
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
                                    Rvalue::Closure { .. }
                                        if item.fields.is_empty() =>
                                    {
                                        SourceWork::emit(
                                            &mut pending,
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
                                            pending.push(
                                                SourceWork::FinishAdmission {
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
                                                },
                                            );
                                            SourceWork::reserve(0, meter)?;
                                            pending.push(SourceWork::Done {
                                                goal: callee,
                                            });
                                            SourceWork::read(
                                                &mut pending,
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
                                                &mut pending,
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
                                let entry_value = tables
                                    .entries
                                    .get(*entry)
                                    .ok_or_else(invalid)?;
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
                                    SourceWork::reserve(
                                        item.fields.len(),
                                        meter,
                                    )?;
                                    pending.push(SourceWork::FinishEntry {
                                        goal,
                                        sources,
                                        context: item.context,
                                        entry: *entry,
                                        fields: core::mem::take(
                                            &mut item.fields,
                                        ),
                                    });
                                    SourceWork::reserve(0, meter)?;
                                    pending.push(SourceWork::Done {
                                        goal: sources,
                                    });
                                    SourceWork::read(
                                        &mut pending,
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
                            let prior = body
                                .blocks
                                .get(predecessor)
                                .ok_or_else(invalid)?;
                            if !context.feasible.edge(
                                predecessor,
                                item.block,
                                meter,
                            )? {
                                continue;
                            }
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
                                        &mut switch_inputs,
                                        &mut results,
                                        meter,
                                    )?;
                                    SourceWork::reserve(
                                        item.fields.len(),
                                        meter,
                                    )?;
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
                                        pending.push(SourceWork::Done {
                                            goal: sources,
                                        });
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
                                        || call.site
                                            != (context.body, predecessor)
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
                                        let mut primitive = self
                                            .projected_primitive(
                                                program,
                                                call.shape.result(),
                                                &item.fields,
                                                meter,
                                            )?;
                                        if !primitive {
                                            let local_type = crate::vm::admission::local_context(
                                                program,
                                                self.shapes,
                                                context.body,
                                                local,
                                                &context.meanings.0,
                                                meter,
                                            )?;
                                            primitive = self
                                                .projected_primitive(
                                                    program,
                                                    local_type
                                                        .0
                                                        .first()
                                                        .ok_or_else(invalid)?,
                                                    &item.fields,
                                                    meter,
                                                )?;
                                        }
                                        scalar = Some(primitive);
                                    }
                                    targets |=
                                        call.complete && scalar == Some(true);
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
                                            let mut found = self
                                                .projected_data_only(
                                                    program,
                                                    call.shape.result(),
                                                    &item.fields,
                                                    meter,
                                                )?;
                                            if !found {
                                                let local_type = crate::vm::admission::local_context(
                                                    program,
                                                    self.shapes,
                                                    context.body,
                                                    local,
                                                    &context.meanings.0,
                                                    meter,
                                                )?;
                                                found = self
                                                    .projected_data_only(
                                                        program,
                                                        local_type
                                                            .0
                                                            .first()
                                                            .ok_or_else(
                                                                invalid,
                                                            )?,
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
                                                found = Self::prelude_arguments(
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
                                                &mut pending,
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
                                        results[goal].complete &= self
                                            .emit_completed(
                                                *result,
                                                Demand {
                                                    fields: &item.fields,
                                                    goal,
                                                },
                                                &mut pending,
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
                                    &mut pending,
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
                            match context
                                .arguments
                                .get(local - 1)
                                .and_then(Option::as_ref)
                            {
                                Some(ArgumentSource::Operand(source)) => {
                                    SourceWork::read(
                                        &mut pending,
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
                                            &mut pending,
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
                                    if self.data_local(program, (context.body, local), &context.meanings.0, &item.fields, meter)? {
                                        SourceWork::emit(&mut pending, ValueSource::Data, &[], goal, meter)?;
                                    } else if !item.fields.is_empty()||!crate::vm::admission::primitive_local(program,self.shapes,context.body,local,&context.meanings.0,&self.prelude,meter)? {results[goal].complete=false;}
                                }
                            }
                        }
                    }
                }
            }
        }
        if !results[0].done {
            return Err(invalid());
        }
        if slot_paths.0 && slot_paths.1 {
            results[0].complete = false;
        }
        Ok(results.swap_remove(0))
    }
}

#[cfg(test)]
fn borrowed_values<'a>(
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
        prelude: crate::vm::admission::checked_prelude(
            &program.tables.borrow(),
            meter,
        )?,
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

#[cfg(test)]
#[expect(
    clippy::too_many_lines,
    reason = "scenario tests and fixture tables read as one script"
)]
mod tests;

#[cfg(test)]
mod feasibility_tests;
