//! Typed roots for the pure admission graph. Collecting roots is not admission.
use super::{Locator, RunBound, RunError, RunMeter};
use crate::{
    ir,
    value::{resource::Forest, Prelude, Value},
};
use alloc::{rc::Rc, vec::Vec};

/// An instantiated call site; requirements are compared only after graph closure.
pub(super) struct Call {
    pub(super) site: (usize, usize),
    pub(super) context: usize,
    pub(super) shape: Rc<crate::vm::admission::InvocationShape>,
    targets: Vec<usize>,
    results: Vec<CallResult>,
    pub(super) complete: bool,
}
#[derive(Clone, Copy, PartialEq)]
enum CallResult {
    Body(usize),
    View(usize),
    NativeOutput(usize),
    MappedOutput(usize),
    DefaultLeaf(DefaultSource),
    DefaultPart(usize),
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
impl<'a> InputRoots<'a> {
    pub(super) fn collect(
        value: &'a Value,
        expected: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
        meter: Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots =
            Self::typed(value, expected, tables, prelude, Rc::clone(&meter))?;
        crate::vm::admission::visit_values(
            value,
            Rc::clone(&meter),
            |value| {
                crate::vm::admission::value_references(
                    value,
                    tables,
                    Rc::clone(&meter),
                )?;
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
            },
        )?;
        Ok(roots)
    }
    fn typed(
        value: &'a Value,
        expected: &ir::Type,
        tables: &ir::Tables,
        prelude: &Prelude,
        meter: Rc<RunMeter>,
    ) -> Result<Self, RunError> {
        let mut roots = Self {
            callables: Vec::new(),
        };
        let matches = crate::vm::admission::visit_typed(
            value,
            expected,
            tables,
            prelude,
            Rc::clone(&meter),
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
    pub(super) fn closure_parts(
        &mut self,
        program: &crate::mir::Program,
        shapes: &[Option<Rc<crate::compile::admission::BodyShape>>],
        prelude: &Prelude,
        meter: Rc<RunMeter>,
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
                program,
                shapes,
                closure,
                expected,
                Rc::clone(&meter),
            )?;
            meter.nodes(2)?;
            let mut prototype =
                crate::vm::admission::Prototype::new(Rc::clone(&meter))?;
            let shape = shapes
                .get(closure.body)
                .and_then(Option::as_ref)
                .ok_or(RunError::InvalidInputReference {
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
                Rc::clone(&meter),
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
                        Rc::clone(&meter),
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
                                    Rc::clone(&meter),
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
                                        &meter,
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
                                    Rc::clone(&meter),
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

    pub(super) fn calls(
        &self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        meter: Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(program, shapes, references, machine, None, meter)
    }
    pub(super) fn calls_prepared(
        &self,
        prepared: &'a crate::vm::admission::PreparedProgram,
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        meter: Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        self.calls_using(
            prepared.program(),
            prepared.shapes(),
            references,
            machine,
            Some(prepared),
            meter,
        )
    }
    fn calls_using(
        &self,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
        references: &[(usize, usize)],
        machine: &'a crate::vm::Machine,
        prepared: Option<&'a crate::vm::admission::PreparedProgram>,
        meter: Rc<RunMeter>,
    ) -> Result<Trace<'a>, RunError> {
        meter.nodes(1)?;
        meter.edges(references.len())?;
        meter.work(
            u64::try_from(references.len())
                .map_err(|_| meter.refuse(super::RunBound::Work))?,
        )?;
        let mut references = references.to_vec();
        let mut trace = Trace {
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
            prelude: match prepared {
                Some(prepared) => prepared.retained_prelude(&meter)?,
                None => crate::vm::admission::checked_prelude(
                    &program.tables.borrow(),
                    &meter,
                )?,
            },
        };
        if let Some(prepared) = prepared {
            prepared.visit_entries(machine, &meter, |body, meanings| {
                meter.nodes(1)?;
                let context = trace.insert(
                    body,
                    Rc::new(meanings),
                    None,
                    Vec::new(),
                    &meter,
                )?;
                trace.enter(context, EnteredBy::Run, &meter)?;
                Ok(())
            })?;
        }
        trace.retain_roots(self, &meter)?;
        let mut progress = true;
        while progress {
            let previous = (
                trace.contexts.len(),
                trace.calls.len(),
                trace.views.len(),
                trace.guard_entries.len(),
                trace.outputs.len(),
                trace.mapped_facts(&meter)?,
                trace.default_facts(&meter)?,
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
                        crate::vm::admission::guard_test_contexts(
                            program,
                            shapes,
                            guard,
                            crate::vm::admission::TestReach::References,
                            Rc::clone(&meter),
                            |body, meanings, direct| {
                                let mut arguments = Vec::new();
                                if direct {
                                    if let Some(source) = trace.contexts[cursor]
                                        .arguments
                                        .get(guard.spot)
                                        .and_then(Option::as_ref)
                                    {
                                        let source = source.copied(&meter)?;
                                        meter.nodes(1)?;
                                        meter.edges(1)?;
                                        arguments.push(Some(source));
                                    }
                                }
                                meter.nodes(1)?;
                                trace.insert(
                                    body,
                                    Rc::new(meanings),
                                    None,
                                    arguments,
                                    &meter,
                                )?;
                                Ok(())
                            },
                        )?;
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
                        Rc::clone(&meter),
                    )?;
                    for site in discovered {
                        meter.work(
                            u64::try_from(references.len()).map_err(|_| {
                                meter.refuse(super::RunBound::Work)
                            })?,
                        )?;
                        if !references.contains(&site) {
                            meter.edges(1)?;
                            references.push(site);
                        }
                    }
                }
                let mut present = false;
                for &(current, block) in &references {
                    meter.work(1)?;
                    if current != body {
                        continue;
                    }
                    present = true;
                    let current = program
                        .bodies
                        .get(body)
                        .and_then(|body| body.blocks.get(block))
                        .ok_or(RunError::InvalidReference {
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
                            &meter,
                            |body, meanings| {
                                meter.nodes(1)?;
                                let target = trace.insert(
                                    body,
                                    Rc::new(meanings),
                                    None,
                                    Vec::new(),
                                    &meter,
                                )?;
                                if trace.contexts[cursor].entered_by.is_some() {
                                    progress |= trace.enter(
                                        target,
                                        EnteredBy::Global(cursor),
                                        &meter,
                                    )?;
                                }
                                Ok(())
                            },
                        )?;
                    }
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
                            Rc::clone(&meter),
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
                                Rc::clone(&meter),
                            )?;
                        let arguments = call_sources(
                            &mut trace,
                            program,
                            &references,
                            cursor,
                            (block, current.statements.len()),
                            args,
                            shape.parameters(),
                            0,
                            &meter,
                        )?;
                        meter.nodes(1)?;
                        let target = trace.insert(
                            target,
                            Rc::new(meanings),
                            None,
                            arguments,
                            &meter,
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
                                    OperandUse { default: None,
                                        context: cursor,
                                        block,
                                        before: current.statements.len(),
                                        operand: *operand,
                                        fields: Vec::new(),
                                    },
                                    &meter,
                                )?
                            } else {
                                let (sources, selected, ready) = trace
                                    .dispatch_sources(
                                        cursor,
                                        block,
                                        &shape,
                                        program,
                                        &references,
                                        &meter,
                                    )?;
                                fields = selected;
                                (sources, ready)
                            };
                        complete &= ready;
                        let supplied = call_sources(
                            &mut trace,
                            program,
                            &references,
                            cursor,
                            (block, current.statements.len()),
                            args,
                            shape.parameters(),
                            0,
                            &meter,
                        )?;
                        let (entered, results, ready) = trace.apply_sources(
                            program,
                            &references,
                            cursor,
                            &shape,
                            &supplied,
                            sources,
                            &meter,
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
                                    &shape,
                                    &supplied,
                                    fields,
                                    &meter,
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
                        complete &= trace.walk_modeled(
                            program,
                            &[label],
                            shape.parameters(),
                            &meter,
                        )?;
                    }
                    if matches!(callee, crate::mir::Callee::Derived {kind: ir::Derived::Default, ..}) {
                        let (root, ready, entered) = trace.default_root(program, &references, call, &meter)?;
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
                                    expected,
                                    Rc::clone(&meter),
                                )?,
                                CallableParts::Argument(OperandUse { default: None,
                                    context: cursor,
                                    block,
                                    before: current.statements.len(),
                                    operand: *operand,
                                    fields: Vec::new(),
                                }),
                                &meter,
                            )?;
                        }
                        complete &= trace.native_walk_modeled(
                            program,
                            *declaration,
                            shape.parameters(),
                            &meter,
                        )?;
                        if let Some(evidence) = crate::vm::admission::native_default_output(
                            program, (body, block), &shape, &trace.prelude, Rc::clone(&meter))? {
                            meter.edges(1)?;
                            completed.push(CallResult::DefaultLeaf(DefaultSource {call, part: None, evidence}));
                        }
                        if let Some(callback) =
                            crate::vm::admission::native_callback(
                                program,
                                *declaration,
                                Rc::clone(&meter),
                            )?
                        {
                            let (entered, results, ready) = trace
                                .native_callback_application(
                                    program,
                                    &references,
                                    call,
                                    cursor,
                                    (block, current.statements.len()),
                                    args,
                                    &shape,
                                    callback,
                                    &meter,
                                )?;
                            complete &= ready;
                            targets = entered;
                            completed = results;
                        }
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
                    progress |= trace.enter_call_targets(call, &meter)?;
                }
                if prepared.is_some() {
                    let complete = trace.retain_returned_functions(
                        program,
                        &references,
                        cursor,
                        &meter,
                    )?;
                    if trace.contexts[cursor].returned_complete != complete {
                        trace.contexts[cursor].returned_complete = complete;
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
            progress |= trace.enter_guard_targets(&meter)?;
            progress |= previous
                != (
                    trace.contexts.len(),
                    trace.calls.len(),
                    trace.views.len(),
                    trace.guard_entries.len(),
                    trace.outputs.len(),
                    trace.mapped_facts(&meter)?,
                trace.default_facts(&meter)?,
                );
        }
        Ok(trace)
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
    fn of(value: &crate::mir::Rvalue) -> Option<Self> {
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
}
impl PartialEq for ValueSource<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::View(a), Self::View(b))
            | (Self::NativeOutput(a), Self::NativeOutput(b))
            | (Self::MappedOutput(a), Self::MappedOutput(b)) => a == b,
            (Self::DefaultLeaf(a), Self::DefaultLeaf(b)) => a == b,
            (Self::DefaultPart(a), Self::DefaultPart(b)) => a == b,
            (
                Self::Dispatch {
                    context: a,
                    block: b,
                    member: c,
                    row: d,
                    body: e,
                },
                Self::Dispatch {
                    context: v,
                    block: w,
                    member: x,
                    row: y,
                    body: z,
                },
            ) => (a, b, c, d, e) == (v, w, x, y, z),
            (
                Self::Value(Value::Function(a)),
                Self::Value(Value::Function(b)),
            ) => Rc::ptr_eq(a, b),
            (Self::Value(a), Self::Value(b)) => core::ptr::eq(*a, *b),
            (
                Self::Closure {
                    context: a,
                    block: b,
                    statement: c,
                },
                Self::Closure {
                    context: x,
                    block: y,
                    statement: z,
                },
            ) => (a, b, c) == (x, y, z),
            (
                Self::Aggregate {
                    kind: a,
                    context: b,
                    block: c,
                    statement: d,
                },
                Self::Aggregate {
                    kind: w,
                    context: x,
                    block: y,
                    statement: z,
                },
            ) => (a, b, c, d) == (w, x, y, z),
            _ => false,
        }
    }
}
impl Eq for ValueSource<'_> {}

#[derive(Clone, PartialEq, Eq)]
struct OperandUse {
    default: Option<usize>,
    context: usize,
    block: usize,
    before: usize,
    operand: crate::mir::Operand,
    fields: Vec<usize>,
}
#[derive(PartialEq, Eq)]
enum ArgumentSource<'a> {
    Operand(OperandUse),
    Sources(Vec<ValueSource<'a>>),
}

impl ArgumentSource<'_> {
    fn same(
        a: &Option<Self>,
        b: &Option<Self>,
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
            Self::Sources(values) => Self::Sources(values.to_vec()),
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
    Exit {
        visit: usize,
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
struct AdmissionUse<'a> {
    goal: usize,
    original: ValueSource<'a>,
    source: ValueSource<'a>,
    spot: usize,
    path: Vec<(usize, usize, usize)>,
    value: OperandUse,
    part: usize,
}
impl<'a> AdmissionUse<'a> {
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
struct SourceResult<'a> {
    values: Vec<ValueSource<'a>>,
    complete: bool,
    done: bool,
}
impl<'a> SourceWork<'a> {
    fn reserve(fields: usize, meter: &Rc<RunMeter>) -> Result<(), RunError> {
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
    fn read(
        pending: &mut Vec<Self>,
        context: usize,
        block: usize,
        before: usize,
        operand: crate::mir::Operand,
        fields: &[usize],
        goal: usize,
        default: Option<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<(), RunError> {
        Self::reserve(fields.len(), meter)?;
        pending.push(Self::Read {
            value: OperandUse { default,
                context,
                block,
                before,
                operand,
                fields: fields.to_vec(),
            },
            goal,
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

fn primitive_type(ty: &ir::Type, prelude: &Prelude) -> bool {
    matches!(ty, ir::Type::Unit)
        || matches!(ty, ir::Type::Meaning {index, arguments} if arguments.is_empty()
            && [prelude.bool, prelude.integer, prelude.f32, prelude.f64, prelude.string].contains(&Some(*index)))
}

fn call_sources<'a>(
    trace: &mut Trace<'a>,
    program: &'a crate::mir::Program,
    references: &[(usize, usize)],
    context: usize,
    site: (usize, usize),
    args: &[crate::mir::Operand],
    types: &[ir::Type],
    filled: usize,
    meter: &Rc<RunMeter>,
) -> Result<Vec<Option<ArgumentSource<'a>>>, RunError> {
    if args.len() != types.len() {
        return Err(RunError::InvalidReference {
            at: Locator::default(),
        });
    }
    let prelude = Rc::clone(&trace.prelude);
    let count = filled
        .checked_add(args.len())
        .ok_or_else(|| meter.refuse(super::RunBound::Edges))?;
    meter.nodes(1)?;
    meter.edges(count)?;
    meter.work(
        u64::try_from(count)
            .map_err(|_| meter.refuse(super::RunBound::Work))?,
    )?;
    let mut result = Vec::new();
    result.resize_with(filled, || None);
    for (operand, ty) in args.iter().zip(types) {
        if primitive_type(ty, &prelude) {
            result.push(None);
        } else {
            let query = OperandUse { default: None,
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
                Self::Dispatched { view: a, entry: b },
                Self::Dispatched { view: x, entry: y },
            ) => (a, b) == (x, y),
            (Self::Retained(a), Self::Retained(b)) => core::ptr::eq(*a, *b),
            (
                Self::Entry {
                    context: a,
                    entry: b,
                },
                Self::Entry {
                    context: x,
                    entry: y,
                },
            ) => (a, b) == (x, y),
            (
                Self::Receiver {
                    context: a,
                    block: b,
                    statement: c,
                    entry: d,
                },
                Self::Receiver {
                    context: w,
                    block: x,
                    statement: y,
                    entry: z,
                },
            ) => (a, b, c, d) == (w, x, y, z),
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
impl<'a> CallableView<'a> {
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
    FilterSequence { input_extent: u64 },
    /// Sort returns a permutation: any position holds any original element.
    SortSequence { input_extent: u64 },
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

pub(super) struct Trace<'a> {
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
    prelude: Rc<Prelude>,
}
/// A witness of possible entry in this run. Retaining code creates no witness.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnteredBy {
    Run,
    Global(usize),
    Call(usize),
    Predicate(usize),
}
pub(super) struct Context<'a> {
    pub(super) entered_by: Option<EnteredBy>,
    pub(super) returned_complete: bool,
    pub(super) body: usize,
    pub(super) meanings: Rc<Forest>,
    origin: Option<ValueSource<'a>>,
    arguments: Vec<Option<ArgumentSource<'a>>>,
}
impl<'a> Trace<'a> {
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
        let invalid = || RunError::InvalidReference {at: Locator::default()};
        let site = self.calls.get(call).ok_or_else(invalid)?.site;
        let ty = schema.0.first().ok_or_else(invalid)?;
        let plan = crate::vm::admission::default_part_plan(program, self.shapes, site, ty,
            &self.prelude, Rc::clone(meter), self.prepared)?;
        let (kind, selected, intrinsic, mut parts) = match plan {
            Some(plan) => (plan.kind, plan.selected, plan.intrinsic, plan.parts),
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
                if crate::vm::admission::types_equal(&ancestor.schema.0[0], ty, meter)? {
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
            call, parent, schema: Rc::new(schema),
            kind: if cycle {Kind::Pending} else {kind},
            selected: selected.map(Rc::new), intrinsic,
            children: Vec::new(), context: None, function: None,
            declaration: None, invocation: None, global: None, initializer_used: false,
            values: Vec::new(), complete: false, source_complete: false,
        };
        if slot.is_some() {self.defaults[index] = owner;} else {self.defaults.push(owner);}
        if cycle {return Ok(index);}
        if matches!(kind, Kind::Written) {
            let selected = Rc::clone(self.defaults[index].selected.as_ref().ok_or_else(invalid)?);
            if let Some(target) = crate::vm::admission::default_target(program, self.shapes,
                &selected, &self.defaults[index].schema.0[0], Rc::clone(meter))? {
                match target {
                    DefaultTarget::Definition {body, meanings, invocation} => {
                        meter.nodes(2)?;
                        let context = self.insert(body, Rc::new(meanings),
                            Some(ValueSource::DefaultPart(index)), Vec::new(), meter)?;
                        self.defaults[index].context = Some(context);
                        self.defaults[index].invocation = Some(Rc::new(invocation));
                    }
                    DefaultTarget::Function {body, meanings, invocation} => {
                        meter.nodes(2)?;
                        self.defaults[index].function = Some((body, Rc::new(meanings)));
                        self.defaults[index].invocation = Some(Rc::new(invocation));
                    }
                    DefaultTarget::Declared {declaration, invocation} => {
                        meter.nodes(1)?;
                        self.defaults[index].declaration = Some(declaration);
                        self.defaults[index].invocation = Some(Rc::new(invocation));
                    }
                    DefaultTarget::Global {definition, context, invocation} => {
                        self.defaults[index].global = Some(definition);
                        self.defaults[index].invocation = Some(Rc::new(invocation));
                        if let Some((body, meanings)) = context {
                            meter.nodes(1)?;
                            let context = self.insert(body, Rc::new(meanings),
                                Some(ValueSource::DefaultPart(index)), Vec::new(), meter)?;
                            self.defaults[index].context = Some(context);
                        }
                    }
                }
            }
        }
        // Children are queued by the owner loop, rather than recursively built.
        // Move their Forest into a flat temporary owner until that loop consumes it.
        meter.nodes(parts.0.len().checked_mul(3).ok_or_else(|| meter.refuse(RunBound::Nodes))?)?;
        meter.edges(parts.0.len())?;
        for ty in parts.0.drain(..) {
            let child = self.defaults.len();
            self.defaults.push(DefaultPart {
                call, parent: Some(index), schema: Rc::new(Forest(alloc::vec![ty])),
                kind: Kind::Pending, selected: None, intrinsic: None,
                children: Vec::new(), context: None, function: None,
                declaration: None, invocation: None, global: None, initializer_used: false,
                values: Vec::new(), complete: false, source_complete: false,
            });
            self.defaults[index].children.push(child);
        }
        Ok(index)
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
            if part.call == call && part.parent.is_none() {root = Some(index); break;}
        }
        let root = if let Some(root) = root {root} else {
            let owner = &self.calls[call];
            let schema = crate::vm::admission::default_output_type(program, self.shapes,
                owner.site, &self.contexts[owner.context].meanings.0, &owner.shape,
                &self.prelude, Rc::clone(meter), self.prepared)?;
            let root = self.default_part(program, call, None, schema, None, meter)?;
            let mut cursor = root + 1;
            while cursor < self.defaults.len() {
                // Placeholder children keep occurrence identity while the same
                // flat builder processes arbitrary structural depth.
                let parent = self.defaults[cursor].parent;
                let schema = crate::vm::admission::copy_type(&self.defaults[cursor].schema.0[0], Rc::clone(meter))?;
                self.default_part(program, call, parent, schema, Some(cursor), meter)?;
                cursor += 1;
            }
            root
        };
        meter.nodes(1)?;
        let mut targets = Vec::new();
        for index in (root..self.defaults.len()).rev() {
            meter.work(1)?;
            if self.defaults[index].call != call {continue;}
            let mut ready = match self.defaults[index].kind {
                Kind::Pending => false,
                Kind::Leaf(_) => self.defaults[index].intrinsic.is_none() || self.prepared.is_some(),
                Kind::Written => self.defaults[index].function.is_some() || self.defaults[index].declaration.is_some(),
                _ => true,
            };
            let mut source_ready = ready;
            if let Some(definition) = self.defaults[index].global {
                let owner = &self.calls[call];
                let site = owner.site;
                let context = owner.context;
                let before = program.bodies[site.0].blocks[site.1].statements.len();
                self.defaults[index].initializer_used = false;
                let (values, complete) = self.sources(program, references, OperandUse {
                    default: Some(index), context, block: site.1, before,
                    operand: crate::mir::Operand::Global(definition), fields: Vec::new(),
                }, meter)?;
                for value in values {self.default_value(index, value, meter)?;}
                source_ready = complete;
                ready = complete || self.defaults[index].initializer_used;
                if let Some(context) = self.defaults[index].context {
                    // The actual unset initializer must enter; an initialized
                    // slot instead returns its stored value without applying it.
                    if self.defaults[index].values.iter().any(|source| matches!(source,
                        ValueSource::DefaultPart(part) if *part == index)) {ready = false;}
                    if self.defaults[index].initializer_used {
                        meter.edges(1)?;
                        targets.push(context);
                    }
                }
            } else if let Some(context) = self.defaults[index].context {
                meter.edges(1)?;
                targets.push(context);
                let (values, complete) = self.return_sources(program, references, context, meter)?;
                for value in values {self.default_value(index, value, meter)?;}
                source_ready = complete;
                ready = true;
            }
            if self.defaults[index].declaration.is_some() {source_ready = false;}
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

    fn default_value(&mut self, part: usize, source: ValueSource<'a>, meter: &Rc<RunMeter>) -> Result<(), RunError> {
        meter.work(u64::try_from(self.defaults[part].values.len()).map_err(|_| meter.refuse(RunBound::Work))?)?;
        if !self.defaults[part].values.contains(&source) {meter.edges(1)?; self.defaults[part].values.push(source);}
        Ok(())
    }

    fn default_facts(&self, meter: &RunMeter) -> Result<(usize, usize, usize, usize), RunError> {
        let mut values = 0usize;
        let mut ready = 0usize;
        let mut sources = 0usize;
        for part in &self.defaults {
            meter.work(1)?;
            values = values.checked_add(part.values.len()).ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            ready = ready.checked_add(usize::from(part.complete)).ok_or_else(|| meter.refuse(RunBound::Nodes))?;
            sources = sources.checked_add(usize::from(part.source_complete)).ok_or_else(|| meter.refuse(RunBound::Nodes))?;
        }
        Ok((self.defaults.len(), values, ready, sources))
    }

    #[cfg(test)]
    fn default_snapshot(&self, meter: &Rc<RunMeter>) -> Result<Vec<DefaultPart<'a>>, RunError> {
        meter.nodes(1)?;
        meter.edges(self.defaults.len())?;
        let mut parts = Vec::new();
        for part in &self.defaults {
            meter.nodes(3)?;
            meter.edges(part.children.len() + part.values.len())?;
            meter.work(u64::try_from(part.children.len() + part.values.len()).map_err(|_| meter.refuse(RunBound::Work))?)?;
            parts.push(DefaultPart {call: part.call, parent: part.parent, schema: Rc::clone(&part.schema),
                kind: part.kind, selected: part.selected.as_ref().map(Rc::clone), intrinsic: part.intrinsic,
                children: part.children.clone(), context: part.context,
                function: part.function.as_ref().map(|(body, meanings)| (*body, Rc::clone(meanings))),
                declaration: part.declaration, invocation: part.invocation.as_ref().map(Rc::clone),
                global: part.global, initializer_used: part.initializer_used, values: part.values.clone(), complete: part.complete, source_complete: part.source_complete});
        }
        Ok(parts)
    }
    pub(super) fn default_operations(&self) -> usize {self.defaults.len()}

    pub(super) fn default_operation(&self, index: usize, meter: &RunMeter)
        -> Result<Option<(usize, usize, &crate::vm::admission::InvocationShape)>, RunError> {
        meter.work(1)?;
        let Some(part) = self.defaults.get(index) else {return Ok(None);};
        Ok(part.intrinsic.or(part.declaration).map(|declaration| (part.call, declaration,
            part.invocation.as_deref().unwrap_or(self.calls[part.call].shape.as_ref()))))
    }

    fn default_leaf_schema(&self, source: DefaultSource, meter: &RunMeter) -> Result<(&ir::Type, bool), RunError> {
        meter.work(1)?;
        let invalid = || RunError::InvalidReference {at: Locator::default()};
        let call = self.calls.get(source.call).ok_or_else(invalid)?;
        if let Some(index) = source.part {
            let part = self.defaults.get(index).filter(|part| part.call == source.call).ok_or_else(invalid)?;
            Ok((&part.schema.0[0], part.complete && part.source_complete && call.complete))
        } else {Ok((call.shape.result(), call.complete))}
    }

    #[cfg(test)]
    pub(super) fn default_pre_reply_sources(&mut self, call: usize, program: &'a crate::mir::Program,
        references: &[(usize, usize)], meter: &Rc<RunMeter>) -> Result<(usize, bool, bool), RunError> {
        let mut root = None;
        for (index, part) in self.defaults.iter().enumerate() {
            meter.work(1)?;
            if part.call == call && part.parent.is_none() {root = Some(index); break;}
        }
        let source = ValueSource::DefaultPart(root.ok_or(RunError::InvalidReference {at: Locator::default()})?);
        let returned = self.source_work(program, references, SourceWork::Emit {source, fields: Vec::new(), goal: 0}, meter)?;
        let preflight = self.preflight_source(source, program, references, meter)?;
        Ok((returned.values.len(), returned.complete, preflight))
    }

    #[cfg(test)]
    pub(super) fn default_intrinsic(&self, index: usize, meter: &RunMeter) -> Result<Option<usize>, RunError> {
        let invalid = || RunError::InvalidReference {at: Locator::default()};
        let call = self.calls.get(index).ok_or_else(invalid)?;
        let mut selected = None;
        for result in &call.results {
            meter.work(1)?;
            if let CallResult::DefaultLeaf(source) = result {
                if source.call != index {return Err(invalid());}
                if let Some(declaration) = source.evidence.intrinsic {
                    if source.evidence.selected.is_none() {return Err(invalid());}
                    if selected.is_some_and(|prior| prior != declaration) {return Err(invalid());}
                    selected = Some(declaration);
                }
            }
        }
        for part in &self.defaults {
            meter.work(1)?;
            if part.call == index {
                if let Some(declaration) = part.intrinsic {
                    if selected.is_some_and(|prior| prior != declaration) {return Err(invalid());}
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
        let owner = self.contexts.get_mut(context).ok_or(
            RunError::InvalidReference {
                at: Locator::default(),
            },
        )?;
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
        let owner = self.calls.get(call).ok_or(RunError::InvalidReference {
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
        fields: &[usize],
        goal: usize,
        pending: &mut Vec<SourceWork<'a>>,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        meter.work(1)?;
        let target = match result {
            CallResult::View(index) => {
                SourceWork::emit(
                    pending,
                    ValueSource::View(index),
                    fields,
                    goal,
                    meter,
                )?;
                return Ok(true);
            }
            CallResult::NativeOutput(index) => {
                let output =
                    self.outputs.get(index).ok_or(RunError::InvalidReference {
                        at: Locator::default(),
                    })?;
                // The initial accumulator is the original value itself.
                let source = if output.kind == NativeOutputKind::FoldInitial {
                    output.source
                } else {
                    ValueSource::NativeOutput(index)
                };
                SourceWork::emit(pending, source, fields, goal, meter)?;
                return Ok(true);
            }
            CallResult::MappedOutput(index) => {
                SourceWork::emit(
                    pending,
                    ValueSource::MappedOutput(index),
                    fields,
                    goal,
                    meter,
                )?;
                return Ok(true);
            }
            CallResult::DefaultLeaf(source) => {
                SourceWork::emit(pending, ValueSource::DefaultLeaf(source), fields, goal, meter)?;
                return Ok(true);
            }
            CallResult::DefaultPart(part) => {
                SourceWork::emit(pending, ValueSource::DefaultPart(part), fields, goal, meter)?;
                return Ok(true);
            }
            CallResult::Body(target) => target,
        };
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let entered = self.contexts.get(target).ok_or_else(invalid)?;
        let mut found = false;
        for &(body, block) in references {
            meter.work(1)?;
            if body != entered.body {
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
                    block,
                    block_value.statements.len(),
                    crate::mir::Operand::Local(0),
                    fields,
                    goal, None,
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

    fn create_mapped_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        layout: MapLayout,
        invocation: &crate::vm::admission::InvocationShape,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {self.native_base(source, meter)?} else {source};
        let invalid = || RunError::InvalidInputReference {
            at: Locator::default(),
        };
        let owner = self.calls.get(call).ok_or_else(invalid)?;
        let input = owner.shape.parameters().get(1).ok_or_else(invalid)?;
        match source {
            ValueSource::Value(value) => {
                let mut roots = InputRoots::collect(
                    value,
                    input,
                    &program.tables.borrow(),
                    &self.prelude,
                    Rc::clone(meter),
                )?;
                roots.closure_parts(
                    program,
                    self.shapes,
                    &self.prelude,
                    Rc::clone(meter),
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
                    Rc::clone(meter),
                )?;
                if !ready {
                    return Ok(None);
                }
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, producer_ready) = self.default_leaf_schema(source, meter)?;
                if source.evidence.leaf != crate::vm::admission::DefaultLeaf::Sequence
                    || layout != MapLayout::Sequence(0)
                    || !crate::vm::admission::types_equal(producer_type, input, meter)? {
                    return Err(invalid());
                }
                if !producer_ready {return Ok(None);}
            }
            ValueSource::NativeOutput(index) => {
                let prior = self.outputs.get(index).ok_or_else(invalid)?;
                let Some(input_extent) = prior.kind.selection() else {return Ok(None);};
                let producer = self.calls.get(prior.call).ok_or_else(invalid)?;
                if layout != MapLayout::SequenceSelection(input_extent)
                    || !crate::vm::admission::types_equal(producer.shape.result(), input, meter)? {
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
            _ => return Ok(None),
        }
        if matches!(layout, MapLayout::SequenceSelection(_)) {
            meter.work(1)?;
            if !matches!(owner.shape.result(), ir::Type::Meaning {index, arguments}
                if [self.prelude.vec, self.prelude.deque].contains(&Some(*index)) && arguments.len() == 1) {
                return Err(invalid());
            }
        }
        let (record, length) = match layout {
            MapLayout::Sequence(length) | MapLayout::SequenceSelection(length) => (None, length),
            MapLayout::Record {
                meaning,
                constructor,
            } => (Some((meaning, constructor)), 1),
        };
        let fields = crate::vm::admission::mapped_output_fields(
            input,
            owner.shape.result(),
            invocation,
            record,
            length,
            &self.prelude,
            &program.tables.borrow(),
            Rc::clone(meter),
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
        let output = self.mapped_outputs.get_mut(output).ok_or(
            RunError::InvalidReference {
                at: Locator::default(),
            },
        )?;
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
            let output =
                self.outputs.get(index).ok_or(RunError::InvalidReference {
                    at: Locator::default(),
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
        } else {source};
        if let ValueSource::DefaultPart(index) = source {
            let part = self.defaults.get(index).ok_or(RunError::InvalidReference {at: Locator::default()})?;
            let leaf = match part.kind {
                crate::vm::admission::DefaultPartKind::Leaf(leaf) => Some(leaf),
                crate::vm::admission::DefaultPartKind::Array(0) => Some(crate::vm::admission::DefaultLeaf::Sequence),
                _ => None,
            };
            if let Some(leaf) = leaf {
                return Ok(ValueSource::DefaultLeaf(DefaultSource {call: part.call, part: Some(index),
                    evidence: crate::vm::admission::DefaultLeafEvidence {leaf,
                        selected: part.selected.as_ref().map(|selected| (selected.0, selected.1.row)), intrinsic: part.intrinsic}}));
            }
        }
        Ok(source)
    }

    /// Filter and Sort outputs hold only whole original input elements.
    fn insert_filtered_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        kind: NativeOutputKind,
        predicate: &crate::vm::admission::InvocationShape,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<Option<usize>, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {self.native_base(source, meter)?} else {source};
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
                    Rc::clone(meter),
                )?;
                roots.closure_parts(
                    program,
                    self.shapes,
                    &self.prelude,
                    Rc::clone(meter),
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
                    Rc::clone(meter),
                )?;
                if !ready {
                    return Ok(None);
                }
            }
            ValueSource::NativeOutput(index) => {
                let prior = self.outputs.get(index).ok_or_else(invalid)?;
                if prior.kind.selection() != Some(input_extent) {return Ok(None);}
                let producer = self.calls.get(prior.call).ok_or_else(invalid)?;
                if !crate::vm::admission::types_equal(producer.shape.result(), input, meter)? {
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
                let (producer_type, producer_ready) = self.default_leaf_schema(source, meter)?;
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
            _ => return Ok(None),
        }
        if crate::vm::admission::filtered_output_element(
            input,
            owner.shape.result(),
            predicate,
            kind.selector(),
            input_extent,
            &self.prelude,
            &program.tables.borrow(),
            Rc::clone(meter),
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

    fn insert_native_output(
        &mut self,
        call: usize,
        source: ValueSource<'a>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, RunError> {
        let source = if matches!(source, ValueSource::DefaultPart(_)) {self.native_base(source, meter)?} else {source};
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
            if prior.kind != NativeOutputKind::RecordPassthrough {return Err(invalid());}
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
        match source {
            ValueSource::Value(value) => {
                // Relation checking never substitutes for actual value domains.
                for expected in [input, current.shape.result()] {
                    let mut roots = InputRoots::collect(
                        value,
                        expected,
                        &program.tables.borrow(),
                        &self.prelude,
                        Rc::clone(meter),
                    )?;
                    roots.closure_parts(
                        program,
                        self.shapes,
                        &self.prelude,
                        Rc::clone(meter),
                    )?;
                }
                crate::vm::admission::native_record_output_value(
                    value,
                    input,
                    current.shape.result(),
                    &program.tables.borrow(),
                    Rc::clone(meter),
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
                        current.shape.result(),
                        Rc::clone(meter),
                    )?;
            }
            ValueSource::DefaultLeaf(source) => {
                let (producer_type, producer_ready) = self.default_leaf_schema(source, meter)?;
                if !crate::vm::admission::types_equal(producer_type, input, meter)? {
                    return Err(invalid());
                }
                crate::vm::admission::native_record_output_leaf(source.evidence.leaf, input,
                    current.shape.result(), &program.tables.borrow(), Rc::clone(meter))?;
            }
            _ => return Err(invalid()),
        }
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
        for root in &roots.callables {
            meter.work(1)?;
            let Value::Function(closure) = root.value else {
                unreachable!("collected callable")
            };
            let meanings =
                root.meanings.as_ref().ok_or(RunError::InvalidReference {
                    at: Locator {
                        body: Some(closure.body),
                        ..Locator::default()
                    },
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
            self.insert(
                closure.body,
                Rc::clone(meanings),
                origin,
                arguments,
                &meter,
            )?;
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
                .ok_or(RunError::InvalidReference {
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
            ValueSource::DefaultPart(index) => self.defaults.get(index).and_then(|part| part.function.as_ref()).map(|(body, _)| *body).ok_or(RunError::InvalidReference {at: Locator::default()}),
            ValueSource::Value(Value::Function(closure)) => Ok(closure.body),
            ValueSource::Dispatch { body, .. } => Ok(body),
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or(
                    RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?;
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
        fields: &[usize],
        goal: usize,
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
                    SourceWork::emit(pending, *value, fields, goal, meter)?;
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
                fields,
                goal,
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
                    block,
                    statement,
                    *captures.get(index).ok_or_else(invalid)?,
                    fields,
                    goal, None,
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
        &self,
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
                    .ok_or(RunError::InvalidReference {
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
        let predicate = self.guard_predicate(root, &[], &tables, meter)?;
        let witnesses = self.guard_witnesses(root, program, meter)?;
        crate::vm::admission::test_contexts(
            program,
            self.shapes,
            Self::guard_entry(root),
            predicate,
            &witnesses,
            crate::vm::admission::TestReach::References,
            Rc::clone(meter),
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
        let mut predicate = self.guard_predicate(root, path, &tables, meter)?;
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
                        .ok_or(RunError::InvalidReference {
                            at: Locator::default(),
                        })?
                        .copied(meter)?,
                ))
            }
            ValueSource::Value(Value::Function(closure)) => {
                let meanings = crate::vm::admission::closure_context(
                    program,
                    shapes,
                    closure,
                    None,
                    Rc::clone(meter),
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
                let part = self.defaults.get(index).ok_or(RunError::InvalidReference {at: Locator::default()})?;
                let Some((_, meanings)) = &part.function else {return Ok(None);};
                meter.edges(1)?;
                CallableView {source, meanings: Rc::clone(meanings), supplied: 0,
                    arguments: Vec::new(), guards: Vec::new(), captures: Vec::new()}
            }
            ValueSource::Closure {
                context,
                block,
                statement,
            } => {
                let creator = self.contexts.get(context).ok_or(
                    RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?;
                let (_, meanings) = crate::vm::admission::emitted_body_context(
                    program,
                    shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    None,
                    Rc::clone(meter),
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
    fn dispatch_view(
        &mut self,
        context: usize,
        block: usize,
        member: usize,
        row: usize,
        body: usize,
        meanings: Forest,
        receiver: Option<Vec<ValueSource<'a>>>,
        program: &'a crate::mir::Program,
        meter: &Rc<RunMeter>,
    ) -> Result<ValueSource<'a>, RunError> {
        meter.nodes(1)?;
        let raw = Rc::new(meanings);
        let entry = program
            .receiver_contexts
            .get(body)
            .and_then(Option::as_ref)
            .and_then(|context| context.input_contract);
        let projected = crate::vm::admission::protocol_body_context(
            program,
            body,
            &raw.0,
            Rc::clone(meter),
        )?;
        let source = ValueSource::Dispatch {
            context,
            block,
            member,
            row,
            body,
        };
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
    fn dispatch_sources(
        &mut self,
        context: usize,
        block: usize,
        shape: &crate::vm::admission::InvocationShape,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<ValueSource<'a>>, Vec<ValueSource<'a>>, bool), RunError> {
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
                    (body, block),
                    &meanings.0,
                    shape,
                    None,
                    None,
                    &self.prelude,
                    Rc::clone(meter),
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
                Rc::clone(meter),
            )?
            .is_none();
            let before = current.statements.len();
            for (operand, expected) in args.iter().zip(shape.parameters()) {
                meter.work(1)?;
                complete &= self.retain_callable_parts(
                    program,
                    references,
                    crate::vm::admission::copy_type(expected, Rc::clone(meter))?,
                    CallableParts::Argument(OperandUse { default: None,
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
            OperandUse { default: None,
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
                None
                | Some(ValueSource::Aggregate {
                    kind:
                        AggregateKind::Record
                        | AggregateKind::Tuple
                        | AggregateKind::Array
                        | AggregateKind::Repeat,
                    ..
                }) => None,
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
                                Rc::clone(meter),
                            )?))
                        }
                        _ => None,
                    };
                    let (inner, ready) = self.sources(
                        program,
                        references,
                        OperandUse { default: None,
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
                (body, block),
                &meanings.0,
                shape,
                value,
                opened.as_ref().map(|ty| &ty.0[0]),
                &self.prelude,
                Rc::clone(meter),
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
                    let parent = self.contexts.get(context).ok_or_else(invalid)?;
                    if !crate::vm::admission::constructed_receiver(
                        program,
                        self.shapes,
                        (parent.body, block, statement),
                        &parent.meanings.0,
                        target,
                        &types.0,
                        Rc::clone(meter),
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
                    complete &=
                        self.preflight_source(source, program, references, meter)?;
                }
                _ => (),
            }
            // A primitive receiver, possibly opened from a pack, has no
            // value source; it replaces the unopened supplied operand.
            let source = self.dispatch_view(
                context,
                block,
                member,
                row,
                target,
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
                    (body, block),
                    &meanings.0,
                    shape,
                    None,
                    None,
                    &self.prelude,
                    Rc::clone(meter),
                )?
            {
                let source = self.dispatch_view(
                    context, block, member, row, target, types, None, program,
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
            .ok_or(RunError::InvalidInputReference {
                at: Locator::default(),
            })?;
        match view.source {
            ValueSource::Value(value @ Value::Function(closure))
                if view.supplied == closure.filled.len() =>
            {
                let expected = crate::vm::admission::invocation_callable(
                    shape,
                    &program.tables.borrow(),
                    Rc::clone(meter),
                )?;
                let prelude = Rc::clone(&self.prelude);
                let mut admitted = InputRoots::typed(
                    value,
                    &expected.0[0],
                    &program.tables.borrow(),
                    &prelude,
                    Rc::clone(meter),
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
                    Rc::clone(meter),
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
                let creator = self.contexts.get(context).ok_or(
                    RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?;
                let (_, meanings) = crate::vm::admission::emitted_body_context(
                    program,
                    self.shapes,
                    (creator.body, block),
                    Some(statement),
                    &creator.meanings.0,
                    Some(shape),
                    Rc::clone(meter),
                )?;
                meter.nodes(1)?;
                view.meanings = Rc::new(meanings);
            }
            _ => (),
        }
        Ok(view)
    }
    fn guard_entry(root: GuardRoot<'a>) -> usize {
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
    ) -> Result<Rc<[(usize, Rc<crate::value::Meaning>)]>, RunError> {
        match root {
            GuardRoot::Retained(guard) => {
                meter.work(1)?;
                Ok(Rc::clone(&guard.witnesses))
            }
            GuardRoot::Dispatched { view, entry } => {
                let view =
                    self.views.get(view).ok_or(RunError::InvalidReference {
                        at: Locator::default(),
                    })?;
                let body = self.view_body(view, program)?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or(RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                crate::vm::admission::entry_witnesses(
                    program,
                    body,
                    &view.meanings.0,
                    predicate,
                    Rc::clone(meter),
                )
            }
            GuardRoot::Entry { context, entry } => {
                let context = self.contexts.get(context).ok_or(
                    RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or(RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                crate::vm::admission::entry_witnesses(
                    program,
                    context.body,
                    &context.meanings.0,
                    predicate,
                    Rc::clone(meter),
                )
            }
            GuardRoot::Receiver {
                context,
                block,
                statement,
                entry,
            } => {
                let creator = self.contexts.get(context).ok_or(
                    RunError::InvalidReference {
                        at: Locator::default(),
                    },
                )?;
                let (body, meanings) =
                    crate::vm::admission::emitted_body_context(
                        program,
                        self.shapes,
                        (creator.body, block),
                        Some(statement),
                        &creator.meanings.0,
                        None,
                        Rc::clone(meter),
                    )?;
                let tables = program.tables.borrow();
                let predicate = &tables
                    .entries
                    .get(entry)
                    .ok_or(RunError::InvalidReference {
                        at: Locator::default(),
                    })?
                    .predicate;
                crate::vm::admission::entry_witnesses(
                    program,
                    body,
                    &meanings.0,
                    predicate,
                    Rc::clone(meter),
                )
            }
        }
    }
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
            self.guard_predicate(job.root, &job.path, &tables, meter)?;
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
                            let prototype = if !complete {
                                let body = self.view_body(&inner, program)?;
                                meter.nodes(1)?;
                                meter.edges(inner.arguments.len())?;
                                let mut arguments = Vec::new();
                                for source in &inner.arguments {
                                    arguments.push(
                                        source
                                            .as_ref()
                                            .map(|source| source.copied(meter))
                                            .transpose()?,
                                    );
                                }
                                Some((
                                    body,
                                    Rc::clone(&inner.meanings),
                                    arguments,
                                ))
                            } else {
                                None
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
                entry,
                predicate,
                &witnesses,
                crate::vm::admission::TestReach::Value,
                Rc::clone(meter),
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
            .ok_or(RunError::InvalidReference {
                at: Locator::default(),
            })?
            .copied(meter)?;
        Ok(Some(true))
    }
    /// Open a resolved receiver as the VM's `admit_receiver_only` does. For a
    /// full comparison pair, keep only the paired operand sources that enter
    /// this row, each opened against its receiver; `Some(false)` when none do.
    fn open_resolved_receiver(
        &mut self,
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
            Rc::clone(meter),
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
                    if !self.constructed_fits(source, body, view, program, meter)? {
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
                Rc::clone(meter),
            )?
            else {
                return Ok(Some(false));
            };
            for (index, value) in opened {
                let target = view.arguments.get_mut(index).ok_or_else(invalid)?;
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
                    if self.constructed_fits(&other, body, view, program, meter)? {
                        kept.push(other);
                    }
                }
                (Some(value), ValueSource::Value(other)) => {
                    if let Some(opened) = crate::vm::admission::receiver_openings(
                        program,
                        body,
                        &view.meanings.0,
                        &[value, other],
                        Rc::clone(meter),
                    )? {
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
                    if let Some(opened) = crate::vm::admission::constructed_pair(
                        program,
                        body,
                        &view.meanings.0,
                        other,
                        Rc::clone(meter),
                    )? {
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
            view.arguments[0] = Some(ArgumentSource::Sources(alloc::vec![
                ValueSource::Value(opened)
            ]));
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
        let parent = self.contexts.get(context).ok_or(RunError::InvalidReference {
            at: Locator::default(),
        })?;
        crate::vm::admission::constructed_receiver(
            program,
            self.shapes,
            (parent.body, block, statement),
            &parent.meanings.0,
            body,
            &view.meanings.0,
            Rc::clone(meter),
        )
    }
    fn guard_arguments(
        &mut self,
        view: &mut CallableView<'a>,
        context: usize,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        input: Option<usize>,
        old: usize,
        new: usize,
        partial: bool,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let mut ready = true;
        for index in 0..view.guards.len() {
            let job = &view.guards[index];
            let entry = Self::guard_entry(job.root);
            let selected = if partial {
                input == Some(entry) && old <= job.spot && job.spot < new
            } else {
                job.spot < new && (input != Some(entry) || job.spot >= old)
            };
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
                if !ArgumentSource::same(a, b, meter)? {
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
    ) -> Result<usize, super::RunBound> {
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
                let same = ArgumentSource::same(a, b, meter)?;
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
        self.contexts.push(Context {
            entered_by: None,
            returned_complete: false,
            body,
            meanings,
            origin,
            arguments,
        });
        Ok(self.contexts.len() - 1)
    }

    /// A selected field row's value: the field itself for a receiver-only
    /// call, otherwise the field applied to the arguments after the receiver.
    fn field_results(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        shape: &Rc<crate::vm::admission::InvocationShape>,
        supplied: &[Option<ArgumentSource<'a>>],
        fields: Vec<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        if shape.parameters().len() > 1 {
            meter.nodes(1)?;
            let rest = Rc::new(crate::vm::admission::remaining_invocation(
                shape,
                1,
                &program.tables.borrow(),
                Rc::clone(meter),
            )?);
            return self.apply_sources(
                program,
                references,
                context,
                &rest,
                supplied.get(1..).unwrap_or(&[]),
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
    fn apply_sources(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        shape: &Rc<crate::vm::admission::InvocationShape>,
        supplied_arguments: &[Option<ArgumentSource<'a>>],
        sources: Vec<ValueSource<'a>>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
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
                Rc::clone(&shape)
            } else {
                meter.nodes(1)?;
                Rc::new(crate::vm::admission::remaining_invocation(
                    &shape,
                    applied,
                    &program.tables.borrow(),
                    Rc::clone(meter),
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
                .ok_or(RunError::InvalidInputReference {
                    at: Locator::default(),
                })?;
            let target = self.view_body(&view, program)?;
            let arity = program.bodies[target].arity;
            let remaining = arity.checked_sub(view.supplied).ok_or(
                RunError::InvalidInputReference {
                    at: Locator::default(),
                },
            )?;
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
                Rc::clone(meter),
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
            if !self.guard_arguments(
                &mut view, context, program, references, input, old, supplied,
                partial, meter,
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
                    && self.open_resolved_receiver(&mut opened, 1, program, meter)?
                        != Some(true)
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
                    .ok_or(RunError::InvalidReference {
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
                            .ok_or(RunError::InvalidInputReference {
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

    fn native_callback_application(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        context: usize,
        site: (usize, usize),
        args: &[crate::mir::Operand],
        shape: &Rc<crate::vm::admission::InvocationShape>,
        callback: crate::vm::admission::NativeCallback,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, Vec<CallResult>, bool), RunError> {
        use crate::{
            mir::{Rvalue, Statement},
            vm::admission::NativeCallback,
        };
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
        let query = |operand| OperandUse { default: None,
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
            program,
            shape,
            callback,
            Rc::clone(meter),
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
                            if sequence =>
                        {
                            ()
                        }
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
                                Some(ArgumentSource::Operand(OperandUse { default: None,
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
                        MapLayout::Sequence(count) | MapLayout::SequenceSelection(count) if sequence => count,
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
                    let (producer_type, producer_ready) = self.default_leaf_schema(source, meter)?;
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
                    let Some(input_extent) = prior.kind.selection() else {return Err(invalid());};
                    let producer = self.calls.get(prior.call).ok_or_else(invalid)?;
                    if !sequence {
                        ready = false;
                        continue;
                    }
                    if !crate::vm::admission::types_equal(producer.shape.result(),
                        shape.parameters().get(input).ok_or_else(invalid)?, meter)? {return Err(invalid());}
                    ready &= producer.complete;
                    let output = if callback == NativeCallback::Map {
                        let output = self.create_mapped_output(call, original,
                            MapLayout::SequenceSelection(input_extent), &invocation, program, meter)?;
                        if let Some(output) = output {
                            meter.edges(1)?;
                            mapped.push(output);
                        } else {ready = false;}
                        output
                    } else {
                        if selects {
                            if let Some(output) = self.insert_filtered_output(call, original,
                                selection(input_extent), &invocation, program, meter)? {
                                meter.edges(1)?;
                                filtered.push(output);
                            } else {ready = false;}
                        }
                        None
                    };
                    if input_extent == 0 {continue;}
                    if primitive {
                        meter.edges(1)?;
                        inputs.push((output.map(|output| (output, None)), None));
                    } else {
                        for index in 0..input_extent {
                            meter.work(1)?;
                            let position = usize::try_from(index).map_err(|_| meter.refuse(RunBound::Work))?;
                            meter.nodes(1)?;
                            meter.edges(1)?;
                            let projected = self.source_work(program, references, SourceWork::Emit {
                                source: original, fields: alloc::vec![position], goal: 0,
                            }, meter)?;
                            ready &= projected.complete;
                            if projected.values.is_empty() {ready = false; continue;}
                            meter.edges(1)?;
                            inputs.push((output.map(|output| (output, Some(position))),
                                Some(ArgumentSource::Sources(projected.values))));
                        }
                    }
                }
                ValueSource::DefaultPart(_) => ready = false,
                _ => (),
            }
        }
        meter.nodes(2)?;
        let mut targets = Vec::new();
        let mut completed = Vec::new();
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
            let Some(crate::mir::Terminator::Call { dest, target, .. }) = program
                .bodies
                .get(owner.body)
                .and_then(|body| body.blocks.get(site.0))
                .map(|block| &block.terminator)
            else {
                return Err(invalid());
            };
            // A primitive scalar accumulator carries no callable
            // provenance, so its place needs no source.
            let scalar = primitive_type(
                invocation.parameters().first().ok_or_else(invalid)?,
                &self.prelude,
            );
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
        let compares = filtered.is_empty()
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
                &invocation,
                &supplied,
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
                program, references, &invocation, keys, meter,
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
    fn sort_comparisons(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        invocation: &crate::vm::admission::InvocationShape,
        keys: Vec<CallResult>,
        meter: &Rc<RunMeter>,
    ) -> Result<(Vec<usize>, bool), RunError> {
        use crate::vm::admission::WalkedComparison;
        let mut complete = true;
        let mut sources = Vec::new();
        for key in keys {
            meter.work(1)?;
            match key {
                CallResult::Body(target) => {
                    let (returned, ready) =
                        self.return_sources(program, references, target, meter)?;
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
                Rc::clone(meter),
            )? {
                WalkedComparison::Structural => structural = true,
                WalkedComparison::Unmodeled => complete = false,
                WalkedComparison::Definition(body, meanings, spot) => {
                    complete &= self.enter_comparison(
                        receiver, &sources, body, Rc::new(meanings), spot,
                        &mut targets, meter,
                    )?;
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
            Rc::clone(meter),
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
                let projected = self.source_work(program, references,
                    SourceWork::Emit {source: *source, fields: row.fields.clone(), goal: 0}, meter)?;
                complete &= projected.complete && !projected.values.is_empty();
                for value in projected.values {
                    meter.work(u64::try_from(fields.len()).map_err(|_| meter.refuse(RunBound::Work))?)?;
                    if !fields.contains(&value) {
                        meter.edges(1)?;
                        fields.push(value);
                    }
                }
            }
            for receiver in fields.clone() {
                meter.work(1)?;
                complete &= self.enter_comparison(
                    receiver, &fields, row.body, Rc::clone(&meanings), row.spot,
                    &mut targets, meter,
                )?;
            }
        }
        Ok((targets, complete))
    }

    /// Enter a written `cmp` row's body for one receiver, paired with every
    /// operand of the same position. False when the pair is unmodeled.
    fn enter_comparison(
        &mut self,
        receiver: ValueSource<'a>,
        operands: &[ValueSource<'a>],
        body: usize,
        meanings: Rc<Forest>,
        spot: usize,
        targets: &mut Vec<usize>,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        // The keys share the concrete key type, so every operand fits the
        // receiver's row as its paired operand unless it arrives packed.
        if operands.iter().any(|source| {
            matches!(source, ValueSource::Value(Value::Packed(_)))
        }) {
            return Ok(false);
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
        targets.push(target);
        Ok(true)
    }

    fn retain_returned_functions(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        context: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let owner =
            self.contexts
                .get(context)
                .ok_or(RunError::InvalidReference {
                    at: Locator::default(),
                })?;
        let ty = crate::vm::admission::local_context(
            program,
            self.shapes,
            owner.body,
            0,
            &owner.meanings.0,
            Rc::clone(meter),
        )?;
        self.retain_callable_parts(
            program,
            references,
            ty,
            CallableParts::Return(context),
            meter,
        )
    }

    fn retain_callable_parts(
        &mut self,
        program: &'a crate::mir::Program,
        references: &[(usize, usize)],
        ty: Forest,
        root: CallableParts,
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
                            crate::vm::admission::copy_type(
                                ty,
                                Rc::clone(meter),
                            )?,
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
                                fields: fields.to_vec(),
                                goal: 0,
                            },
                            meter,
                        )?;
                        (result.values, result.complete)
                    } else {
                        match &root {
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
                                    OperandUse { default: None,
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
                            crate::vm::admission::copy_type(
                                expected,
                                Rc::clone(meter),
                            )?,
                        ));
                        if let ValueSource::DefaultPart(index) = source {
                            let part = self.defaults.get(index).ok_or(RunError::InvalidReference {at: Locator::default()})?;
                            if !crate::vm::admission::types_equal(&part.schema.0[0], expected, meter)? {
                                return Err(RunError::InvalidInputReference {at: Locator::default()});
                            }
                            complete &= part.complete && part.source_complete && self.calls[part.call].complete;
                            for child in part.children.iter().filter(|_| !matches!(part.kind, crate::vm::admission::DefaultPartKind::Array(0))) {
                                meter.nodes(1)?;
                                pending.push((crate::vm::admission::copy_type(&self.defaults[*child].schema.0[0], Rc::clone(meter))?,
                                    Vec::new(), Some(ValueSource::DefaultPart(*child))));
                            }
                            for value in &part.values {
                                meter.nodes(1)?;
                                pending.push((crate::vm::admission::copy_type(expected, Rc::clone(meter))?, Vec::new(), Some(*value)));
                            }
                            if part.function.is_none() {continue;}
                        }
                        if let ValueSource::DefaultLeaf(source) = source {
                            let (producer_type, ready) = self.default_leaf_schema(source, meter)?;
                            if !crate::vm::admission::types_equal(producer_type, expected, meter)? {
                                return Err(RunError::InvalidInputReference {at: Locator::default()});
                            }
                            complete &= ready;
                            continue;
                        }
                        if let ValueSource::MappedOutput(index) = source {
                            let output = self.mapped_outputs.get(index).ok_or(
                                RunError::InvalidReference {
                                    at: Locator::default(),
                                },
                            )?;
                            let owner = self.calls.get(output.call).ok_or(
                                RunError::InvalidReference {
                                    at: Locator::default(),
                                },
                            )?;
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
                                    Rc::clone(meter),
                                )?;
                            let (record, length) = match output.layout {
                                MapLayout::Sequence(length) | MapLayout::SequenceSelection(length) => (None, length),
                                MapLayout::Record {
                                    meaning,
                                    constructor,
                                } => (Some((meaning, constructor)), 1),
                            };
                            let fields =
                                crate::vm::admission::mapped_output_fields(
                                    owner.shape.parameters().get(1).ok_or(
                                        RunError::InvalidReference {
                                            at: Locator::default(),
                                        },
                                    )?,
                                    expected,
                                    &invocation,
                                    record,
                                    length,
                                    &self.prelude,
                                    &program.tables.borrow(),
                                    Rc::clone(meter),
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
                                        Rc::clone(meter),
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
                            let output = *self.outputs.get(index).ok_or(
                                RunError::InvalidReference {
                                    at: Locator::default(),
                                },
                            )?;
                            let owner = self.calls.get(output.call).ok_or(
                                RunError::InvalidReference {
                                    at: Locator::default(),
                                },
                            )?;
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
                            if let Some(input_extent) = output.kind.selection() {
                                let selector = output.kind.selector();
                                let owner = self.calls.get(output.call).ok_or(RunError::InvalidReference {at: Locator::default()})?;
                                let invocation = crate::vm::admission::native_callback_shape(program, &owner.shape,
                                    selector, Rc::clone(meter))?;
                                let fields = crate::vm::admission::filtered_output_element(
                                    owner.shape.parameters().get(collection_parameter(selector)).ok_or(RunError::InvalidReference {at: Locator::default()})?,
                                    expected, &invocation, selector, input_extent, &self.prelude, &program.tables.borrow(), Rc::clone(meter))?;
                                let Some(fields) = fields else {complete = false; continue;};
                                if input_extent != 0 {
                                    meter.nodes(1)?;
                                    meter.edges(2)?;
                                    pending.push((fields, alloc::vec![0], Some(source)));
                                }
                                continue;
                            }
                        }
                        let source =
                            native.map_or(source, |output| output.source);
                        if let (Some(native), ValueSource::DefaultLeaf(source)) = (native, source) {
                            let (producer_type, producer_ready) = self.default_leaf_schema(source, meter)?;
                            let first = self.calls.get(native.origin).ok_or(RunError::InvalidReference {at: Locator::default()})?;
                            let input = first.shape.parameters().get(1).ok_or(RunError::InvalidReference {at: Locator::default()})?;
                            if !crate::vm::admission::types_equal(producer_type, input, meter)? {
                                return Err(RunError::InvalidInputReference {at: Locator::default()});
                            }
                            complete &= producer_ready;
                            crate::vm::admission::native_record_output_leaf(source.evidence.leaf,
                                input, expected, &program.tables.borrow(), Rc::clone(meter))?;
                            continue;
                        }
                        if matches!(expected, ir::Type::Function { .. }) {
                            let shape =
                                crate::vm::admission::callable_expectation(
                                    expected,
                                    Rc::clone(meter),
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
                            let parent = self.contexts.get(creator).ok_or(
                                RunError::InvalidReference {
                                    at: Locator::default(),
                                },
                            )?;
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
                                        .ok_or(RunError::InvalidReference {
                                            at: Locator::default(),
                                        })?;
                                    let (fields, operands) = crate::vm::admission::native_record_output_fields(
                                    program, self.shapes, (parent.body, block, statement),
                                    &parent.meanings.0, input, expected, Rc::clone(meter))?;
                                    (fields, operands, true, false)
                                } else {
                                    crate::vm::admission::aggregate_schema(
                                        program,
                                        self.shapes,
                                        (parent.body, block, statement),
                                        &parent.meanings.0,
                                        expected,
                                        &self.prelude,
                                        Rc::clone(meter),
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
                                    OperandUse { default: None,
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
                                            &ty.0[0],
                                            Rc::clone(meter),
                                        )?,
                                        Vec::new(),
                                        Some(member),
                                    ));
                                }
                            }
                        } else if let ValueSource::Value(value) = source {
                            let mut roots = InputRoots::collect(
                                value,
                                expected,
                                &program.tables.borrow(),
                                &self.prelude,
                                Rc::clone(meter),
                            )?;
                            roots.closure_parts(
                                program,
                                self.shapes,
                                &self.prelude,
                                Rc::clone(meter),
                            )?;
                            self.retain_roots(&roots, meter)?;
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
                    Rc::clone(meter),
                )?;
                crate::vm::admission::types_equal(source, &target.0[0], meter)
                    .map_err(Into::into)
            }
            ValueSource::Value(Value::Packed(inner)) => {
                crate::vm::admission::packed_source_link(
                    program,
                    source,
                    inner,
                    Rc::clone(meter),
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
            .ok_or(RunError::InvalidReference {
                at: Locator::default(),
            })?
            .body;
        meter.nodes(1)?;
        let mut values = Vec::new();
        let mut complete = true;
        let mut found = false;
        for &(current, block) in references {
            meter.work(1)?;
            if current != body {
                continue;
            }
            let current = program
                .bodies
                .get(body)
                .and_then(|body| body.blocks.get(block))
                .ok_or(RunError::InvalidReference {
                    at: Locator::default(),
                })?;
            if !matches!(current.terminator, crate::mir::Terminator::Return) {
                continue;
            }
            found = true;
            let (sources, ready) = self.sources(
                program,
                references,
                OperandUse { default: None,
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
    fn call_preserves_global(
        &self,
        program: &crate::mir::Program,
        references: &[(usize, usize)],
        call: usize,
        definition: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        use crate::mir::{Callee, Rvalue, Statement, Terminator};
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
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
                    use crate::vm::admission::NativeCallback;
                    let callback = crate::vm::admission::native_callback(program,
                        *declaration, Rc::clone(meter))?;
                    let closed = match callback {
                        Some(NativeCallback::Map | NativeCallback::Then
                            | NativeCallback::Filter | NativeCallback::Fold) => true,
                        // Primitive keys compare structurally; other keys
                        // may enter `cmp` members this graph does not select.
                        Some(NativeCallback::Sort) => primitive_type(
                            crate::vm::admission::native_callback_shape(program,
                                &call.shape, NativeCallback::Sort, Rc::clone(meter))?.result(),
                            &self.prelude),
                        None => false,
                    };
                    if call.complete && closed {
                        // These operations write no globals themselves. Their
                        // actual callback and guard/initializer effects remain
                        // in the same selected-target worklist below.
                        for &target in &call.targets {push(&mut queue, target, meter)?;}
                        continue;
                    }
                    // `len` of a sequence or text reads its extent and runs no code.
                    if call.complete && callback.is_none()
                        && crate::vm::admission::native_len(program, *declaration, Rc::clone(meter))?
                        && call.shape.parameters().first().is_some_and(|ty| matches!(ty, ir::Type::Array {..})
                            || matches!(ty, ir::Type::Meaning {index, ..}
                                if [self.prelude.vec, self.prelude.string].contains(&Some(*index)))) {
                        continue;
                    }
                }
                if matches!(callee, Callee::Derived {kind: ir::Derived::Default, ..} | Callee::Native(_)) && call.complete {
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
                            let part = self.defaults.get(*part).ok_or_else(invalid)?;
                            composite |= part.call == index && part.complete;
                        }
                    }
                    if closed || composite {
                        for &target in &call.targets {push(&mut queue, target, meter)?;}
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

    /// Whether a native that may hand its operands to a member (the walks of
    /// `eq`, `cmp` and `show`, `len` off a sequence or text, `sum`'s `add`
    /// and `zero`, `count`'s `eq`) can reach no written row the graph does
    /// not enter: no position of an operand type selects a written row of
    /// those members. Any other native touches no member.
    fn native_walk_modeled(
        &self,
        program: &crate::mir::Program,
        declaration: usize,
        parameters: &[ir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let labels: &[&str] = {
            let tables = program.tables.borrow();
            let native =
                tables.declarations.get(declaration).ok_or_else(invalid)?;
            if Some(native.namespace) != tables.prelude_namespace {
                return Ok(true);
            }
            match native.label.as_str() {
                "eq" | "count" => &["eq"],
                "cmp" => &["cmp"],
                "show" => &["show"],
                // A sequence or text extent is read without a member.
                "len" if parameters.first().is_some_and(|ty| matches!(ty, ir::Type::Array { .. })
                    || matches!(ty, ir::Type::Meaning { index, .. }
                        if [self.prelude.vec, self.prelude.string].contains(&Some(*index)))) => return Ok(true),
                "len" => &["len"],
                "sum" => &["add", "zero"],
                _ => return Ok(true),
            }
        };
        self.walk_modeled(program, labels, parameters, meter)
    }

    /// Whether a structural walk over values of the `parameters` types can
    /// select no written row of the `labels` members at any position.
    fn walk_modeled(
        &self,
        program: &crate::mir::Program,
        labels: &[&str],
        parameters: &[ir::Type],
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunError> {
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let tables = program.tables.borrow();
        // The meanings with a written row of those members; a written row on
        // any other receiver may match every position.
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
                    _ => return Ok(false),
                }
            }
        }
        // ponytail: a fixed visit cap stands in for a finite-shape proof of
        // non-uniform recursive types; past it the native stays incomplete.
        const VISITS: usize = 64;
        let mut seen: Vec<ir::Type> = Vec::new();
        let mut pending = Vec::new();
        for ty in parameters {
            pending.append(
                &mut crate::vm::admission::copy_type(ty, Rc::clone(meter))?.0,
            );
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
                    ty,
                    parameters,
                    arguments,
                    &tables,
                    Rc::clone(meter),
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
                    if written.contains(index) {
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
        let invalid = || RunError::InvalidReference {
            at: Locator::default(),
        };
        let tables = program.tables.borrow();
        let mut current = core::mem::take(
            &mut crate::vm::admission::copy_type(ty, Rc::clone(meter))?.0,
        );
        for field in fields.iter().rev() {
            let mut next = Vec::new();
            for ty in &current {
                meter.work(1)?;
                let mut projected =
                    |ty: &ir::Type,
                     parameters: &[usize],
                     arguments: &[ir::Type]| {
                        let mut ty = crate::vm::admission::project_type(
                            ty,
                            parameters,
                            arguments,
                            &tables,
                            Rc::clone(meter),
                        )?;
                        next.append(&mut ty.0);
                        Ok::<_, RunError>(())
                    };
                match ty {
                    ir::Type::Tuple(parts) => match parts.get(*field) {
                        Some(part) => projected(part, &[], &[])?,
                        None => return Ok(false),
                    },
                    ir::Type::Array { element, .. } => {
                        projected(element, &[], &[])?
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
                    _ => return Ok(false),
                }
            }
            current = next;
        }
        Ok(!current.is_empty()
            && current.iter().all(|ty| primitive_type(ty, &self.prelude)))
    }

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
        let mut visited: Vec<(usize, OperandUse, bool)> = Vec::new();
        let mut preflight: Vec<(ValueSource<'a>, usize)> = Vec::new();
        let mut receivers: Vec<(usize, usize, usize)> = Vec::new();
        meter.nodes(1)?;
        let mut switch_inputs: Vec<(OperandUse, usize)> = Vec::new();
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
                SourceWork::Exit { visit } => {
                    visited[visit].2 = true;
                    continue;
                }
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
                                let values = match source {
                                    Some(ArgumentSource::Sources(values)) => {
                                        values
                                    }
                                    _ => Vec::new(),
                                };
                                let complete = !values.is_empty()
                                    || crate::vm::admission::primitive_local(
                                        program,
                                        self.shapes,
                                        body,
                                        index + 1,
                                        &view.meanings.0,
                                        &self.prelude,
                                        Rc::clone(meter),
                                    )?;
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
                                value.value.block,
                                value.value.before,
                                value.value.operand,
                                &value.value.fields,
                                goal, None,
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
                        value.value.block,
                        value.value.before,
                        value.value.operand,
                        &[],
                        argument, None,
                        meter,
                    )?;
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
                        let key = match physical {
                            ValueSource::Value(value) => {
                                crate::vm::admission::switch_value_key(value)
                            }
                            ValueSource::DefaultPart(index) => {
                                use crate::vm::admission::{DefaultPartKind as Kind, DefaultLeaf};
                                match self.defaults.get(index).ok_or_else(invalid)?.kind {
                                    Kind::Record {constructor, ..} | Kind::Leaf(DefaultLeaf::Record {constructor, ..}) => Some(constructor),
                                    Kind::Leaf(DefaultLeaf::Integer) => Some(0),
                                    _ => None,
                                }
                            }
                            ValueSource::DefaultLeaf(source) => {
                                match source.evidence.leaf {
                                    crate::vm::admission::DefaultLeaf::Record {constructor, ..} => Some(constructor),
                                    crate::vm::admission::DefaultLeaf::Integer => Some(0),
                                    _ => None,
                                }
                            }
                            ValueSource::MappedOutput(index) => {
                                let output = self
                                    .mapped_outputs
                                    .get(index)
                                    .ok_or_else(invalid)?;
                                match output.layout {
                                    MapLayout::Sequence(_) | MapLayout::SequenceSelection(_) => None,
                                    MapLayout::Record {
                                        constructor, ..
                                    } => Some(constructor),
                                }
                            }
                            ValueSource::Aggregate {
                                context,
                                block,
                                statement,
                                ..
                            } => {
                                let parent = self
                                    .contexts
                                    .get(context)
                                    .ok_or_else(invalid)?;
                                crate::vm::admission::switch_aggregate_key(
                                    program,
                                    self.shapes,
                                    (parent.body, block, statement),
                                    &parent.meanings.0,
                                    Rc::clone(meter),
                                )?
                            }
                            _ => None,
                        };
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
                        let output = self.outputs.get(index).ok_or_else(invalid)?;
                        results[goal].complete &= self.calls.get(output.call).ok_or_else(invalid)?.complete;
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
                        let output = self.outputs.get(index).ok_or_else(invalid)?;
                        if output.kind.selection().is_some() {
                            results[owner].complete &= self.calls.get(output.call).ok_or_else(invalid)?.complete;
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {source: output.source, goal: owner});
                            continue;
                        }
                    }
                    if let ValueSource::DefaultPart(index) = source {
                        let part = self.defaults.get(index).ok_or_else(invalid)?;
                        results[owner].complete &= part.complete && part.source_complete && self.calls[part.call].complete;
                        for child in part.children.iter().filter(|_| !matches!(part.kind, crate::vm::admission::DefaultPartKind::Array(0))) {
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {source: ValueSource::DefaultPart(*child), goal: owner});
                        }
                        for value in &part.values {
                            SourceWork::reserve(0, meter)?;
                            pending.push(SourceWork::Preflight {source: *value, goal: owner});
                        }
                        if part.function.is_none() {continue;}
                    }
                    if let ValueSource::DefaultLeaf(source) = source {
                        results[owner].complete &= self.default_leaf_schema(source, meter)?.1;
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
                                Rc::clone(meter),
                            )?;
                        let primitive =
                            primitive_type(invocation.result(), &self.prelude);
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Preflight {
                            source: output.source,
                            goal: owner,
                        });
                        if !matches!(output.layout, MapLayout::Sequence(0) | MapLayout::SequenceSelection(0))
                            && output.elements.is_empty()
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
                                        &[],
                                        child,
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
                        crate::vm::admission::preflight_value(
                            program,
                            value,
                            Rc::clone(meter),
                        )?;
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
                            queries.push(OperandUse { default: None,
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
                                        results[owner].complete &= crate::vm::admission::primitive_local(program,self.shapes,body,index+1,&view.meanings.0,&self.prelude,Rc::clone(meter))?;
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
                                            Rc::clone(meter),
                                        )?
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
                                        queries.push(OperandUse { default: None,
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
                            ValueSource::Dispatch { .. } | ValueSource::DefaultPart(_) => (),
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
                                        Rc::clone(meter),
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
                        let part = self.defaults.get(index).ok_or_else(invalid)?;
                        results[goal].complete &= part.complete && part.source_complete && self.calls[part.call].complete;
                        if matches!(part.kind, Kind::Written) && part.function.is_none() {
                            if part.values.is_empty() {results[goal].complete = false;}
                            for value in &part.values {SourceWork::emit(&mut pending, *value, &fields, goal, meter)?;}
                            continue;
                        }
                        if let Some(field) = fields.pop() {
                            let child = match part.kind {
                                Kind::Array(length) if field < length => part.children.first().copied(),
                                Kind::Tuple | Kind::Record {..} => part.children.get(field).copied(),
                                _ => None,
                            };
                            if let Some(child) = child {SourceWork::emit(&mut pending, ValueSource::DefaultPart(child), &fields, goal, meter)?;}
                            else {results[goal].complete = false;}
                            continue;
                        }
                    }
                    let input = match source {
                        ValueSource::MappedOutput(index) => Some(self.mapped_outputs.get(index).ok_or_else(invalid)?.source),
                        ValueSource::NativeOutput(index) if fields.is_empty() => {
                            let output = self.outputs.get(index).ok_or_else(invalid)?;
                            output.kind.selection().is_some().then_some(output.source)
                        }
                        _ => None,
                    };
                    if let Some(source) = input {
                        meter.nodes(2)?;
                        let input = results.len();
                        results.push(SourceResult {values: Vec::new(), complete: true, done: false});
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Readiness {goal, prior: input});
                        SourceWork::reserve(0, meter)?;
                        pending.push(SourceWork::Done {goal: input});
                        SourceWork::emit(&mut pending, source, &[], input, meter)?;
                    }
                    if let ValueSource::NativeOutput(index) = source {
                        let output = self.outputs.get(index).ok_or_else(invalid)?;
                        results[goal].complete &= self.calls.get(output.call).ok_or_else(invalid)?.complete;
                    }
                    if let ValueSource::DefaultLeaf(source) = source {
                        results[goal].complete &= self.default_leaf_schema(source, meter)?.1;
                        if !fields.is_empty() {results[goal].complete = false; continue;}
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
                                MapLayout::Sequence(length) | MapLayout::SequenceSelection(length) => {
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
                                            &fields,
                                            goal,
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
                        let empty =
                            matches!(output.layout, MapLayout::Sequence(0) | MapLayout::SequenceSelection(0));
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
                                        &[],
                                        ready,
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
                            if let Some(input_extent) = output.kind.selection() {
                                let field = u64::try_from(fields.pop().ok_or_else(invalid)?)
                                    .map_err(|_| meter.refuse(RunBound::Work))?;
                                // Filter compacts later elements forward; Sort
                                // may move any original element to any position.
                                let first = if matches!(output.kind, NativeOutputKind::SortSequence {..}) {0} else {field};
                                if field >= input_extent {
                                    results[goal].complete = false;
                                } else {
                                    for index in first..input_extent {
                                        meter.work(1)?;
                                        fields.push(usize::try_from(index).map_err(|_| meter.refuse(RunBound::Work))?);
                                        SourceWork::emit(&mut pending, output.source, &fields, goal, meter)?;
                                        fields.pop();
                                    }
                                }
                            } else {
                                SourceWork::emit(&mut pending, output.source, &fields, goal, meter)?;
                            }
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
                                block,
                                statement + 1,
                                Operand::Local(*local),
                                &fields,
                                goal, None,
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
                    if !results[callee].done
                        || !results[callee].complete
                        || results[callee].values.is_empty()
                    {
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
                            &[],
                            sources,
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
                                item.value.block,
                                item.value.before,
                                item.value.operand,
                                &item.value.fields,
                                goal, None,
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
            let mut previous = None;
            for (owner, value, done) in &visited {
                meter.work(
                    u64::try_from(item.fields.len())
                        .map_err(|_| meter.refuse(super::RunBound::Work))?
                        .checked_add(1)
                        .ok_or_else(|| meter.refuse(super::RunBound::Work))?,
                )?;
                if *owner == goal && value == &item {
                    previous = Some(*done);
                    break;
                }
            }
            // A revisit of the same read into the same goal adds nothing:
            // that goal already holds, or will hold once the first visit
            // exits, every value the read can yield (a least fixpoint).
            if previous.is_some() {
                continue;
            }
            SourceWork::reserve(item.fields.len(), meter)?;
            visited.push((goal, item.clone(), false));
            SourceWork::reserve(0, meter)?;
            pending.push(SourceWork::Exit {
                visit: visited.len() - 1,
            });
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
                            &item.fields,
                            goal,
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
                            item.block,
                            before,
                            value,
                            &item.fields,
                            goal, item.default,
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
                            item.block,
                            before,
                            item.operand,
                            &item.fields,
                            goal, None,
                            meter,
                        )?;
                        continue;
                    }
                    if item.block != 0 {
                        let mut found = false;
                        for &(current, predecessor) in references {
                            meter.work(1)?;
                            if current != context.body {
                                continue;
                            }
                            let prior = body
                                .blocks
                                .get(predecessor)
                                .ok_or_else(invalid)?;
                            let reaches = match &prior.terminator {
                                Terminator::Goto(target)
                                | Terminator::Call { target, .. } => {
                                    *target == item.block
                                }
                                Terminator::Switch {
                                    cases, otherwise, ..
                                } => {
                                    meter.work(
                                        u64::try_from(cases.len()).map_err(
                                            |_| meter.refuse(RunBound::Work),
                                        )?,
                                    )?;
                                    *otherwise == Some(item.block)
                                        || cases.iter().any(|(_, target)| {
                                            *target == item.block
                                        })
                                }
                                Terminator::Test { pass, fail, .. } => {
                                    *pass == item.block || *fail == item.block
                                }
                                _ => false,
                            };
                            if !reaches {
                                continue;
                            }
                            found = true;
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
                                if !safe {
                                    results[goal].complete = false;
                                    continue;
                                }
                            } else if matches!(
                                prior.terminator,
                                Terminator::Test { .. }
                            ) {
                                results[goal].complete = false;
                                continue;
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
                                predecessor,
                                prior.statements.len(),
                                item.operand,
                                &item.fields,
                                goal, default,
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
                        .map(|machine| match self.prepared {
                            Some(prepared) => prepared
                                .known_global(machine, program, index, meter),
                            None => crate::vm::admission::known_global(
                                machine, program, index, meter,
                            ),
                        })
                        .transpose()?
                        .flatten();
                    if let Some(value) = value {
                        crate::vm::admission::value_references(
                            value,
                            &program.tables.borrow(),
                            Rc::clone(meter),
                        )?;
                        SourceWork::emit(
                            &mut pending,
                            ValueSource::Value(value),
                            &item.fields,
                            goal,
                            meter,
                        )?;
                    } else if let Some(target) = {
                        if let Some(part) = item.default.and_then(|part| self.defaults.get(part))
                            .filter(|part| part.global == Some(index)) {
                            part.context
                        } else if let Some((target, meanings)) = self.prepared.zip(self.machine)
                            .map(|(prepared, machine)| prepared.global_context(machine, index, meter))
                            .transpose()?.flatten() {
                            meter.nodes(1)?;
                            Some(self.insert(target, Rc::new(meanings), None, Vec::new(), meter)?)
                        } else {None}
                    } {
                        if let Some(part) = item.default {
                            slot_paths.1 = true;
                            let owner = self.defaults.get_mut(part).ok_or_else(invalid)?;
                            if owner.global == Some(index) && owner.context == Some(target) {owner.initializer_used = true;}
                            let call = owner.call;
                            if self.contexts[self.calls[call].context].entered_by.is_some() {
                                self.enter(target, EnteredBy::Call(call), meter)?;
                            }
                        }
                        let mut found = false;
                        for &(body_index, returned) in references {
                            meter.work(1)?;
                            if body_index != self.contexts[target].body {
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
                                    returned,
                                    returned_block.statements.len(),
                                    Operand::Local(0),
                                    &item.fields,
                                    goal, None,
                                    meter,
                                )?;
                            }
                        }
                        results[goal].complete &= found;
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
                                    Rvalue::Use(operand) => SourceWork::read(
                                        &mut pending,
                                        item.context,
                                        item.block,
                                        index,
                                        *operand,
                                        &item.fields,
                                        goal, None,
                                        meter,
                                    )?,
                                    Rvalue::Field(operand, field) => {
                                        meter.edges(1)?;
                                        item.fields.push(*field);
                                        SourceWork::read(
                                            &mut pending,
                                            item.context,
                                            item.block,
                                            index,
                                            *operand,
                                            &item.fields,
                                            goal, None,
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
                                        )?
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
                                                    item.block,
                                                    index,
                                                    *operand,
                                                    &item.fields,
                                                    goal, None,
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
                                                    item.block,
                                                    index,
                                                    *value,
                                                    &item.fields,
                                                    goal, None,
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
                                                item.block,
                                                index,
                                                *value,
                                                &item.fields,
                                                goal, None,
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
                                                item.block,
                                                index,
                                                *value,
                                                &item.fields,
                                                goal, None,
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
                                        )?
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
                                                    value: OperandUse { default: None,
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
                                                item.block,
                                                index,
                                                values[0],
                                                &[],
                                                callee, None,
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
                                        item.block,
                                        index,
                                        item.operand,
                                        &[],
                                        sources, None,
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
                        for &(current, predecessor) in references {
                            meter.work(1)?;
                            if current != context.body {
                                continue;
                            }
                            let prior = body
                                .blocks
                                .get(predecessor)
                                .ok_or_else(invalid)?;
                            let reaches = match &prior.terminator {
                                Terminator::Goto(target)
                                | Terminator::Call { target, .. } => {
                                    *target == item.block
                                }
                                Terminator::Switch {
                                    cases, otherwise, ..
                                } => {
                                    meter.work(
                                        u64::try_from(cases.len()).map_err(
                                            |_| {
                                                meter.refuse(
                                                    super::RunBound::Work,
                                                )
                                            },
                                        )?,
                                    )?;
                                    otherwise == &Some(item.block)
                                        || cases.iter().any(|(_, target)| {
                                            *target == item.block
                                        })
                                }
                                Terminator::Test { pass, fail, .. } => {
                                    *pass == item.block || *fail == item.block
                                }
                                Terminator::Return
                                | Terminator::Unreachable => false,
                            };
                            if !reaches {
                                continue;
                            }
                            if let Terminator::Switch { value, .. } =
                                &prior.terminator
                            {
                                if *value == item.operand {
                                    let query = OperandUse { default: None,
                                        context: item.context,
                                        block: predecessor,
                                        before: prior.statements.len(),
                                        operand: item.operand,
                                        fields: Vec::new(),
                                    };
                                    meter.work(
                                        u64::try_from(switch_inputs.len())
                                            .map_err(|_| {
                                                meter.refuse(RunBound::Work)
                                            })?,
                                    )?;
                                    let prior = switch_inputs.iter().find_map(
                                        |(input, result)| {
                                            (input == &query).then_some(*result)
                                        },
                                    );
                                    let sources = if let Some(prior) = prior {
                                        prior
                                    } else {
                                        meter.nodes(2)?;
                                        meter.edges(2)?;
                                        let sources = results.len();
                                        results.push(SourceResult {
                                            values: Vec::new(),
                                            complete: true,
                                            done: false,
                                        });
                                        switch_inputs
                                            .push((query.clone(), sources));
                                        sources
                                    };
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
                                    if prior.is_none() {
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
                                                Rc::clone(meter),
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
                                    for result in &call.results {
                                        targets = true;
                                        meter.work(1)?;
                                        results[goal].complete &= self
                                            .emit_completed(
                                                *result,
                                                &item.fields,
                                                goal,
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
                                    predecessor,
                                    prior.statements.len(),
                                    item.operand,
                                    &item.fields,
                                    goal, None,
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
                                        source.block,
                                        source.before,
                                        source.operand,
                                        &item.fields,
                                        goal, None,
                                        meter,
                                    )?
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
                                    if !item.fields.is_empty()||!crate::vm::admission::primitive_local(program,self.shapes,context.body,local,&context.meanings.0,&self.prelude,Rc::clone(meter))? {results[goal].complete=false;}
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
    site: (usize, usize),
    operand: crate::mir::Operand,
    fields: &[usize],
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
        contexts: alloc::vec![Context {
            entered_by: None,
            returned_complete: false,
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
        prelude: crate::vm::admission::checked_prelude(
            &program.tables.borrow(),
            meter,
        )?,
    };
    let (sources, _complete) = trace.sources(
        program,
        references,
        OperandUse { default: None,
            context: 0,
            block: site.0,
            before: site.1,
            operand,
            fields: fields.to_vec(),
        },
        meter,
    )?;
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
mod tests {
    use super::*;
    use crate::{
        admission::{
            producer::Executable, Limits, ProducerLimits, RunBound, RunLimits,
        },
        embed::Outcome,
        value::Closure,
        vm::Machine,
    };
    use alloc::{boxed::Box, vec};

    #[test]
    fn actual_call_edges_activate_existing_contexts_without_reentering_retained_code() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(
            declarations, crate::check::Options::default(), Limits::default(),
            ProducerLimits::default()).unwrap();
        let Outcome::Done(report) = source.line("use host\nleaf: Integer -> Integer = value => host.echo value\nrelay: Integer -> Integer = value => leaf value\n(relay, (relay 7))") else {
            panic!("original source publication");
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let code = report.executable().unwrap();
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, code, &[], None,
            true, Rc::clone(&setup)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&setup)).unwrap();
        let roots = InputRoots {callables: Vec::new()};
        let mut trace = roots.calls_prepared(&prepared, &references, &machine,
            Rc::clone(&setup)).unwrap();
        let relay = program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == "relay").unwrap();
        let body = program.definitions[relay].unwrap();
        let call = trace.calls.iter().position(|call| call.site.0 == body
            && !call.targets.is_empty()).expect("original relay calls the leaf body");
        let relay = trace.calls[call].context;
        assert!(trace.contexts[relay].entered_by.is_some());
        let leaf = trace.calls[call].targets[0];
        assert!(trace.calls.iter().any(|call| call.context == leaf
            && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(_), ..})),
            "the recorded downstream body owns the actual Host obligation");
        // Withhold only activation, preserving the complete, canonical retained
        // graph. A newly entering edge must not need a new Context to propagate.
        trace.contexts[leaf].entered_by = None;
        let count = trace.contexts.len();
        let proof = Rc::new(RunMeter::new(RunLimits::default()));
        assert!(trace.enter_call_targets(call, &proof).unwrap());
        assert_eq!(trace.contexts[leaf].entered_by, Some(EnteredBy::Call(call)));
        assert!(!trace.enter_call_targets(call, &proof).unwrap());
        assert_eq!(trace.contexts.len(), count);
        assert!(trace.calls.iter().filter(|call| call.context == leaf)
            .all(|call| trace.contexts[call.context].entered_by.is_some()));
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn then_active_payload_enters_callback_and_keeps_completed_result() {
        native_selected_callback(true, true);
    }
    #[test]
    fn then_inactive_constructor_keeps_callback_unentered() {
        native_selected_callback(true, false);
    }
    #[test]
    fn filter_actual_elements_enter_callback_without_return_aliasing() {
        native_selected_callback(false, true);
    }
    #[test]
    fn filter_empty_sequence_keeps_callback_unentered() {
        native_selected_callback(false, false);
    }
    fn native_selected_callback(then: bool, active: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer\npub keep: Integer -> Bool").unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(declarations,
            crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let callback = if then {
            "callback: Integer -> Maybe<Integer> = value => Just (host.echo value)"
        } else {
            "callback: Integer -> Bool = value => host.keep value"
        };
        let input = if then {
            if active {"input: Maybe<Integer> = Just 7"} else {"input: Maybe<Integer> = Nothing"}
        } else if active {"input: [Integer; 1] = [7]"} else {"input: [Integer; 0] = []"};
        let call = if then {"Maybe.then callback input"} else {"input | filter callback"};
        let Outcome::Done(report) = source.line(&alloc::format!("use host\n{callback}\n{input}\n{call}")) else {
            panic!("original callback source publication");
        };
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let code = report.executable().unwrap();
        let mut control = Machine::new(None);
        let mut outcome = control.run(&code.0.program);
        if active {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
                panic!("original active callback: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label,
                if then {"echo"} else {"keep"});
            assert_eq!(arguments, [Value::Int(7)]);
            let answer = if then {Value::Int(7)} else {Prelude::new(&code.0.program.tables.borrow()).bool(true)};
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(answer)));
        }
        if then {
            assert!(matches!(outcome, Outcome::Done(Ok(Value::Record(record)))
                if record.constructor == usize::from(!active)
                    && record.fields.len() == usize::from(active)));
        } else {
            assert!(matches!(outcome, Outcome::Done(Ok(Value::Seq(values)))
                if values.len() == usize::from(active)
                    && values.first().is_none_or(|value| *value == Value::Int(7))));
        }
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let roots = InputRoots {callables: Vec::new()};
        let trace = roots.calls_prepared(&prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let native = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == if then {"then"} else {"filter"}))
            .expect("the original selected operation reaches its actual native implementation");
        let callback = program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == "callback").unwrap();
        let callback = program.definitions[callback].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == callback));
        let call = &trace.calls[native];
        assert!(call.complete);
        assert_eq!(call.targets.iter().any(|target| trace.contexts[*target].body == callback), active);
        assert_eq!(trace.contexts.iter().any(|context| context.body == callback
            && context.entered_by == Some(EnteredBy::Call(native))), active);
        if then {
            assert!(!call.results.is_empty());
            assert!(call.results.iter().all(|result|
                matches!(result, CallResult::NativeOutput(_)) != active),
                "active Then completes callback returns; inactive Then preserves the input source");
        } else {
            assert!(!call.results.is_empty());
            assert!(call.results.iter().all(|result| matches!(result, CallResult::NativeOutput(index)
                if matches!(trace.outputs[*index].kind, NativeOutputKind::FilterSequence {..}))),
                "Filter output retains original input elements independently of predicate Bool returns");
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn active_filter_output_retains_original_callable_elements_and_predicate_effects() {
        active_filter_output(false);
    }
    #[test]
    fn active_filter_output_compacts_the_original_right_callable_into_position_zero() {
        active_filter_output(true);
    }
    fn active_filter_output(compact: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub keep: () -> Bool\npub echo: Integer -> Integer\npub other: Integer -> Integer").unwrap();
        let code = Executable::check_source(
            "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\npredicate: (() -> Integer) -> Bool = _ => host.keep ()\noriginal: Vec<() -> Integer> = [left, right]\nfiltered: Vec<() -> Integer> = original | filter predicate\n(filtered, (filtered | { [a, b] => (a (), b ()), [a] => (0, a ()), _ => (0, 0) }))",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let definition = |label: &str| code.0.program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == label).unwrap();
        let mut control = Machine::new(None);
        let mut outcome = control.run(&code.0.program);
        let boolean = |value| Prelude::new(&code.0.program.tables.borrow()).bool(value);
        let mut requests = alloc::vec![("keep", Value::Unit, boolean(!compact)),
            ("keep", Value::Unit, boolean(true))];
        if !compact {requests.push(("echo", Value::Int(7), Value::Int(7)));}
        requests.push(("other", Value::Int(9), Value::Int(9)));
        for (label, argument, answer) in requests {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
                panic!("original Filter predicate and downstream callback request order: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, label);
            assert_eq!(arguments, [argument]);
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(answer)));
        }
        let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {panic!("original Filter completion");};
        assert!(matches!(&values[1], Value::Tuple(values)
            if values.as_slice() == [Value::Int(if compact {0} else {7}), Value::Int(9)]));
        let Value::Seq(filtered) = &values[0] else {panic!("original filtered sequence");};
        assert_eq!(filtered.len(), if compact {1} else {2});
        let Value::Seq(original) = control.globals().find(|(slot, _)| *slot == definition("original"))
            .expect("the actual input sequence is stored before Filter").1 else {panic!("original input Seq");};
        assert_eq!(original.len(), 2);
        for (index, value) in filtered.iter().enumerate() {
            let original = &original[if compact {1} else {index}];
            assert!(matches!((value, original), (Value::Function(value), Value::Function(original))
                if Rc::ptr_eq(value, original)), "Filter retains each original element rather than predicate Bool data");
        }
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let native = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == "filter")).unwrap();
        assert!(trace.calls[native].complete);
        let predicate = program.definitions[definition("predicate")].unwrap();
        assert!(trace.calls[native].targets.iter().any(|index| trace.contexts[*index].body == predicate));
        for label in ["left", "right"] {
            let body = program.definitions[definition(label)].unwrap();
            assert!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()),
                "downstream Filter extraction must enter each possible original element");
        }
        let output = trace.calls[native].results.iter().find_map(|result|
            if let CallResult::NativeOutput(index) = result {Some(*index)} else {None}).unwrap();
        assert!(trace.outputs[output].kind == NativeOutputKind::FilterSequence {input_extent: 2});
        assert_eq!(trace.outputs[output].call, native);
        for field in 0..2 {
            let projected = trace.source_work(program, &references, SourceWork::Emit {
                source: ValueSource::NativeOutput(output), fields: alloc::vec![field], goal: 0,
            }, &meter).unwrap();
            assert!(projected.complete && !projected.values.is_empty());
            let mut bodies = Vec::new();
            for source in projected.values {
                let view = trace.view_state(source, program, prepared.shapes(), &meter).unwrap().unwrap();
                let body = trace.view_body(&view, program).unwrap();
                if !bodies.contains(&body) {bodies.push(body);}
            }
            let mut expected = if field == 0 {alloc::vec![program.definitions[definition("left")].unwrap()]} else {Vec::new()};
            expected.push(program.definitions[definition("right")].unwrap());
            bodies.sort_unstable();
            expected.sort_unstable();
            assert_eq!(bodies, expected,
                "compacted output0 may contain either input; output1 can only contain original right");
        }
        assert!(trace.preflight_source(ValueSource::NativeOutput(output), program, &references, &meter).unwrap());
        let complete = trace.calls[native].complete;
        trace.calls[native].complete = false;
        assert!(!trace.preflight_source(ValueSource::NativeOutput(output), program, &references, &meter).unwrap());
        let pending = trace.source_work(program, &references, SourceWork::Emit {
            source: ValueSource::NativeOutput(output), fields: alloc::vec![0], goal: 0,
        }, &meter).unwrap();
        assert!(!pending.complete && !pending.values.is_empty(),
            "pending owner preserves known original alternatives without certifying readiness");
        trace.calls[native].complete = complete;
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (returned, ready) = trace.return_fields(program, &references, main, &[0], &meter).unwrap();
        assert!(ready && !returned.is_empty(), "the retained filtered container is known independently of downstream Host replies");
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn receiver_preflight_follows_an_actual_capture_of_the_whole_filtered_sequence() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer\npub other: Integer -> Integer").unwrap();
        declarations.module("methods", "pub type M { pub saved: () -> Vec<() -> Integer> }\nimpl M { op: (self: Self) -> Integer }").unwrap();
        let code = Executable::check_source(
            "use host\nuse methods\nwrapper = _ => {\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\npredicate: (() -> Integer) -> Bool = _ => True\noriginal: Vec<() -> Integer> = [left, right]\nfiltered: Vec<() -> Integer> = original | filter predicate\nsaved = _ => filtered\nreceiver = methods.M saved\n(saved, receiver.op)\n}\nwrapper ()",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let mut control = Machine::new(None);
        let outcome = control.run(&code.0.program);
        let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
            panic!("original receiver invocation after Filter: {outcome:?}");
        };
        assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "op");
        let [Value::Record(receiver)] = arguments.as_slice() else {panic!("original M receiver");};
        let [Value::Function(saved)] = receiver.fields.as_slice() else {panic!("original saved field");};
        let [Value::Seq(filtered)] = saved.captures.as_slice() else {panic!("actual whole filtered sequence capture");};
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().all(|value| matches!(value, Value::Function(_))));
        assert!(control.frames().iter().any(|frame| matches!(frame, crate::vm::Frame::Body(frame)
            if frame.locals.iter().any(|value| matches!(value, Value::Seq(value) if Rc::ptr_eq(value, filtered))))),
            "saved captures the actual filtered local sequence rather than a future Global lookup");
        let mut retained = alloc::vec![(saved.body, control.program().unwrap().bodies[saved.body].node)];
        for value in filtered.iter() {
            let Value::Function(value) = value else {unreachable!()};
            retained.push((value.body, control.program().unwrap().bodies[value.body].node));
        }
        let saved = Rc::clone(saved);
        let saved_node = control.program().unwrap().bodies[saved.body].node;
        let Outcome::Done(Ok(Value::Tuple(values))) = control.reply(&code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(7)))) else {panic!("original receiver completion");};
        assert!(matches!(&values[0], Value::Function(value) if Rc::ptr_eq(value, &saved)));
        assert_eq!(values[1], Value::Int(7));
        let fuel = control.charged();
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&setup)).unwrap();
        let program = prepared.program();
        assert_eq!(program.bodies[saved.body].node, saved_node);
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&setup)).unwrap();
        let roots = InputRoots {callables: Vec::new()};
        let measured = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots.calls_prepared(&prepared, &references, &machine, Rc::clone(&measured)).unwrap();
        for (body, node) in retained {
            assert_eq!(program.bodies[body].node, node);
            assert!(trace.contexts.iter().any(|context| context.body == body));
            assert!(trace.contexts.iter().filter(|context| context.body == body)
                .all(|context| context.entered_by.is_none()),
                "whole-container retention and preflight do not invoke saved or either element");
        }
        let charges = measured.charges();
        let calls = trace.calls.len();
        assert!(trace.calls.iter().any(|call| call.complete
            && trace.contexts[call.context].entered_by.is_some()
            && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                    if program.tables.borrow().declarations[index].label == "op")));
        let mut captured = false;
        for context in 0..trace.contexts.len() {
            let body = trace.contexts[context].body;
            for (block, value) in program.bodies[body].blocks.iter().enumerate() {
                for (statement, value) in value.statements.iter().enumerate() {
                    let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {body, captures, ..}) = value else {continue;};
                    if *body != saved.body {continue;}
                    assert_eq!(captures.len(), 1);
                    let (sources, ready) = trace.sources(program, &references, OperandUse { default: None,
                        context, block, before: statement, operand: captures[0], fields: Vec::new(),
                    }, &setup).unwrap();
                    assert!(ready && !sources.is_empty());
                    assert!(sources.iter().all(|source| matches!(source, ValueSource::NativeOutput(index)
                        if matches!(trace.outputs[*index].kind, NativeOutputKind::FilterSequence {input_extent: 2}))));
                    assert!(trace.preflight_source(ValueSource::Closure {context, block, statement},
                        program, &references, &setup).unwrap());
                    captured = true;
                }
            }
        }
        assert!(captured);
        let exact = RunLimits {nodes: charges.nodes, edges: charges.edges, members: charges.members, work: charges.work};
        for (bound, zero) in [(None, false), (Some(RunBound::Nodes), true), (Some(RunBound::Edges), true),
            (Some(RunBound::Work), true), (Some(RunBound::Nodes), false),
            (Some(RunBound::Edges), false), (Some(RunBound::Work), false)] {
            let mut limits = exact;
            match bound {
                Some(RunBound::Nodes) => limits.nodes = if zero {0} else {limits.nodes - 1},
                Some(RunBound::Edges) => limits.edges = if zero {0} else {limits.edges - 1},
                Some(RunBound::Work) => limits.work = if zero {0} else {limits.work - 1},
                _ => (),
            }
            let result = roots.calls_prepared(&prepared, &references, &machine, Rc::new(RunMeter::new(limits)));
            if let Some(bound) = bound {
                assert!(matches!(result, Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound));
            } else {assert_eq!(result.unwrap().calls.len(), calls);}
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
            assert_eq!(control.charged(), fuel);
        }
    }

    #[test]
    fn map_after_filter_retains_variable_length_original_element_authority() {
        selection_chain(true, SelectionCase::All);
    }
    #[test]
    fn second_filter_retains_prior_selection_owner_and_original_elements() {
        selection_chain(false, SelectionCase::All);
    }
    #[test]
    fn map_after_compacted_filter_keeps_the_original_right_capture() {
        selection_chain(true, SelectionCase::FirstCompacted);
    }
    #[test]
    fn second_filter_can_remove_an_additional_original_element() {
        selection_chain(false, SelectionCase::SecondCompacted);
    }
    #[test]
    fn map_after_known_empty_filter_keeps_its_mapper_unentered() {
        selection_chain(true, SelectionCase::EmptyInput);
    }
    #[test]
    fn second_filter_after_known_empty_input_keeps_both_predicates_unentered() {
        selection_chain(false, SelectionCase::EmptyInput);
    }
    #[derive(Clone, Copy, PartialEq)]
    enum SelectionCase {All, FirstCompacted, SecondCompacted, EmptyInput}
    fn selection_chain(map: bool, case: SelectionCase) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub keep: () -> Bool").unwrap();
        let empty = case == SelectionCase::EmptyInput;
        let compacted = matches!(case, SelectionCase::FirstCompacted | SelectionCase::SecondCompacted);
        let predicate = if case == SelectionCase::FirstCompacted {"host.keep ()"} else {"True"};
        let predicate2 = if case == SelectionCase::SecondCompacted {"host.keep ()"} else {"True"};
        let input = if empty {"[]"} else {"[left, right]"};
        let tail = if map {
            alloc::string::String::from("mapper: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\noutput: Vec<() -> Integer> = filtered | map mapper")
        } else {
            alloc::format!("predicate2: (() -> Integer) -> Bool = _ => {predicate2}\noutput: Vec<() -> Integer> = filtered | filter predicate2")
        };
        let answer = if empty {"(0, 0)"} else {"output | { [a, b] => (a (), b ()), [a] => (0, a ()), _ => (0, 0) }"};
        let text = alloc::format!("use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\npredicate: (() -> Integer) -> Bool = _ => {predicate}\noriginal: Vec<() -> Integer> = {input}\nfiltered: Vec<() -> Integer> = original | filter predicate\n{tail}\n(original, filtered, output, ({answer}))");
        let code = Executable::check_source(&text, declarations, Vec::new(),
            crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let mut control = Machine::new(None);
        let mut outcome = control.run(&code.0.program);
        if compacted {
            for answer in [false, true] {
                let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {panic!("actual selection predicate request");};
                assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "keep");
                assert_eq!(arguments, [Value::Unit]);
                let answer = Prelude::new(&code.0.program.tables.borrow()).bool(answer);
                outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(answer)));
            }
        }
        let requests: &[(&str, i64)] = if empty {&[]} else if compacted {&[("other", 9)]} else {&[("echo", 7), ("other", 9)]};
        for &(label, number) in requests {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
                panic!("original chained selection invokes its actual element: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, label);
            assert_eq!(arguments, [Value::Int(number)]);
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(number))));
        }
        let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {panic!("original selection chain completion");};
        assert!(matches!(&values[3], Value::Tuple(values) if values.as_slice() == [Value::Int(if compacted || empty {0} else {7}), Value::Int(if empty {0} else {9})]));
        let (Value::Seq(original), Value::Seq(filtered), Value::Seq(output)) = (&values[0], &values[1], &values[2])
            else {panic!("actual source, selected and final sequences");};
        assert_eq!(original.len(), if empty {0} else {2});
        assert_eq!(filtered.len(), if empty {0} else if case == SelectionCase::FirstCompacted {1} else {2});
        assert_eq!(output.len(), if empty {0} else if compacted {1} else {2});
        for (index, value) in filtered.iter().enumerate() {
            let original = &original[if case == SelectionCase::FirstCompacted {index + 1} else {index}];
            assert!(matches!((original, value), (Value::Function(original), Value::Function(value)) if Rc::ptr_eq(original, value)));
        }
        for (index, value) in output.iter().enumerate() {
            let filtered = &filtered[if case == SelectionCase::SecondCompacted {index + 1} else {index}];
            let (Value::Function(filtered), Value::Function(value)) = (filtered, value) else {panic!("actual final callable");};
            if map {
                assert!(!Rc::ptr_eq(filtered, value));
                assert!(matches!(value.captures.as_slice(), [Value::Function(value)] if Rc::ptr_eq(value, filtered)));
            } else {assert!(Rc::ptr_eq(filtered, value));}
        }
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let tail = trace.calls.iter().rposition(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == if map {"map"} else {"filter"})).unwrap();
        assert!(trace.calls[tail].complete, "a known selected input retains its bound and original sources through the next native");
        let first = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == "filter")).unwrap();
        let prior = trace.calls[first].results.iter().find_map(|result|
            if let CallResult::NativeOutput(index) = result {Some(*index)} else {None}).unwrap();
        let output_source = if map {
            let index = trace.calls[tail].results.iter().find_map(|result|
                if let CallResult::MappedOutput(index) = result {Some(*index)} else {None}).unwrap();
            assert!(trace.mapped_outputs[index].layout == MapLayout::SequenceSelection(if empty {0} else {2}),
                "Map preserves an upper bound rather than inventing an exact output length");
            assert!(matches!(trace.mapped_outputs[index].source, ValueSource::NativeOutput(index) if index == prior));
            ValueSource::MappedOutput(index)
        } else {
            let index = trace.calls[tail].results.iter().find_map(|result|
                if let CallResult::NativeOutput(index) = result {Some(*index)} else {None}).unwrap();
            assert!(trace.outputs[index].kind == NativeOutputKind::FilterSequence {input_extent: if empty {0} else {2}});
            assert!(matches!(trace.outputs[index].source, ValueSource::NativeOutput(index) if index == prior));
            ValueSource::NativeOutput(index)
        };
        for field in 0..if empty {0} else {2} {
            let projected = trace.source_work(program, &references, SourceWork::Emit {
                source: output_source, fields: alloc::vec![field], goal: 0,
            }, &meter).unwrap();
            assert!(projected.complete && !projected.values.is_empty());
            let mut bodies = Vec::new();
            for source in projected.values {
                let view = trace.view_state(source, program, prepared.shapes(), &meter).unwrap().unwrap();
                if map {
                    let ValueSource::Closure {context, block, statement} = view.source else {panic!("actual mapper wrapper");};
                    let creator = trace.contexts[context].body;
                    let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {captures, ..}) =
                        &program.bodies[creator].blocks[block].statements[statement] else {unreachable!()};
                    assert_eq!(captures.len(), 1);
                    let (sources, ready) = trace.sources(program, &references, OperandUse { default: None,
                        context, block, before: statement, operand: captures[0], fields: Vec::new(),
                    }, &meter).unwrap();
                    assert!(ready && !sources.is_empty());
                    for source in sources {
                        let view = trace.view_state(source, program, prepared.shapes(), &meter).unwrap().unwrap();
                        let body = trace.view_body(&view, program).unwrap();
                        if !bodies.contains(&body) {bodies.push(body);}
                    }
                } else {
                    let body = trace.view_body(&view, program).unwrap();
                    if !bodies.contains(&body) {bodies.push(body);}
                }
            }
            let definition = |label: &str| program.tables.borrow().definitions.iter().position(|definition| definition.label == label).unwrap();
            let mut expected = if field == 0 {alloc::vec![program.definitions[definition("left")].unwrap()]} else {Vec::new()};
            expected.push(program.definitions[definition("right")].unwrap());
            bodies.sort_unstable(); expected.sort_unstable();
            assert_eq!(bodies, expected, "each chained output preserves order-sensitive original alternatives");
        }
        assert!(trace.preflight_source(output_source, program, &references, &meter).unwrap());
        let prior_complete = trace.calls[first].complete;
        trace.calls[first].complete = false;
        assert!(!trace.preflight_source(output_source, program, &references, &meter).unwrap());
        let pending = trace.source_work(program, &references, SourceWork::Emit {
            source: output_source, fields: alloc::vec![0], goal: 0,
        }, &meter).unwrap();
        assert!(!pending.complete && (empty || !pending.values.is_empty()),
            "a pending prior selection preserves known results without certifying a later independent mapper");
        let pending_whole = trace.source_work(program, &references, SourceWork::Emit {
            source: output_source, fields: Vec::new(), goal: 0,
        }, &meter).unwrap();
        assert!(!pending_whole.complete && !pending_whole.values.is_empty(),
            "whole returned containers preserve earliest selection readiness too");
        trace.calls[first].complete = prior_complete;

        for label in ["left", "right"] {
            let definition = program.tables.borrow().definitions.iter().position(|definition| definition.label == label).unwrap();
            let body = program.definitions[definition].unwrap();
            assert_eq!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()), !empty);
        }
        if empty {
            for label in ["predicate", if map {"mapper"} else {"predicate2"}] {
                let definition = program.tables.borrow().definitions.iter().position(|definition| definition.label == label).unwrap();
                let body = program.definitions[definition].unwrap();
                assert!(trace.contexts.iter().any(|context| context.body == body));
                assert!(trace.contexts.iter().filter(|context| context.body == body).all(|context| context.entered_by.is_none()));
            }
        }
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (returned, ready) = trace.return_fields(program, &references, main, &[2], &meter).unwrap();
        assert!(ready && !returned.is_empty());
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    /// Runs the original program with scripted Host replies, then traces it.
    fn callback_native_trace(
        host: &str,
        text: &str,
        replies: &[(&str, i64, i64)],
        done: impl FnOnce(&Value) -> bool,
        check: impl for<'a> FnOnce(&mut Trace<'a>, &'a crate::mir::Program, &[(usize, usize)], &Rc<RunMeter>),
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", host).unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(declarations,
            crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let Outcome::Done(report) = source.line(text) else {panic!("original source publication");};
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let code = report.executable().unwrap();
        let mut control = Machine::new(None);
        let mut outcome = control.run(&code.0.program);
        for (label, argument, answer) in replies {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
                panic!("original Host request order: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, *label);
            assert_eq!(arguments, [Value::Int(*argument)]);
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(*answer))));
        }
        let Outcome::Done(Ok(value)) = outcome else {panic!("original completion: {outcome:?}");};
        assert!(done(&value), "original result {value:?}");
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        check(&mut trace, program, &references, &meter);
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }
    fn traced_body(program: &crate::mir::Program, label: &str) -> usize {
        let definition = program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == label).unwrap();
        program.definitions[definition].unwrap()
    }
    fn traced_native(trace: &Trace<'_>, program: &crate::mir::Program, label: &str) -> usize {
        trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == label))
            .expect("the original operation reaches its actual native implementation")
    }
    /// The closure body a definition's own body creates.
    fn created_closure(program: &crate::mir::Program, body: usize) -> usize {
        program.bodies[body].blocks.iter().flat_map(|block| &block.statements).find_map(|statement|
            if let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {body, ..}) = statement {
                Some(*body)
            } else {None}).expect("the original closure")
    }
    /// The distinct callable bodies a source set can denote.
    fn source_bodies<'a>(trace: &mut Trace<'a>, program: &'a crate::mir::Program,
        values: Vec<ValueSource<'a>>, meter: &Rc<RunMeter>) -> Vec<usize> {
        let mut bodies = Vec::new();
        for source in values {
            let view = trace.view_state(source, program, trace.shapes, meter).unwrap().unwrap();
            let body = trace.view_body(&view, program).unwrap();
            if !bodies.contains(&body) {bodies.push(body);}
        }
        bodies.sort_unstable();
        bodies
    }
    /// The callable bodies the original result's first field can denote.
    fn first_result_bodies<'a>(trace: &mut Trace<'a>, program: &'a crate::mir::Program,
        references: &[(usize, usize)], meter: &Rc<RunMeter>) -> Vec<usize> {
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (values, ready) = trace.return_fields(program, references, main, &[0], meter).unwrap();
        assert!(ready && !values.is_empty(), "the original result sources are known");
        source_bodies(trace, program, values, meter)
    }


    #[test]
    fn fold_actual_accumulator_enters_callback_and_keeps_result_source() {
        callback_native_trace(
            "pub echo: Integer -> Integer\npub other: Integer -> Integer",
            "use host\ninit: () -> Integer = _ => host.echo 0\nstep: (() -> Integer) -> Integer -> (() -> Integer) = acc item => (_ => host.other (acc ()))\nfolded: () -> Integer = [1, 2] | fold init step\n(folded, folded ())",
            &[("echo", 0, 0), ("other", 0, 5), ("other", 5, 6)],
            |value| matches!(value, Value::Tuple(values) if values[1] == Value::Int(6)),
            |trace, program, references, meter| {
                let native = traced_native(trace, program, "fold");
                let (init, step) = (traced_body(program, "init"), traced_body(program, "step"));
                let returned = created_closure(program, step);
                let call = &trace.calls[native];
                assert!(call.complete, "known Fold certifies its accumulator and callback sources");
                assert!(call.targets.iter().any(|target| trace.contexts[*target].body == step
                    && trace.contexts[*target].entered_by == Some(EnteredBy::Call(native))));
                assert!(call.results.iter().any(|result| matches!(result, CallResult::Body(context)
                    if trace.contexts[*context].body == step)), "the callback return is a Fold result");
                for body in [init, returned] {
                    assert!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()),
                        "the stored callback enters both the returned closure and its threaded accumulator");
                }
                let mut expected = vec![init, returned];
                expected.sort_unstable();
                assert_eq!(first_result_bodies(trace, program, references, meter), expected,
                    "the Fold result is the initial accumulator or an actual callback return");
            },
        );
    }

    #[test]
    fn fold_empty_input_returns_initial_without_entry() {
        callback_native_trace(
            "pub echo: Integer -> Integer\npub other: Integer -> Integer",
            "use host\ninit: () -> Integer = _ => host.echo 0\nstep: (() -> Integer) -> Integer -> (() -> Integer) = acc item => (_ => host.other item)\nempty: [Integer; 0] = []\nfolded: () -> Integer = empty | fold init step\n(folded, folded ())",
            &[("echo", 0, 0)],
            |value| matches!(value, Value::Tuple(values) if values[1] == Value::Int(0)),
            |trace, program, references, meter| {
                let native = traced_native(trace, program, "fold");
                let (init, step) = (traced_body(program, "init"), traced_body(program, "step"));
                let call = &trace.calls[native];
                assert!(call.complete);
                assert!(call.targets.iter().all(|target| trace.contexts[*target].body != step));
                assert!(trace.contexts.iter().filter(|context| context.body == step)
                    .all(|context| context.entered_by.is_none()), "an empty Fold never enters its callback");
                assert_eq!(first_result_bodies(trace, program, references, meter), [init]);
            },
        );
    }

    #[test]
    fn sort_comparison_walk_keeps_original_element_sources() {
        callback_native_trace(
            "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub rank: Integer -> Integer",
            "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\nkey: (() -> Integer) -> Integer = callback => host.rank (callback ())\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | { [a, b] => (a (), b ()), _ => (0, 0) }",
            &[("echo", 7, 7), ("rank", 7, 2), ("other", 9, 9), ("rank", 9, 1), ("other", 9, 9), ("echo", 7, 7)],
            |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
            |trace, program, references, meter| {
                let native = traced_native(trace, program, "sort");
                let (left, right, key) = (traced_body(program, "left"), traced_body(program, "right"),
                    traced_body(program, "key"));
                let call = &trace.calls[native];
                assert!(call.complete);
                assert!(call.targets.iter().any(|target| trace.contexts[*target].body == key
                    && trace.contexts[*target].entered_by == Some(EnteredBy::Call(native))));
                assert!(!call.results.iter().any(|result| matches!(result, CallResult::Body(_))),
                    "key returns feed only the comparison walk, never the sorted sequence");
                let [CallResult::NativeOutput(output)] = call.results.as_slice() else {
                    panic!("Sort owns one permutation of its original input");
                };
                let output = *output;
                assert!(trace.outputs[output].kind == NativeOutputKind::SortSequence {input_extent: 2});
                let mut expected = vec![left, right];
                expected.sort_unstable();
                for field in 0..2 {
                    let projected = trace.source_work(program, references, SourceWork::Emit {
                        source: ValueSource::NativeOutput(output), fields: vec![field], goal: 0,
                    }, meter).unwrap();
                    assert!(projected.complete);
                    assert_eq!(source_bodies(trace, program, projected.values, meter), expected,
                        "each sorted position may hold any original element");
                }
                assert!(trace.preflight_source(ValueSource::NativeOutput(output), program, references, meter).unwrap());
                for body in [left, right] {
                    assert!(trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some()));
                }
            },
        );
    }

    #[test]
    fn sort_written_key_comparison_enters_the_actual_cmp_row() {
        callback_native_trace(
            "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub weigh: Integer -> Integer",
            "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (host.weigh self.n) < other.n { Less } else { Greater } }\nkey: (() -> Integer) -> K = callback => K (callback ())\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | { [a, b] => (a (), b ()), _ => (0, 0) }",
            &[("echo", 7, 7), ("other", 9, 9), ("weigh", 9, 1), ("other", 9, 9), ("echo", 7, 7)],
            |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
            |trace, program, _, _| {
                let native = traced_native(trace, program, "sort");
                let key = traced_body(program, "key");
                let call = &trace.calls[native];
                assert!(call.complete);
                let tables = program.tables.borrow();
                let member = tables.dispatch.iter().position(|member| member.label == "cmp").unwrap();
                let row = tables.dispatch[member].rows.iter().position(|row|
                    matches!(row.receiver, ir::Type::Meaning {index, ..} if tables.meanings[index].label == "K")).unwrap();
                let ir::Implementation::Definition {index, ..} = tables.dispatch[member].rows[row].target else {
                    panic!("the key's written comparison row");
                };
                let written = program.definitions[index].unwrap();
                let entered = call.targets.iter().copied().filter(|target| trace.contexts[*target].body == written)
                    .collect::<Vec<_>>();
                assert_eq!(entered.len(), 2, "the written row enters once per actual receiver key");
                let spot = tables.dispatch[member].rows[row].receiver_spot.unwrap();
                let mut receivers = Vec::new();
                for entered in entered {
                    assert_eq!(trace.contexts[entered].entered_by, Some(EnteredBy::Call(native)));
                    for index in 0..2 {
                        let Some(Some(ArgumentSource::Sources(sources))) = trace.contexts[entered].arguments.get(index) else {
                            panic!("both keys reach the row");
                        };
                        assert!(sources.iter().all(|source| matches!(source,
                            ValueSource::Aggregate {kind: AggregateKind::Record, context, ..}
                                if trace.contexts[*context].body == key)),
                            "each operand is a key the actual key callback constructs");
                        assert_eq!(sources.len(), if index == spot {1} else {2},
                            "the receiver key is paired with every actual key");
                        if index == spot {receivers.push(sources[0]);}
                    }
                }
                assert!(receivers[0] != receivers[1], "each receiver is a distinct actual key");
                assert!(trace.calls.iter().any(|call| trace.contexts[call.context].body == written
                    && trace.contexts[call.context].entered_by.is_some() && call.complete
                    && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                        crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                            if tables.declarations[index].label == "weigh")),
                    "the written comparison body runs its actual host request");
                assert!(!trace.contexts.iter().any(|context| context.entered_by.is_some()
                    && program.receiver_adapters.iter().any(|adapter| adapter.body == context.body)),
                    "receiver-only adapter contexts remain unentered");
            },
        );
    }

    /// The definition body of `K`'s written `cmp` row.
    fn written_cmp_body(program: &crate::mir::Program, label: &str) -> (usize, usize) {
        let tables = program.tables.borrow();
        let member = tables.dispatch.iter().position(|member| member.label == "cmp").unwrap();
        let row = tables.dispatch[member].rows.iter().position(|row|
            matches!(row.receiver, ir::Type::Meaning {index, ..} if tables.meanings[index].label == label)).unwrap();
        let ir::Implementation::Definition {index, ..} = tables.dispatch[member].rows[row].target else {
            panic!("the written comparison row");
        };
        (program.definitions[index].unwrap(), tables.dispatch[member].rows[row].receiver_spot.unwrap())
    }

    const SORT_KEY_HOST: &str = "pub echo: Integer -> Integer\npub other: Integer -> Integer\npub weigh: Integer -> Integer";
    const SORT_KEY_HEADER: &str = "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (host.weigh self.n) < other.n { Less } else { Greater } }\n";

    #[test]
    fn sort_nested_field_written_cmp_enters_the_field_row() {
        let text = alloc::format!("{SORT_KEY_HEADER}type W: Ord {{ inner: K }}\nkey: (() -> Integer) -> W = callback => W (K (callback ()))\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | {{ [a, b] => (a (), b ()), _ => (0, 0) }}");
        callback_native_trace(
            SORT_KEY_HOST,
            &text,
            &[("echo", 7, 7), ("other", 9, 9), ("weigh", 9, 1), ("other", 9, 9), ("echo", 7, 7)],
            |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
            |trace, program, _, _| {
                let native = traced_native(trace, program, "sort");
                let key = traced_body(program, "key");
                let (written, spot) = written_cmp_body(program, "K");
                let call = &trace.calls[native];
                assert!(call.complete, "every comparison row the structural walk reaches is entered");
                let entered = call.targets.iter().copied().filter(|target| trace.contexts[*target].body == written)
                    .collect::<Vec<_>>();
                assert_eq!(entered.len(), 2, "the field's written row enters once per actual inner key");
                let mut receivers = Vec::new();
                for entered in entered {
                    assert_eq!(trace.contexts[entered].entered_by, Some(EnteredBy::Call(native)));
                    for index in 0..2 {
                        let Some(Some(ArgumentSource::Sources(sources))) = trace.contexts[entered].arguments.get(index) else {
                            panic!("both inner keys reach the row");
                        };
                        assert!(sources.iter().all(|source| matches!(source,
                            ValueSource::Aggregate {kind: AggregateKind::Record, context, ..}
                                if trace.contexts[*context].body == key)),
                            "each operand is the projected inner K the key callback constructs");
                        assert_eq!(sources.len(), if index == spot {1} else {2});
                        if index == spot {receivers.push(sources[0]);}
                    }
                }
                assert!(receivers[0] != receivers[1], "each receiver is a distinct actual inner key");
                let tables = program.tables.borrow();
                assert!(trace.calls.iter().any(|call| trace.contexts[call.context].body == written
                    && trace.contexts[call.context].entered_by.is_some() && call.complete
                    && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                        crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                            if tables.declarations[index].label == "weigh")),
                    "the nested written comparison runs its actual host request");
            },
        );
    }

    #[test]
    fn sort_unmodeled_reachable_cmp_is_incomplete() {
        // The walk reaches K's written row through sequence elements, which
        // the graph cannot place at a known field.
        let text = alloc::format!("{SORT_KEY_HEADER}type W: Ord {{ items: Vec<K> }}\nkey: (() -> Integer) -> W = callback => {{ items: Vec<K> = [K (callback ())]\nW items }}\noriginal: Vec<() -> Integer> = [left, right]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | {{ [a, b] => (a (), b ()), _ => (0, 0) }}");
        callback_native_trace(
            SORT_KEY_HOST,
            &text,
            &[("echo", 7, 7), ("other", 9, 9), ("weigh", 9, 1), ("other", 9, 9), ("echo", 7, 7)],
            |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(9), Value::Int(7)]),
            |trace, program, _, _| {
                let native = traced_native(trace, program, "sort");
                assert!(!trace.calls[native].complete,
                    "a reachable written comparison the graph does not enter never certifies the Sort");
            },
        );
    }

    #[test]
    fn sort_single_element_enters_no_comparison() {
        let text = alloc::format!("{SORT_KEY_HEADER}key: (() -> Integer) -> K = callback => K (callback ())\noriginal: Vec<() -> Integer> = [left]\nsorted: Vec<() -> Integer> = original | sort --by key\nsorted | {{ [a] => a (), _ => 0 }}");
        callback_native_trace(
            SORT_KEY_HOST,
            &text,
            &[("echo", 7, 7), ("echo", 7, 7)],
            |value| *value == Value::Int(7),
            |trace, program, _, _| {
                let native = traced_native(trace, program, "sort");
                let key = traced_body(program, "key");
                let (written, _) = written_cmp_body(program, "K");
                let call = &trace.calls[native];
                assert!(call.complete);
                assert!(call.targets.iter().any(|target| trace.contexts[*target].body == key),
                    "the single key is still computed");
                assert!(trace.contexts.iter().filter(|context| context.body == written)
                    .all(|context| context.entered_by.is_none()),
                    "a one-element merge performs no comparison");
            },
        );
    }

    #[test]
    fn len_of_callback_container_keeps_owner_without_entry() {
        callback_native_trace(
            "pub echo: Integer -> Integer",
            "use host\nleft: () -> Integer = _ => host.echo 7\noriginal: Vec<() -> Integer> = [left]\ncount: Natural = len original\n(count, original | { [a] => a (), _ => 0 })",
            &[("echo", 7, 7)],
            |value| matches!(value, Value::Tuple(values) if values.as_slice() == [Value::Int(1), Value::Int(7)]),
            |trace, program, _, _| {
                let left = traced_body(program, "left");
                let native = traced_native(trace, program, "len");
                let call = &trace.calls[native];
                assert!(call.complete && call.targets.is_empty() && call.results.is_empty(),
                    "len reads only the container extent");
                assert!(!trace.contexts.iter().any(|context| context.entered_by == Some(EnteredBy::Call(native))));
                assert!(trace.contexts.iter().any(|context| context.body == left
                    && matches!(context.entered_by, Some(EnteredBy::Call(call)) if call != native)),
                    "the container owner still reaches its later actual element call");
            },
        );
    }

    #[test]
    fn apply_supplied_callback_enters_actual_context() {
        callback_native_trace(
            "pub echo: Integer -> Integer",
            "use host\napply: (Integer -> Integer) -> Integer -> Integer = f x => f x\ncallback: Integer -> Integer = value => host.echo value\napply callback 7",
            &[("echo", 7, 7)],
            |value| *value == Value::Int(7),
            |trace, program, _, _| {
                let (apply, callback) = (traced_body(program, "apply"), traced_body(program, "callback"));
                let applied = trace.calls.iter().position(|call| call.site.0 == apply && matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(_), ..}))
                    .expect("apply calls its supplied callback value");
                let call = &trace.calls[applied];
                assert!(call.complete);
                assert!(trace.contexts[call.context].entered_by.is_some());
                assert!(call.targets.iter().any(|target| trace.contexts[*target].body == callback
                    && trace.contexts[*target].entered_by == Some(EnteredBy::Call(applied))),
                    "the supplied callback enters from the actual apply context");
            },
        );
    }

    #[test]
    fn active_map_output_retains_the_actual_mapper_returned_callback() {
        active_map_output(false, false);
    }
    #[test]
    fn active_map_keeps_distinct_nonprimitive_elements_and_callback_captures() {
        active_map_output(true, false);
    }
    #[test]
    fn active_map_chain_preserves_each_prior_element_and_latest_container_owner() {
        active_map_output(true, true);
    }
    fn active_map_output(distinct: bool, chain: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer\npub other: Integer -> Integer").unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(declarations,
            crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let text = if chain {
            "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\nmapper: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\nintermediate: [() -> Integer; 2] = [left, right] | map mapper\nmapper2: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\nmapped: [() -> Integer; 2] = intermediate | map mapper2\n(mapped, (mapped | { [a, b] => (a (), b ()), _ => (0, 0) }))"
        } else if distinct {
            "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\nmapper: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\nmapped: [() -> Integer; 2] = [left, right] | map mapper\n(mapped, (mapped | { [a, b] => (a (), b ()), _ => (0, 0) }))"
        } else {
            "use host\nmapper: Integer -> (() -> Integer) = value => (_ => host.echo value)\nmapped: [() -> Integer; 1] = [7] | map mapper\n(mapped, (mapped | { [callback] => callback (), _ => 0 }))"
        };
        let Outcome::Done(report) = source.line(text) else {panic!("original source publication");};
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let code = report.executable().unwrap();
        let definition = |name: &str| code.0.program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == name).unwrap();
        let mapper = definition(if chain {"mapper2"} else {"mapper"});
        let mapped = definition("mapped");
        let mut control = Machine::new(None);
        let outcome = control.run(&code.0.program);
        let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
            panic!("original downstream mapped callback: {outcome:?}");
        };
        assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "echo");
        assert_eq!(arguments, [Value::Int(7)]);
        let mut outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(7))));
        if distinct {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
                panic!("original second element callback: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "other");
            assert_eq!(arguments, [Value::Int(9)]);
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(9))));
        }
        let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {panic!("original callback completion");};
        if distinct {
            assert!(matches!(&values[1], Value::Tuple(values) if values.as_slice() == [Value::Int(7), Value::Int(9)]));
        } else {assert_eq!(values[1], Value::Int(7));}
        let Value::Seq(returned) = &values[0] else {panic!("actual mapped sequence");};
        let Value::Seq(stored) = control.globals().find(|(index, _)| *index == mapped).unwrap().1
            else {panic!("actual stored mapped sequence");};
        assert!(Rc::ptr_eq(returned, stored));
        assert_eq!(returned.len(), if distinct {2} else {1});
        let Value::Function(callback) = &returned[0] else {panic!("actual mapped closure");};
        let original = control.program().unwrap();
        for (index, value) in returned.iter().enumerate() {
            let Value::Function(value) = value else {panic!("actual mapped closure");};
            assert_eq!(value.body, callback.body);
            assert!(value.filled.is_empty());
            if distinct {
                let target = original.definitions[definition(if index == 0 {"left"} else {"right"})].unwrap();
                let [Value::Function(captured)] = value.captures.as_slice() else {panic!("original input capture");};
                if chain {
                    assert!(matches!(captured.captures.as_slice(), [Value::Function(leaf)] if leaf.body == target));
                } else {assert_eq!(captured.body, target);}
                if index == 1 {assert!(!Rc::ptr_eq(value, callback));}
            } else {assert!(matches!(value.captures.as_slice(), [Value::Int(7)]));}
        }
        let mapper_body = original.definitions[mapper].unwrap();
        assert!(original.bodies[mapper_body].blocks.iter().any(|block|
            block.statements.iter().any(|statement| matches!(statement,
                crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {body, captures, ..})
                    if *body == callback.body && captures.as_slice() == [crate::mir::Operand::Local(1)]))),
            "the mapper emits the exact callback with its original parameter capture");
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        assert_eq!(program.definitions[mapper], Some(mapper_body));
        assert_eq!(program.bodies[callback.body].node, original.bodies[callback.body].node);
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let roots = InputRoots {callables: Vec::new()};
        let mut trace = roots.calls_prepared(&prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let native = trace.calls.iter().rposition(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == "map")).unwrap();
        assert!(trace.calls[native].complete);
        assert!(trace.calls[native].targets.iter().any(|target| trace.contexts[*target].body == mapper_body));
        assert!(trace.call_preserves_global(program, &references, native, mapped, &meter).unwrap(),
            "known Map executes only its actual nonwriting mapper targets");
        trace.calls[native].complete = false;
        assert!(!trace.call_preserves_global(program, &references, native, mapped, &meter).unwrap());
        trace.calls[native].complete = true;
        {
            let mut writer = program.clone();
            writer.bodies[mapper_body].blocks[0].statements.push(crate::mir::Statement::Store {
                definition: mapped, value: crate::mir::Operand::Local(1),
            });
            assert!(!trace.call_preserves_global(&writer, &references, native, mapped, &meter).unwrap(),
                "mechanical Store in the actual active Map target blocks preservation");
        }
        assert!(trace.contexts.iter().any(|context| context.body == callback.body && context.entered_by.is_some()),
            "downstream sequence extraction enters the actual mapper-returned callback");
        if distinct {
            let output = trace.calls[native].results.iter().find_map(|result|
                if let CallResult::MappedOutput(index) = result {Some(*index)} else {None}).unwrap();
            assert!(matches!(trace.mapped_outputs[output].layout, MapLayout::Sequence(2)));
            assert!(trace.preflight_source(ValueSource::MappedOutput(output), program, &references, &meter).unwrap(),
                "the actual mapped node preflights original input and returned callback sources");
            if chain {
                let ValueSource::MappedOutput(prior) = trace.mapped_outputs[output].source else {
                    panic!("the second Map retains its prior container/result source");
                };
                assert_ne!(trace.mapped_outputs[prior].call, trace.mapped_outputs[output].call);
            }
            assert_eq!(trace.mapped_outputs[output].elements.iter().map(|element| element.index)
                .collect::<Vec<_>>(), [Some(0), Some(1)]);
            for field in 0..2 {
                let projected = trace.source_work(program, &references, SourceWork::Emit {
                    source: ValueSource::MappedOutput(output), fields: alloc::vec![field], goal: 0,
                }, &meter).unwrap();
                assert!(projected.complete && !projected.values.is_empty());
                let expected = program.definitions[definition(if field == 0 {"left"} else {"right"})].unwrap();
                for source in projected.values {
                    let view = trace.view_state(source, program, prepared.shapes(), &meter).unwrap().unwrap();
                    let ValueSource::Closure {context, block, statement} = view.source else {
                        panic!("actual mapper-created callback source");
                    };
                    let creator = trace.contexts[context].body;
                    let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {captures, ..}) =
                        &program.bodies[creator].blocks[block].statements[statement] else {unreachable!()};
                    let (captures, ready) = trace.sources(program, &references, OperandUse { default: None,
                        context, block, before: statement, operand: captures[0], fields: Vec::new(),
                    }, &meter).unwrap();
                    assert!(ready && !captures.is_empty());
                    for capture in captures {
                        let view = trace.view_state(capture, program, prepared.shapes(), &meter).unwrap().unwrap();
                        if chain {
                            let ValueSource::Closure {context, block, statement} = view.source else {
                                panic!("original prior mapper result source");
                            };
                            let creator = trace.contexts[context].body;
                            let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {captures, ..}) =
                                &program.bodies[creator].blocks[block].statements[statement] else {unreachable!()};
                            let (leaves, ready) = trace.sources(program, &references, OperandUse { default: None,
                                context, block, before: statement, operand: captures[0], fields: Vec::new(),
                            }, &meter).unwrap();
                            assert!(ready && !leaves.is_empty());
                            for leaf in leaves {
                                let view = trace.view_state(leaf, program, prepared.shapes(), &meter).unwrap().unwrap();
                                assert_eq!(trace.view_body(&view, program).unwrap(), expected,
                                    "each mapped chain projection retains its own original callback");
                            }
                        } else {
                            assert_eq!(trace.view_body(&view, program).unwrap(), expected,
                                "element projection preserves its own original callback capture");
                        }
                    }
                }
            }
        }
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (returned, complete) = trace.return_fields(program, &references, main, &[0], &meter).unwrap();
        assert!(complete && !returned.is_empty(), "known mapped collection result is ready independently of its later Host reply");
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn active_map_repeat_shares_proof_authority_without_sharing_runtime_closures() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        let code = Executable::check_source(
            "use host\ntype Input { items: [Maybe<Integer>; 2] }\nmapper: Maybe<Integer> -> (() -> Integer) = value => (_ => { value | { Just n => host.echo n, Nothing => host.echo 7 } })\ninput = Input\nmapped: [() -> Integer; 2] = input.items | map mapper\n(mapped, (mapped | { [a, b] => (a (), b ()), _ => (0, 0) }))",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let mut control = Machine::new(None);
        let mut outcome = control.run(&code.0.program);
        for _ in 0..2 {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
                panic!("each actual repeated callback executes: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "echo");
            assert_eq!(arguments, [Value::Int(7)]);
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(7))));
        }
        let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {panic!("original repeated completion");};
        assert!(matches!(&values[1], Value::Tuple(values) if values.as_slice() == [Value::Int(7), Value::Int(7)]));
        let Value::Seq(values) = &values[0] else {panic!("actual mapped sequence");};
        let [Value::Function(left), Value::Function(right)] = values.as_slice() else {panic!("two actual mapped callbacks");};
        assert_eq!(left.body, right.body);
        assert!(!Rc::ptr_eq(left, right), "two invocations construct distinct original runtime closures");
        for callback in [left, right] {
            assert!(matches!(callback.captures.as_slice(), [Value::Record(value)] if value.constructor == 1 && value.fields.is_empty()));
        }
        let original = control.program().unwrap();
        assert!(original.bodies.iter().flat_map(|body| &body.blocks)
            .flat_map(|block| &block.statements).any(|statement| matches!(statement,
                crate::mir::Statement::Assign(_, crate::mir::Rvalue::Repeat {length: crate::mir::Length::Fixed(2), ..}))),
            "the original input is an actual emitted positive Repeat");
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        assert_eq!(program.bodies[left.body].node, original.bodies[left.body].node);
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let native = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == "map")).unwrap();
        let (default, evidence) = trace.calls.iter().enumerate().find_map(|(index, call)|
            call.results.iter().find_map(|result| if let CallResult::DefaultLeaf(source) = result {
                Some((index, source.evidence))
            } else {None})).expect("actual Derived Default call-owned leaf");
        let default = &trace.calls[default];
        let meanings = &trace.contexts[default.context].meanings.0;
        let proof = Rc::new(RunMeter::new(RunLimits::default()));
        assert_eq!(crate::vm::admission::default_leaf_output(program, prepared.shapes(),
            default.site, meanings, &default.shape, prepared.prelude(), Rc::clone(&proof), Some(&prepared))
            .unwrap(), Some(evidence));
        let used = proof.charges();
        assert!(used.nodes > 0 && used.edges > 0 && used.work > 0);
        let exact = RunLimits {nodes: used.nodes, edges: used.edges, members: used.members, work: used.work};
        let fuel = control.charged();
        let physical = control.program().unwrap() as *const crate::mir::Program;
        let globals = control.globals().map(|(index, value)| (index, value as *const Value)).collect::<Vec<_>>();
        for (bound, zero) in [(None, false), (Some(RunBound::Nodes), true),
            (Some(RunBound::Edges), true), (Some(RunBound::Work), true),
            (Some(RunBound::Nodes), false), (Some(RunBound::Edges), false), (Some(RunBound::Work), false)] {
            let mut limits = exact;
            match bound {
                Some(RunBound::Nodes) => limits.nodes = if zero {0} else {used.nodes - 1},
                Some(RunBound::Edges) => limits.edges = if zero {0} else {used.edges - 1},
                Some(RunBound::Work) => limits.work = if zero {0} else {used.work - 1},
                _ => (),
            }
            let attempt = Rc::new(RunMeter::new(limits));
            let result = crate::vm::admission::default_leaf_output(program, prepared.shapes(),
                default.site, meanings, &default.shape, prepared.prelude(), Rc::clone(&attempt), Some(&prepared));
            if let Some(expected) = bound {
                assert!(matches!(result, Err(RunError::LimitExceeded {bound, ..}) if bound == expected));
            } else {
                assert_eq!(result.unwrap(), Some(evidence));
                assert_eq!(attempt.charges(), used);
            }
            assert_eq!(control.charged(), fuel);
            assert!(core::ptr::eq(control.program().unwrap(), physical));
            assert_eq!(control.globals().map(|(index, value)| (index, value as *const Value))
                .collect::<Vec<_>>(), globals);
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
        }
        assert!(trace.calls[native].complete);
        let output = trace.calls[native].results.iter().find_map(|result|
            if let CallResult::MappedOutput(index) = result {Some(*index)} else {None}).unwrap();
        assert!(matches!(trace.mapped_outputs[output].layout, MapLayout::Sequence(2)));
        assert_eq!(trace.mapped_outputs[output].elements.len(), 1);
        assert_eq!(trace.mapped_outputs[output].elements[0].index, None);
        for field in 0..2 {
            let sources = trace.source_work(program, &references, SourceWork::Emit {
                source: ValueSource::MappedOutput(output), fields: alloc::vec![field], goal: 0,
            }, &meter).unwrap();
            assert!(sources.complete && !sources.values.is_empty());
            for source in sources.values {
                let view = trace.view_state(source, program, prepared.shapes(), &meter).unwrap().unwrap();
                assert_eq!(trace.view_body(&view, program).unwrap(), left.body);
            }
        }
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (sources, ready) = trace.return_fields(program, &references, main, &[0], &meter).unwrap();
        assert!(ready && !sources.is_empty());
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn receiver_preflight_follows_an_actual_closure_capture_into_mapped_results() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        declarations.module("methods", "pub type M { pub saved: () -> [() -> Integer; 1] }\nimpl M { op: (self: Self) -> Integer }").unwrap();
        let code = Executable::check_source(
            "use host\nuse methods\nwrapper = _ => {\nmapper: Integer -> (() -> Integer) = value => (_ => host.echo value)\nmapped: [() -> Integer; 1] = [7] | map mapper\nsaved = _ => mapped\nreceiver = methods.M saved\n(saved, receiver.op)\n}\nwrapper ()",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let mut control = Machine::new(None);
        let outcome = control.run(&code.0.program);
        let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = outcome else {
            panic!("original receiver invocation: {outcome:?}");
        };
        assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "op");
        let [Value::Record(receiver)] = arguments.as_slice() else {panic!("original declared receiver");};
        let [Value::Function(saved)] = receiver.fields.as_slice() else {panic!("actual saved callable field");};
        let [Value::Seq(mapped)] = saved.captures.as_slice() else {panic!("actual whole mapped collection capture");};
        let [Value::Function(callback)] = mapped.as_slice() else {panic!("actual mapped callback");};
        assert!(matches!(callback.captures.as_slice(), [Value::Int(7)]));
        let saved = Rc::clone(saved);
        let original_node = control.program().unwrap().bodies[saved.body].node;
        let Outcome::Done(Ok(Value::Tuple(values))) = control.reply(&code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(7)))) else {panic!("original receiver completion");};
        assert_eq!(values[1], Value::Int(7));
        assert!(matches!(&values[0], Value::Function(value) if Rc::ptr_eq(value, &saved)));
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        assert_eq!(program.bodies[saved.body].node, original_node);
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        assert!(trace.calls.iter().any(|call| call.complete
            && trace.contexts[call.context].entered_by.is_some()
            && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                    if program.tables.borrow().declarations[index].label == "op")),
            "actual full receiver admission reaches its original declared operation");
        let mut found = false;
        for context in 0..trace.contexts.len() {
            let body = trace.contexts[context].body;
            for (block, value) in program.bodies[body].blocks.iter().enumerate() {
                for (statement, value) in value.statements.iter().enumerate() {
                    let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {body, captures, ..}) = value else {continue;};
                    if *body != saved.body {continue;}
                    assert_eq!(captures.len(), 1);
                    let (sources, ready) = trace.sources(program, &references, OperandUse { default: None,
                        context, block, before: statement, operand: captures[0], fields: Vec::new(),
                    }, &meter).unwrap();
                    assert!(ready && !sources.is_empty());
                    assert!(sources.iter().all(|source| matches!(source, ValueSource::MappedOutput(_))));
                    assert!(trace.preflight_source(ValueSource::Closure {context, block, statement},
                        program, &references, &meter).unwrap(),
                        "the original callable capture is traversed through mapped element results");
                    found = true;
                }
            }
        }
        assert!(found);
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn retained_expanded_record_default_keeps_its_literal_child_source() {
        let (machine, values, shapes) = stored_callback_fixture(
            "type Holder: Default { value: Vec<Integer> }\nwrapper: () -> Holder = _ => Holder.default\n(wrapper, ())",
            crate::decl::Declarations::new());
        let Value::Function(function) = &values[0] else {panic!("actual retained wrapper");};
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let holder = tables.meanings.iter().position(|meaning| meaning.label == "Holder").unwrap();
        let expected = ir::Type::Function {parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {index: holder, arguments: Vec::new()})};
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut roots = InputRoots::collect(&values[0], &expected, &tables, &prelude, Rc::clone(&meter)).unwrap();
        drop(tables);
        roots.closure_parts(program, &shapes, &prelude, Rc::clone(&meter)).unwrap();
        let references = crate::vm::admission::program_references(program, &shapes,
            &[function.body], Rc::clone(&meter)).unwrap();
        let fuel = machine.charged();
        let trace = roots.calls(program, &shapes, &references, &machine, Rc::clone(&meter)).unwrap();
        let (index, call) = trace.calls.iter().enumerate().find(|(_, call)| {
            let crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..} =
                program.bodies[call.site.0].blocks[call.site.1].terminator else {return false;};
            crate::vm::admission::native_default(program, declaration, Rc::clone(&meter)).unwrap()
        }).expect("the original record expansion emits a literal native child");
        assert!(call.complete);
        assert!(call.results.iter().any(|result| matches!(result, CallResult::DefaultLeaf(source)
            if source.call == index && source.evidence.leaf == crate::vm::admission::DefaultLeaf::Sequence)));
        assert!(call.targets.is_empty());
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn actual_composite_default_written_siblings_share_the_stored_initializer_value() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        let code = Executable::check_source(
            "use host\ntype Token: Default { callback: () -> Integer }\nimpl Token: Default { default = { seed = 7\nSelf { callback: (_ => host.echo seed) } } }\ntype Holder: Default { left: Token, right: Token }\nvalue: Holder = Holder\nfresh = value.default\n(fresh, (fresh.left.callback (), fresh.right.callback ()))",
            declarations, Vec::new(), crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let mut control = Machine::new(None);
        let mut outcome = control.run(&code.0.program);
        for _ in 0..2 {
            let Outcome::Request(crate::embed::Request::Call {declaration, arguments, environment}) = outcome else {
                panic!("ordinary written sibling callback: {outcome:?}");
            };
            assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "echo");
            assert_eq!(arguments, [Value::Int(7)]);
            assert!(environment.is_empty());
            outcome = control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(7))));
        }
        let Outcome::Done(Ok(Value::Tuple(returned))) = outcome else {panic!("both original callbacks complete");};
        assert!(matches!(&returned[1], Value::Tuple(values) if values.as_slice() == [Value::Int(7), Value::Int(7)]));
        let Value::Record(holder) = &returned[0] else {panic!("actual Holder result");};
        let callback = |field: usize| {
            let Value::Record(token) = &holder.fields[field] else {panic!("actual written Token");};
            let Value::Function(callback) = &token.fields[0] else {panic!("actual written callback");};
            callback
        };
        let left = callback(0);
        let right = callback(1);
        assert_eq!(left.body, right.body);
        assert_eq!(left.captures.as_slice(), [Value::Int(7)]);
        assert_eq!(right.captures.as_slice(), [Value::Int(7)]);
        // `value: Holder = Holder` reads the unset `Token.default` global first: the VM
        // runs its initializer once and stores it, then the Derived walk's written rows
        // return that stored value. Both siblings therefore hold one closure.
        assert!(Rc::ptr_eq(left, right), "same-typed written siblings share the stored initializer value");
        let fuel = control.charged();
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None, true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(&prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let written = program.tables.borrow().definitions.iter().position(|definition| definition.label == "default").unwrap();
        assert!(program.definitions[written].is_none(), "written Token.default is a value member");
        let initializer = program.globals[written].expect("unset value member has an initializer body");
        let root = trace.defaults.iter().enumerate().find_map(|(index, part)|
            (part.parent.is_none() && matches!(&part.schema.0[0], ir::Type::Meaning {index, ..}
                if program.tables.borrow().meanings[*index].label == "Holder")).then_some(index)).unwrap();
        assert!(trace.defaults[root].complete && trace.defaults[root].source_complete);
        let call = trace.defaults[root].call;
        let site = trace.calls[call].site;
        assert!(matches!(&program.bodies[site.0].blocks[site.1].terminator, crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Derived {kind: crate::ir::Derived::Default, ..}, ..}));
        let first_read = program.bodies[site.0].blocks[site.1].statements.iter().position(|statement| matches!(statement,
            crate::mir::Statement::Assign(_, crate::mir::Rvalue::Use(crate::mir::Operand::Global(definition))) if *definition == written));
        assert!(first_read.is_some(), "the record expansion reads the global before the Derived call");
        let main = trace.calls[call].context;
        assert_eq!(trace.contexts[main].body, program.main);
        let children = trace.defaults[root].children.clone();
        assert_eq!(children.len(), 2);
        assert!(crate::vm::admission::types_equal(&trace.defaults[children[0]].schema.0[0],
            &trace.defaults[children[1]].schema.0[0], &meter).unwrap());
        for &child in &children {
            assert_eq!(trace.defaults[child].parent, Some(root));
            assert_eq!(trace.defaults[child].call, call);
            assert_eq!(trace.defaults[child].global, Some(written));
            assert!(!trace.defaults[child].initializer_used, "an initialized slot answers each occurrence");
        }
        let entered: Vec<usize> = trace.contexts.iter().enumerate()
            .filter(|(_, context)| context.body == initializer && context.entered_by.is_some())
            .map(|(index, _)| index).collect();
        assert_eq!(entered.len(), 1, "the actual initializer runs exactly once");
        let creator = entered[0];
        assert_eq!(trace.contexts[creator].entered_by, Some(EnteredBy::Global(main)));
        assert!(trace.calls[call].targets.iter().all(|&target| trace.contexts[target].body != initializer),
            "the Derived walk returns the stored value without entering the initializer");
        for field in [0, 1] {
            let projected = trace.source_work(program, &references, SourceWork::Emit {
                source: ValueSource::DefaultPart(root), fields: alloc::vec![0, field], goal: 0,
            }, &meter).unwrap();
            assert!(projected.complete && !projected.values.is_empty());
            for source in projected.values {
                let view = trace.view_state(source, program, prepared.shapes(), &meter).unwrap().unwrap();
                let ValueSource::Closure {context, block, statement} = view.source else {panic!("actual written callback creator");};
                assert_eq!(context, creator, "each field resolves to the single actual initializer run");
                assert_eq!(trace.view_body(&view, program).unwrap(), left.body);
                let crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {captures, ..}) =
                    &program.bodies[initializer].blocks[block].statements[statement] else {unreachable!()};
                assert_eq!(captures.len(), 1);
                let (captured, ready) = trace.sources(program, &references, OperandUse {default: None,
                    context, block, before: statement, operand: captures[0], fields: Vec::new()}, &meter).unwrap();
                assert!(ready && !captured.is_empty());
                assert!(captured.iter().all(|source| matches!(source, ValueSource::Value(Value::Int(7)))));
            }
        }
        assert_eq!(control.charged(), fuel);
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn written_default_global_read_on_one_switch_arm_stays_conservative() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer\npub flag: () -> Bool").unwrap();
        let code = Executable::check_source(
            "use host\ntype Token: Default { callback: () -> Integer }\nimpl Token: Default { default = { seed = 7\nSelf { callback: (_ => host.echo seed) } } }\ntype Holder: Default { left: Token, right: Token }\nflag = host.flag ()\nother = Token { callback: (_ => 1) }\nvalue: Holder = if flag { Holder } else { Holder { left: other, right: other } }\nfresh = value.default\n(fresh, (fresh.left.callback (), fresh.right.callback ()))",
            declarations, Vec::new(), crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None, true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let trace = InputRoots {callables: Vec::new()}.calls_prepared(&prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let written = program.tables.borrow().definitions.iter().position(|definition| definition.label == "default").unwrap();
        let reads = |block: &crate::mir::Block| block.statements.iter().any(|statement| matches!(statement,
            crate::mir::Statement::Assign(_, crate::mir::Rvalue::Use(crate::mir::Operand::Global(definition))) if *definition == written));
        let root = trace.defaults.iter().position(|part| part.parent.is_none() && matches!(&part.schema.0[0],
            ir::Type::Meaning {index, ..} if program.tables.borrow().meanings[*index].label == "Holder")).unwrap();
        let site = trace.calls[trace.defaults[root].call].site;
        let blocks = &program.bodies[site.0].blocks;
        assert!(!reads(&blocks[site.1]), "the Derived site block itself does not read the global");
        // Exactly one Goto arm into the Derived site reads the global; the other
        // reaches it from a Switch that does not, so the slot may still be unset.
        let arms: Vec<bool> = blocks.iter().filter(|block| matches!(block.terminator,
            crate::mir::Terminator::Goto(target) if target == site.1)).map(reads).collect();
        assert_eq!(arms.len(), 2);
        assert_eq!(arms.iter().filter(|read| **read).count(), 1);
        assert!(blocks.iter().any(|block| matches!(block.terminator, crate::mir::Terminator::Switch {..})));
        for &child in &trace.defaults[root].children {
            assert_eq!(trace.defaults[child].global, Some(written));
            assert!(trace.defaults[child].initializer_used, "the unread arm still enters the unset initializer");
            assert!(!trace.defaults[child].source_complete, "a read on one arm does not dominate the Derived site");
        }
        assert!(!trace.defaults[root].source_complete);
    }

    #[test]
    fn actual_composite_default_children_keep_native_consumers_and_proof_bounds() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer\npub keep: Integer -> Bool").unwrap();
        let code = Executable::check_source(
            "use host\ntype Holder: Default { xs: Vec<Integer>, none: Maybe<Integer> }\nmapper: Integer -> String = n => { _ = host.echo n\n\"unused\" }\npredicate: Integer -> Bool = n => host.keep n\ncontinuation: Integer -> Maybe<Bool> = n => { _ = host.echo n\nNothing }\nvalue: Holder = Holder\nfresh = value.default\nmapped = fresh.xs | map mapper\nfiltered = fresh.xs | filter predicate\nchained = Maybe.then continuation fresh.none\n(mapped, filtered, chained)",
            declarations, Vec::new(), crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let definition = |label: &str| code.0.program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == label).unwrap();
        let mut control = Machine::new(None);
        let outcome = control.run(&code.0.program);
        let Outcome::Done(Ok(Value::Tuple(returned))) = outcome else {
            panic!("original empty/inactive children never enter their Host-bearing callbacks: {outcome:?}");
        };
        assert!(matches!(returned.as_slice(), [Value::Seq(a), Value::Seq(b), Value::Record(c)]
            if a.is_empty() && b.is_empty() && c.constructor == 1 && c.fields.is_empty()));
        let Value::Record(fresh) = control.globals().find(|(index, _)| *index == definition("fresh")).unwrap().1 else {panic!("actual root result");};
        assert!(matches!((&fresh.fields[1], &returned[2]), (Value::Record(a), Value::Record(b)) if Rc::ptr_eq(a, b)));
        let original_fuel = control.charged();
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None, true, Rc::clone(&setup)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&setup)).unwrap();
        let measured = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(&prepared, &references, &machine, Rc::clone(&measured)).unwrap();
        let used = measured.charges();
        let root = trace.calls.iter().enumerate().find_map(|(index, call)| {
            matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Derived {kind: crate::ir::Derived::Default,
                    ty: ir::Type::Meaning {index, ..}}, ..} if program.tables.borrow().meanings[*index].label == "Holder")
                .then_some(index)
        }).expect("actual main contains the source value-member Derived root");
        assert!(trace.calls[root].complete);
        assert!(trace.contexts[trace.calls[root].context].entered_by.is_some());
        for label in ["mapper", "predicate", "continuation"] {
            let body = program.definitions[definition(label)].unwrap();
            assert!(trace.contexts.iter().any(|context| context.body == body));
            assert!(trace.contexts.iter().filter(|context| context.body == body).all(|context| context.entered_by.is_none()));
        }
        for label in ["map", "filter", "then"] {
            let call = trace.calls.iter().find(|call| matches!(
                program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..}
                    if program.tables.borrow().declarations[declaration].label == label)).unwrap();
            assert!(call.complete && call.targets.is_empty(), "known root child drives {label} without callback entry");
            assert!(!call.results.is_empty());
        }
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        for field in 0..3 {
            let (sources, ready) = trace.return_fields(program, &references, main, &[field], &setup).unwrap();
            assert!(ready && !sources.is_empty());
            for source in sources {
                assert!(trace.preflight_source(source, program, &references, &setup).unwrap());
                let leaf = match source {
                    ValueSource::MappedOutput(index) => trace.mapped_outputs[index].source,
                    ValueSource::NativeOutput(index) => trace.outputs[index].source,
                    _ => panic!("actual selected native result owner"),
                };
                let ValueSource::DefaultLeaf(leaf) = leaf else {panic!("original child producer");};
                assert_eq!(leaf.call, root);
                let part = leaf.part.expect("child schema belongs to its occurrence, not the whole Holder result");
                assert!(trace.defaults[part].parent.is_some());
            }
        }
        trace.calls[root].complete = false;
        let (known, ready) = trace.return_fields(program, &references, main, &[0], &setup).unwrap();
        assert!(!known.is_empty() && !ready, "known child sources survive a pending producing root");
        for source in known {assert!(!trace.preflight_source(source, program, &references, &setup).unwrap());}
        trace.calls[root].complete = true;
        let exact = RunLimits {nodes: used.nodes, edges: used.edges, members: used.members, work: used.work};
        let proof = Rc::new(RunMeter::new(exact));
        let exact_trace = InputRoots {callables: Vec::new()}.calls_prepared(&prepared, &references, &machine, Rc::clone(&proof)).unwrap();
        assert_eq!(proof.charges(), used);
        assert_eq!(exact_trace.calls.len(), trace.calls.len());
        drop(exact_trace);
        for (limits, bound) in [
            (RunLimits {nodes: 0, ..exact}, RunBound::Nodes),
            (RunLimits {nodes: exact.nodes - 1, ..exact}, RunBound::Nodes),
            (RunLimits {edges: 0, ..exact}, RunBound::Edges),
            (RunLimits {edges: exact.edges - 1, ..exact}, RunBound::Edges),
            (RunLimits {members: 0, ..exact}, RunBound::Members),
            (RunLimits {members: exact.members - 1, ..exact}, RunBound::Members),
            (RunLimits {work: 0, ..exact}, RunBound::Work),
            (RunLimits {work: exact.work - 1, ..exact}, RunBound::Work),
        ] {
            assert!(matches!(InputRoots {callables: Vec::new()}.calls_prepared(&prepared, &references, &machine,
                Rc::new(RunMeter::new(limits))), Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound));
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
            assert_eq!(control.charged(), original_fuel);
        }
    }

    #[test]
    fn native_empty_default_retains_ready_whole_mapped_output_and_producer() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        let code = Executable::check_source(
            "use host\nmapper: Integer -> Integer = value => host.echo value\ninput: Vec<Integer> = Vec.default\ninput | map mapper",
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program, prepared.shapes(),
            &[program.main], crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let producer = trace.calls.iter().enumerate().find_map(|(index, call)| {
            let crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..} =
                program.bodies[call.site.0].blocks[call.site.1].terminator else {return None;};
            crate::vm::admission::native_default(program, declaration, Rc::clone(&meter)).unwrap()
                .then_some(index)
        }).unwrap();
        assert!(trace.calls[producer].complete);
        assert!(trace.calls[producer].results.iter().any(|result| matches!(result,
            CallResult::DefaultLeaf(source) if source.call == producer
                && source.evidence.leaf == crate::vm::admission::DefaultLeaf::Sequence)));
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (returned, ready) = trace.return_fields(program, &references, main, &[], &meter).unwrap();
        assert!(ready && !returned.is_empty());
        for source in returned {
            let ValueSource::MappedOutput(index) = source else {panic!("actual empty mapped container");};
            let output = &trace.mapped_outputs[index];
            assert!(output.layout == MapLayout::Sequence(0));
            assert!(output.elements.is_empty());
            assert!(trace.calls[output.call].complete && trace.calls[output.call].targets.is_empty());
            assert!(matches!(output.source, ValueSource::DefaultLeaf(source) if source.call == producer));
            assert!(trace.preflight_source(source, program, &references, &meter).unwrap());
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn inactive_map_from_an_actual_default_leaf_preserves_constructor_and_owner() {
        inactive_default_leaf(false);
    }
    #[test]
    fn inactive_default_leaf_chain_preserves_first_input_and_latest_result() {
        inactive_default_leaf(true);
    }
    fn inactive_default_leaf(chain: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        let final_mapping = if chain {
            "intermediate: Maybe<String> = input.value | map mapper\nmapper2: String -> Maybe<Bool> = _ => Nothing\nmapped: Maybe<Bool> = Maybe.then mapper2 intermediate"
        } else {"mapped: Maybe<String> = input.value | map mapper"};
        let text = alloc::format!("use host\ntype Input {{ value: Maybe<Integer> }}\nmapper: Integer -> String = value => {{ _ = host.echo value\n\"unused\" }}\ninput = Input\n{final_mapping}\nmapped");
        let code = Executable::check_source(&text,
            declarations, Vec::new(), crate::check::Options::default(),
            Limits::default(), ProducerLimits::default()).unwrap();
        let definition = |label: &str| code.0.program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == label).unwrap();
        let input = definition("input");
        let mapper = definition("mapper");
        let mut control = Machine::new(None);
        let outcome = control.run(&code.0.program);
        let Outcome::Done(Ok(Value::Record(mapped))) = outcome else {
            panic!("original Nothing input must skip mapper and Host: {outcome:?}");
        };
        assert_eq!(mapped.constructor, 1);
        assert!(mapped.fields.is_empty());
        let Value::Record(input) = control.globals().find(|(index, _)| *index == input).unwrap().1 else {panic!("actual Input");};
        assert!(matches!(input.fields.as_slice(), [Value::Record(value)] if Rc::ptr_eq(value, &mapped)));
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, &code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let mut trace = InputRoots {callables: Vec::new()}.calls_prepared(
            &prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let native = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == if chain {"then"} else {"map"})).unwrap();
        assert!(trace.calls.iter().any(|call| call.results.iter().any(|result|
            matches!(result, CallResult::DefaultLeaf(source) if matches!(source.evidence.leaf,
                crate::vm::admission::DefaultLeaf::Record {constructor: 1, ..})))),
            "the actual input originates at an authenticated no-child Default call");
        let mapper = program.definitions[mapper].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == mapper));
        assert!(trace.contexts.iter().filter(|context| context.body == mapper)
            .all(|context| context.entered_by.is_none()));
        if chain {
            let mapper2 = program.definitions[definition("mapper2")].unwrap();
            assert!(trace.contexts.iter().any(|context| context.body == mapper2));
            assert!(trace.contexts.iter().filter(|context| context.body == mapper2)
                .all(|context| context.entered_by.is_none()));
        }
        assert!(trace.calls[native].targets.is_empty());
        assert!(trace.calls[native].complete, "known Nothing leaf input is complete without invoking mapper");
        let output = trace.calls[native].results.iter().find_map(|result|
            if let CallResult::NativeOutput(index) = result {Some(*index)} else {None}).unwrap();
        assert!(matches!(trace.outputs[output].source, ValueSource::DefaultLeaf(_)),
            "native passthrough retains the actual Default producer owner");
        if chain {assert_ne!(trace.outputs[output].origin, trace.outputs[output].call);}

        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (returned, ready) = trace.return_fields(program, &references, main, &[], &meter).unwrap();
        assert!(ready && returned.iter().any(|source| matches!(source,
            ValueSource::NativeOutput(index) if *index == output)));
        let expected = crate::vm::admission::copy_type(trace.calls[native].shape.result(), Rc::clone(&meter)).unwrap();
        assert!(trace.retain_callable_parts(program, &references, expected,
            CallableParts::Return(main), &meter).unwrap(),
            "post-native-unwrapping leaf retention validates the changed phantom result schema");
        assert!(trace.preflight_source(ValueSource::NativeOutput(output), program, &references, &meter).unwrap());
        let ValueSource::DefaultLeaf(producer) = trace.outputs[output].source else {unreachable!()};
        let complete = trace.calls[producer.call].complete;
        trace.calls[producer.call].complete = false;
        assert!(!trace.preflight_source(ValueSource::NativeOutput(output), program, &references, &meter).unwrap());
        trace.calls[producer.call].complete = complete;
        let complete = trace.calls[native].complete;
        trace.calls[native].complete = false;
        assert!(!trace.preflight_source(ValueSource::NativeOutput(output), program, &references, &meter).unwrap());
        trace.calls[native].complete = complete;

        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn inactive_map_preserves_error_callback_output_and_downstream_authority() {
        inactive_native_callback_output(false, false);
    }
    #[test]
    fn inactive_then_preserves_error_callback_output_and_downstream_authority() {
        inactive_native_callback_output(true, false);
    }
    #[test]
    fn inactive_native_output_chain_retains_first_source_and_latest_owner() {
        inactive_native_callback_output(false, true);
    }
    fn inactive_native_callback_output(then: bool, chain: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: Integer -> Integer").unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(declarations,
            crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
        let mapper = if then {
            "mapper: Integer -> Result<String, () -> Integer> = value => Ok \"unused\""
        } else {"mapper: Integer -> String = value => \"unused\""};
        let operation = if then {"Result.then mapper input"} else {"input | map mapper"};
        let mapped = if chain {
            alloc::format!("intermediate: Result<String, () -> Integer> = {operation}\nmapper2: String -> Result<Integer, () -> Integer> = value => Ok 99\nmapped: Result<Integer, () -> Integer> = Result.then mapper2 intermediate")
        } else {
            alloc::format!("mapped: Result<String, () -> Integer> = {operation}")
        };
        let text = alloc::format!("use host\nerror: () -> Integer = _ => host.echo 7\n{mapper}\ninput: Result<Integer, () -> Integer> = Err error\n{mapped}\n(mapped, (mapped | {{ Err callback => callback (), Ok _ => 0 }}))");
        let Outcome::Done(report) = source.line(&text) else {panic!("original source publication");};
        let report = report.unwrap();
        assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
        let code = report.executable().unwrap();
        let definition = |name: &str| code.0.program.tables.borrow().definitions.iter()
            .position(|definition| definition.label == name).unwrap();
        let error = definition("error");
        let mapper = definition("mapper");
        let input = definition("input");
        let mapped = definition("mapped");
        let mut control = Machine::new(None);
        let Outcome::Request(crate::embed::Request::Call {declaration, arguments, ..}) = control.run(&code.0.program) else {
            panic!("original downstream error callback executes");
        };
        assert_eq!(code.0.program.tables.borrow().declarations[declaration].label, "echo");
        assert_eq!(arguments, [Value::Int(7)]);
        let Outcome::Done(Ok(Value::Tuple(values))) = control.reply(&code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(7)))) else {panic!("original callback completion");};
        assert_eq!(values[1], Value::Int(7));
        let globals = |index| control.globals().find(|(definition, _)| *definition == index).unwrap().1;
        let (Value::Record(original), Value::Record(result), Value::Record(returned)) =
            (globals(input), globals(mapped), &values[0]) else {panic!("actual Result records");};
        assert_eq!(result.constructor, 1);
        assert!(Rc::ptr_eq(original, result) && Rc::ptr_eq(result, returned),
            "inactive native returns the original physical Err record");
        assert!(matches!(result.fields.as_slice(), [Value::Function(callback)]
            if callback.body == control.program().unwrap().definitions[error].unwrap()));
        let machine = Machine::new(None);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(&machine, code, &[], None,
            true, Rc::clone(&meter)).unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(program,
            prepared.shapes(), &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog, Rc::clone(&meter)).unwrap();
        let roots = InputRoots {callables: Vec::new()};
        let mut trace = roots.calls_prepared(&prepared, &references, &machine, Rc::clone(&meter)).unwrap();
        let native = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == if then || chain {"then"} else {"map"})).unwrap();
        let native_index = native;
        let native = &trace.calls[native];
        assert!(native.complete, "the known inactive input has no unresolved callback application");
        assert!(matches!(native.shape.parameters().get(1), Some(ir::Type::Meaning {arguments, ..})
            if matches!(arguments.first(), Some(ir::Type::Meaning {index, ..}) if Some(*index) == if chain {prepared.prelude().string} else {prepared.prelude().integer})));
        assert!(matches!(native.shape.result(), ir::Type::Meaning {arguments, ..}
            if matches!(arguments.first(), Some(ir::Type::Meaning {index, ..}) if Some(*index) == if chain {prepared.prelude().integer} else {prepared.prelude().string})),
            "only the unused success branch changes type");
        if chain {
            let mapper2 = program.definitions[definition("mapper2")].unwrap();
            assert!(trace.contexts.iter().any(|context| context.body == mapper2));
            assert!(trace.contexts.iter().filter(|context| context.body == mapper2)
                .all(|context| context.entered_by.is_none()));
        }
        let mapper = program.definitions[mapper].unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == mapper));
        assert!(trace.contexts.iter().filter(|context| context.body == mapper)
            .all(|context| context.entered_by.is_none()));
        assert!(trace.contexts.iter().any(|context| context.body == program.definitions[error].unwrap()
            && context.entered_by.is_some()),
            "downstream extraction enters the actual unchanged error callback");
        let main = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
        let (returned, ready) = trace.return_fields(program, &references, main, &[0], &meter).unwrap();
        let owners = returned.iter().filter_map(|source| match source {
            ValueSource::NativeOutput(index) => Some(trace.outputs[*index].call),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(ready && !returned.is_empty(),
            "known Err readiness={ready}, sources={}, owners={owners:?}, expected owner={native_index}, main blocks={:?}",
            returned.len(), program.bodies[program.main].blocks);
        assert!(returned.iter().all(|source| matches!(source, ValueSource::NativeOutput(index)
            if trace.outputs[*index].call == native_index)),
            "whole return retains the owning native result schema");
        if chain {
            for source in &returned {
                let ValueSource::NativeOutput(index) = source else {unreachable!()};
                let output = trace.outputs[*index];
                assert_ne!(output.origin, output.call);
                assert!(!matches!(output.source, ValueSource::NativeOutput(_)),
                    "the source remains flat after validating the intermediate result/input relation");
                assert!(matches!(trace.calls[output.origin].shape.parameters().get(1),
                    Some(ir::Type::Meaning {arguments, ..}) if matches!(arguments.first(),
                        Some(ir::Type::Meaning {index, ..}) if Some(*index) == prepared.prelude().integer)));
            }
        }
        let crossing = trace.calls.iter().position(|call| call.context == main
            && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(_), ..}))
            .expect("the final tuple crosses the original callback call");
        assert!(trace.call_preserves_global(program, &references, crossing, mapped, &meter).unwrap());
        let complete = trace.calls[crossing].complete;
        trace.calls[crossing].complete = false;
        assert!(!trace.call_preserves_global(program, &references, crossing, mapped, &meter).unwrap(),
            "unresolved selected effects stay pending");
        trace.calls[crossing].complete = complete;
        assert!(trace.call_preserves_global(program, &references, crossing, mapped, &meter).unwrap(),
            "a fresh proof observes newly available completion without a stale cache");
        {
            let mut writer = program.clone();
            writer.bodies[program.definitions[error].unwrap()].blocks[0].statements.push(
                crate::mir::Statement::Store {definition: mapped, value: crate::mir::Operand::Local(1)});
            assert!(!trace.call_preserves_global(&writer, &references, crossing, mapped, &meter).unwrap(),
                "a mechanical reached-body Store blocks preservation of the earlier source");
        }
        let borrowed = globals(input);
        assert!(matches!(borrowed, Value::Record(record) if matches!(record.fields.as_slice(),
            [Value::Function(callback)] if callback.body == program.definitions[error].unwrap())),
            "the borrowed callback uses this prepared program's physical body mapping");
        let output_meter = Rc::new(RunMeter::new(RunLimits::default()));
        let borrowed_output = trace.insert_native_output(native_index, ValueSource::Value(borrowed),
            program, &output_meter).unwrap();
        let output_charges = output_meter.charges();
        assert!(matches!(trace.outputs[borrowed_output].source, ValueSource::Value(value)
            if core::ptr::eq(value, borrowed)));
        let field = trace.source_work(program, &references, SourceWork::Emit {
            source: ValueSource::NativeOutput(borrowed_output), fields: alloc::vec![0], goal: 0,
        }, &meter).unwrap();
        assert!(field.complete);
        let Value::Record(record) = borrowed else {unreachable!()};
        assert!(field.values.iter().any(|source| matches!(source, ValueSource::Value(value)
            if core::ptr::eq(*value, &record.fields[0]))),
            "borrowed output projection reaches the original callback authority");
        let input_type = trace.calls[native_index].shape.parameters().get(1).unwrap();
        let result_type = trace.calls[native_index].shape.result();
        let mut wrong = crate::vm::admission::copy_type(result_type, Rc::clone(&meter)).unwrap();
        let ir::Type::Meaning {arguments, ..} = &mut wrong.0[0] else {unreachable!()};
        *arguments.last_mut().unwrap() = ir::Type::Unit;
        assert!(matches!(crate::vm::admission::native_record_output_value(borrowed,
            input_type, &wrong.0[0], &program.tables.borrow(), Rc::clone(&meter)),
            Err(RunError::InvalidInputReference {..})),
            "a changed actually retained field cannot use phantom-argument relaxation");
        let exact = RunLimits {nodes: output_charges.nodes, edges: output_charges.edges,
            members: output_charges.members, work: output_charges.work};
        let charged = control.charged();
        for (bound, zero) in [(None, false), (Some(RunBound::Nodes), true),
            (Some(RunBound::Edges), true), (Some(RunBound::Work), true),
            (Some(RunBound::Nodes), false), (Some(RunBound::Edges), false),
            (Some(RunBound::Work), false)] {
            // Reset only this flat scratch node; parent source facts are unchanged.
            trace.outputs.truncate(borrowed_output);
            let mut limits = exact;
            match bound {
                Some(RunBound::Nodes) => limits.nodes = if zero {0} else {exact.nodes - 1},
                Some(RunBound::Edges) => limits.edges = if zero {0} else {exact.edges - 1},
                Some(RunBound::Work) => limits.work = if zero {0} else {exact.work - 1},
                _ => (),
            }
            let attempt = Rc::new(RunMeter::new(limits));
            let result = trace.insert_native_output(native_index, ValueSource::Value(borrowed),
                program, &attempt);
            if let Some(expected) = bound {
                assert!(matches!(result, Err(RunError::LimitExceeded {bound, ..}) if bound == expected));
                assert_eq!(trace.outputs.len(), borrowed_output);
            } else {
                assert_eq!(result.unwrap(), borrowed_output);
                assert_eq!(attempt.charges(), output_charges);
            }
            assert!(core::ptr::eq(globals(input), borrowed));
            assert_eq!(control.charged(), charged);
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn prepared_result_tuple_retains_the_actual_emitted_callback_graph() {
        prepared_result_callback(0);
    }
    #[test]
    fn prepared_result_record_retains_the_actual_emitted_callback_graph() {
        prepared_result_callback(1);
    }
    #[test]
    fn prepared_result_variants_keep_correlated_callback_field_types() {
        prepared_result_callback(2);
    }
    #[test]
    fn prepared_result_recursive_constructor_sources_retain_known_callbacks() {
        prepared_result_callback(3);
    }
    #[test]
    fn prepared_result_array_retains_actual_callback_elements() {
        prepared_result_callback(4);
    }
    #[test]
    fn prepared_result_vector_uses_actual_unknown_length_elements() {
        prepared_result_callback(5);
    }
    #[test]
    fn prepared_result_packed_retains_actual_callback_payload() {
        prepared_result_callback(6);
    }
    #[test]
    fn prepared_result_outcome_wrap_retains_actual_callback_field() {
        prepared_result_callback(7);
    }
    fn prepared_result_callback(layout: usize) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub echo: Integer -> Integer")
            .unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let tail = match layout {
            0 => "(callback, ())",
            1 => "type Holder<T> { callback: T }\n(Holder callback, ())",
            2 => "type Choice { Pick(callback: () -> Integer), Other(n: Integer) }\nwrap: Bool -> Choice = flag => if flag { Pick callback } else { Other 7 }\n((True | wrap), (False | wrap), ())",
            3 => "type Node { End(callback: () -> Integer), Next(child: Node) }\nmake: Bool -> Node = flag => if flag { End callback } else { Next (True | make) }\n((False | make), ())",
            4 => "([callback], ())",
            5 => "make: () -> Vec<() -> Integer> = _ => [callback]\n((make ()), ())",
            6 => "inject: ((() -> Integer) | ()) -> ((() -> Integer) | ()) = value => value\n((inject callback), ())",
            7 => "((Just () |: (_ => callback)), ())",
            _ => unreachable!(),
        };
        let text = alloc::format!(
            "use host\ncallback: () -> Integer = _ => host.echo 7\n{tail}"
        );
        let Outcome::Done(report) = source.line(&text) else {
            panic!("original source publication");
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.executable().unwrap();
        let mut control = Machine::new(None);
        let Outcome::Done(Ok(Value::Tuple(values))) =
            control.run(&code.0.program)
        else {
            panic!(
                "original main returns a callback without calling host code"
            );
        };
        assert!(matches!(values.last(), Some(Value::Unit)));
        if layout == 2 {
            assert!(matches!((&values[0], &values[1]), (Value::Record(left), Value::Record(right))
                if left.meaning == right.meaning && left.constructor != right.constructor
                    && matches!(left.fields.as_slice(), [Value::Function(_)])
                    && matches!(right.fields.as_slice(), [Value::Int(7)])),
                "original variant constructors have distinct actual field domains");
        }
        if layout == 4 || layout == 5 {
            assert!(
                matches!(&values[0], Value::Seq(elements)
                if matches!(elements.as_slice(), [Value::Function(_)])),
                "original sequence has one actual callable element"
            );
        }
        if layout == 6 {
            assert!(matches!(&values[0], Value::Packed(packed)
                if matches!(packed.source_type(), ir::Type::Function {..})
                    && matches!(packed.value(), Value::Function(_))),
                "original immutable Packed schema describes its actual callable payload");
        }
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(
            &machine,
            code,
            &[],
            None,
            true,
            Rc::clone(&setup),
        )
        .unwrap();
        let program = prepared.program();
        let definition = program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == "callback")
            .unwrap();
        let body = program.definitions[definition].unwrap();
        let mut actual = 0;
        crate::vm::admission::visit_values(
            &Value::Tuple(Rc::clone(&values)),
            Rc::clone(&setup),
            |value| {
                if let Value::Function(callback) = value {
                    if control.program().unwrap().bodies[callback.body].node
                        == program.bodies[body].node
                    {
                        actual += 1;
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            actual, 1,
            "original returned structure actually contains this callback body"
        );
        assert!(matches!(&program.bodies[program.main].locals[0].ty,
            ir::Type::Tuple(parts) if parts.len() == (if layout == 2 {3} else {2})
                && matches!(parts.last(), Some(ir::Type::Unit))));
        if layout == 1 {
            assert!(
                matches!(&program.bodies[program.main].locals[0].ty,
                ir::Type::Tuple(parts) if matches!(&parts[0], ir::Type::Meaning {arguments, ..}
                    if matches!(arguments.as_slice(), [ir::Type::Function {..}]))),
                "generic type argument is not itself a runtime field"
            );
        }
        if layout == 4 {
            assert!(matches!(&program.bodies[program.main].locals[0].ty,
                ir::Type::Tuple(parts) if matches!(&parts[0], ir::Type::Array {element, ..}
                    if matches!(&**element, ir::Type::Function {..}))));
        }
        if layout == 5 {
            assert!(
                matches!(&program.bodies[program.main].locals[0].ty,
                ir::Type::Tuple(parts) if matches!(&parts[0], ir::Type::Meaning {index, arguments}
                    if Some(*index) == prepared.prelude().vec && matches!(arguments.as_slice(), [ir::Type::Function {..}]))),
                "vector type gives an element schema, not an instance count"
            );
        }
        if layout == 7 {
            assert!(program.bodies.iter().any(|body| body.blocks.iter().any(|block|
                block.statements.iter().any(|statement| matches!(statement,
                    crate::mir::Statement::Assign(_, crate::mir::Rvalue::Wrap {meaning, constructor: 0, ..})
                        if Some(*meaning) == prepared.prelude().maybe)))),
                "original outcome rebuild emits the one-field Wrap route");
        }
        let references = crate::vm::admission::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog,
            Rc::clone(&setup),
        )
        .unwrap();
        assert!(references.iter().any(|(current, _)| *current == body));
        let roots = InputRoots {
            callables: Vec::new(),
        };
        let proof = Rc::new(RunMeter::new(RunLimits::default()));
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, Rc::clone(&proof))
            .unwrap();
        assert!(trace.contexts.iter().any(|context| context.body == body),
            "typed returned structure retains its actual emitted callback as a code root");
        assert!(trace.contexts.iter().filter(|context| context.body == body)
            .all(|context| context.entered_by.is_none()),
            "returning a callable retains requirements without entering its body");
        assert!(trace
            .calls
            .iter()
            .any(|call| call.site.0 == body && call.complete));
        let used = proof.charges();
        drop(trace);
        for limits in [
            RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            },
            RunLimits {
                nodes: 0,
                ..RunLimits::default()
            },
            RunLimits {
                edges: 0,
                ..RunLimits::default()
            },
            RunLimits {
                work: 0,
                ..RunLimits::default()
            },
            RunLimits {
                nodes: used.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: used.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: used.work - 1,
                ..RunLimits::default()
            },
        ] {
            let exact = limits.nodes == used.nodes
                && limits.edges == used.edges
                && limits.work == used.work;
            let result = roots.calls_prepared(
                &prepared,
                &references,
                &machine,
                Rc::new(RunMeter::new(limits)),
            );
            if exact {
                assert!(result.is_ok());
            } else {
                assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
            }
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn emitted_nested_packs_preserve_links_and_reject_wrong_known_layers() {
        let text = "make: a -> () -> (a | ()) = value => { saved: (a | ()) = value\n_ => saved }\n((make 7), (make \"s\"))";
        let code = Executable::check_source(
            text,
            crate::decl::Declarations::new(),
            Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut control = Machine::new(None);
        let Outcome::Done(Ok(Value::Tuple(values))) =
            control.run(&code.0.program)
        else {
            panic!("original factory values");
        };
        let mut payloads = Vec::new();
        for value in values.iter() {
            let Value::Function(closure) = value else {
                panic!("actual retained factory function");
            };
            let packed = closure
                .captures
                .iter()
                .find_map(|value| {
                    if let Value::Packed(packed) = value {
                        Some(packed)
                    } else {
                        None
                    }
                })
                .expect("original saved Packed capture");
            payloads.push(packed);
        }
        assert_eq!(payloads.len(), 2);
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(
            &machine,
            &code,
            &[],
            None,
            true,
            Rc::clone(&setup),
        )
        .unwrap();
        let program = prepared.program();
        let references = crate::vm::admission::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog,
            Rc::clone(&setup),
        )
        .unwrap();
        let roots = InputRoots {
            callables: Vec::new(),
        };
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, Rc::clone(&setup))
            .unwrap();
        let mut layers = Vec::new();
        for (context, parent) in trace.contexts.iter().enumerate() {
            for (block, body) in
                program.bodies[parent.body].blocks.iter().enumerate()
            {
                for (statement, value) in body.statements.iter().enumerate() {
                    if !matches!(
                        value,
                        crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Pack { .. }
                        )
                    ) {
                        continue;
                    }
                    layers.push(ValueSource::Aggregate {
                        kind: AggregateKind::Pack,
                        context,
                        block,
                        statement,
                    });
                }
            }
        }
        let wrong = Value::Unit;
        for (index, payload) in payloads.iter().enumerate() {
            let source = payload.target_type();
            assert!(trace
                .packed_payload_link(
                    program,
                    source,
                    ValueSource::Value(&Value::Packed(Rc::clone(payload))),
                    true,
                    &setup
                )
                .unwrap());
            let wrong_layer = &payloads[1 - index];
            assert!(!trace
                .packed_payload_link(
                    program,
                    source,
                    ValueSource::Value(&Value::Packed(Rc::clone(wrong_layer))),
                    true,
                    &setup
                )
                .unwrap());
            assert!(!trace
                .packed_payload_link(
                    program,
                    source,
                    ValueSource::Value(&wrong),
                    true,
                    &setup
                )
                .unwrap());
            assert!(
                layers.iter().any(|layer| trace
                    .packed_payload_link(program, source, *layer, true, &setup)
                    .unwrap()),
                "an actual emitted target links to this source schema"
            );
            assert!(layers.iter().any(|layer| !trace.packed_payload_link(program, source, *layer, true, &setup).unwrap()),
                "another genuine creator schema cannot substitute for this layer");
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn emitted_pack_switch_keys_keep_unresolved_creator_tags_pending() {
        for applied in [false, true] {
            let tail = if applied { "make 7" } else { "(make, ())" };
            let text = alloc::format!("make: a -> () -> (a | ()) = value => {{ saved: (a | ()) = value\n_ => saved }}\n{tail}");
            let code = Executable::check_source(
                &text,
                crate::decl::Declarations::new(),
                Vec::new(),
                crate::check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let mut control = Machine::new(None);
            let original = control.run(&code.0.program);
            assert!(matches!(original, Outcome::Done(Ok(Value::Function(_))) | Outcome::Done(Ok(Value::Tuple(_)))),
                "original generic factory result applied={applied}: {original:?}");
            let machine = Machine::new(None);
            let setup = Rc::new(RunMeter::new(RunLimits::default()));
            let prepared = crate::vm::admission::prepare_program(
                &machine,
                &code,
                &[],
                None,
                true,
                Rc::clone(&setup),
            )
            .unwrap();
            let program = prepared.program();
            let references =
                crate::vm::admission::program_generation_references(
                    program,
                    prepared.shapes(),
                    &[program.main],
                    crate::vm::admission::ReferenceOrigins::Bodies(
                        prepared.owners(),
                    ),
                    &code.0.catalog,
                    Rc::clone(&setup),
                )
                .unwrap();
            let roots = InputRoots {
                callables: Vec::new(),
            };
            let trace = roots
                .calls_prepared(
                    &prepared,
                    &references,
                    &machine,
                    Rc::clone(&setup),
                )
                .unwrap();
            let mut observed = false;
            for context in &trace.contexts {
                for (block, current) in
                    program.bodies[context.body].blocks.iter().enumerate()
                {
                    for (statement, value) in
                        current.statements.iter().enumerate()
                    {
                        if !matches!(
                            value,
                            crate::mir::Statement::Assign(
                                _,
                                crate::mir::Rvalue::Pack {
                                    tag: ir::Type::Parameter(_),
                                    ..
                                }
                            )
                        ) {
                            continue;
                        }
                        let key = crate::vm::admission::switch_aggregate_key(
                            program,
                            prepared.shapes(),
                            (context.body, block, statement),
                            &context.meanings.0,
                            Rc::clone(&setup),
                        )
                        .unwrap();
                        if applied {
                            let integer = prepared.prelude().integer.expect("the actual Integer literal has its checked Prelude meaning");
                            if key == Some(integer) {
                                observed = true;
                            }
                        } else {
                            assert!(key.is_none(), "an unresolved creator tag can still become a nominal source");
                            observed = true;
                        }
                    }
                }
            }
            assert!(observed, "actual emitted generic Pack creator context");
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
        }
    }

    #[test]
    fn prepared_zero_repeat_keeps_function_schema_free_of_phantom_code() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub echo: Integer -> Integer")
            .unwrap();
        let text = "use host\ntype Empty { callbacks: [Maybe<() -> Integer>; 0] }\n(Empty, ())";
        let code = Executable::check_source(
            text,
            declarations,
            Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut control = Machine::new(None);
        let Outcome::Done(Ok(Value::Tuple(values))) =
            control.run(&code.0.program)
        else {
            panic!("original zero-repeat result");
        };
        assert!(
            matches!(&values[0], Value::Record(record) if matches!(record.fields.as_slice(),
            [Value::Seq(elements)] if elements.is_empty())),
            "the original stored result has no function values"
        );
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(
            &machine,
            &code,
            &[],
            None,
            true,
            Rc::clone(&setup),
        )
        .unwrap();
        let program = prepared.program();
        assert!(
            program
                .bodies
                .iter()
                .any(|body| body.blocks.iter().any(|block| block
                    .statements
                    .iter()
                    .any(|statement| matches!(
                        statement,
                        crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Repeat {
                                length: crate::mir::Length::Fixed(0),
                                ..
                            }
                        )
                    )))),
            "actual compiler-emitted zero-repeat route"
        );
        let references = crate::vm::admission::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog,
            Rc::clone(&setup),
        )
        .unwrap();
        let roots = InputRoots {
            callables: Vec::new(),
        };
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, Rc::clone(&setup))
            .unwrap();
        assert!(!trace.calls.iter().any(|call| matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(_), ..})),
            "a function element schema and zero repetitions do not identify callback code");
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }

    #[test]
    fn prepared_return_roots_preserve_partial_and_excess_completion() {
        for partial in [true, false] {
            let text = if partial {
                "hold: Integer -> Integer -> Integer = left right => right\napply: (Integer -> Integer -> Integer) -> Integer -> (Integer -> Integer) = fn x => fn x\nwrapper: () -> (Integer -> Integer) = _ => apply hold 7\nwrapper ()"
            } else {
                "k: U8 -> U8 -> U8 = x => (y => y)\napply2 = g a b => g a b\nwrapper: U8 -> U8 = n => apply2 k 1 n\nwrapper 7"
            };
            let code = Executable::check_source(
                text,
                crate::decl::Declarations::new(),
                Vec::new(),
                crate::check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let mut control = Machine::new(None);
            let Outcome::Done(Ok(value)) = control.run(&code.0.program) else {
                panic!("original pure application control");
            };
            if partial {
                let Value::Function(value) = value else {
                    panic!("original dynamic partial returns a callable");
                };
                assert_eq!(
                    control.program().unwrap().bodies[value.body].arity,
                    2
                );
                assert!(matches!(value.filled.as_slice(), [Value::Int(7)]));
            } else {
                assert!(matches!(value, Value::Int(7)));
            }
            let machine = Machine::new(None);
            let setup = Rc::new(RunMeter::new(RunLimits::default()));
            let prepared = crate::vm::admission::prepare_program(
                &machine,
                &code,
                &[],
                None,
                true,
                Rc::clone(&setup),
            )
            .unwrap();
            let program = prepared.program();
            let definition = |name| {
                program
                    .tables
                    .borrow()
                    .definitions
                    .iter()
                    .position(|definition| definition.label == name)
                    .and_then(|index| program.definitions[index])
                    .unwrap()
            };
            let apply = definition(if partial { "apply" } else { "apply2" });
            let first = definition(if partial { "hold" } else { "k" });
            let references =
                crate::vm::admission::program_generation_references(
                    program,
                    prepared.shapes(),
                    &[program.main],
                    crate::vm::admission::ReferenceOrigins::Bodies(
                        prepared.owners(),
                    ),
                    &code.0.catalog,
                    Rc::clone(&setup),
                )
                .unwrap();
            let roots = InputRoots {
                callables: Vec::new(),
            };
            let trace = roots
                .calls_prepared(
                    &prepared,
                    &references,
                    &machine,
                    Rc::clone(&setup),
                )
                .unwrap();
            let call = trace
                .calls
                .iter()
                .find(|call| {
                    call.site.0 == apply
                        && matches!(
                            program.bodies[call.site.0].blocks[call.site.1]
                                .terminator,
                            crate::mir::Terminator::Call {
                                callee: crate::mir::Callee::Value(_),
                                ..
                            }
                        )
                })
                .expect("original dynamic application site");
            assert!(call.complete);
            assert!(!call.results.is_empty());
            if partial {
                assert!(
                    call.targets.is_empty(),
                    "retaining partial code is not executing its raw body"
                );
                assert!(call.results.iter().all(|result| matches!(result, CallResult::View(index)
                    if trace.views[*index].supplied == 1 && trace.view_body(&trace.views[*index], program).unwrap() == first)));
                assert!(
                    trace.contexts.iter().any(|context| context.body == first),
                    "retained code remains a requirement"
                );
            } else {
                assert!(call
                    .targets
                    .iter()
                    .any(|target| trace.contexts[*target].body == first));
                assert!(call.results.iter().all(|result| matches!(result,
                    CallResult::Body(target) if trace.contexts[*target].body != first)),
                    "the intermediate callable return is not the completed excess-call result");
            }
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
        }
    }

    #[test]
    fn prepared_main_proves_stored_global_code_without_running_it() {
        prepared_main_global_code(false);
    }
    #[test]
    fn prepared_main_proves_named_impl_lazy_global_without_running_it() {
        prepared_main_global_code(true);
    }
    fn prepared_main_global_code(lazy: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub echo: Integer -> Integer")
            .unwrap();
        let mut source = crate::admission::producer::CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let text = if lazy {
            "use host\ntype P { x: Integer }\nimpl P { origin = Self (host.echo 7) }\nP.origin.x"
        } else {
            "use host\nlazy = host.echo 7\nlazy"
        };
        let Outcome::Done(report) = source.line(text) else {
            panic!("original source publication does not execute runtime host code");
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.executable().unwrap();
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::vm::admission::prepare_program(
            &machine,
            code,
            &[],
            None,
            true,
            Rc::clone(&setup),
        )
        .unwrap();
        let program = prepared.program();
        let definition = program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| {
                definition.label == if lazy { "origin" } else { "lazy" }
            })
            .unwrap();
        let initializer = program.globals[definition];
        if lazy {
            let initializer = initializer.expect("actual named impl value has no line store and retains its lazy body");
            assert_ne!(program.main, initializer);
            assert_eq!(program.bodies[initializer].arity, 0);
            assert!(program.bodies[initializer].hidden.is_empty());
        } else {
            assert!(
                initializer.is_none(),
                "original stored global has no lazy initializer body"
            );
            assert!(program.bodies[program.main].blocks.iter().any(|block|
                block.statements.iter().any(|statement| matches!(statement,
                    crate::mir::Statement::Store {definition: stored, ..} if *stored == definition))),
                "actual main stores this global after computing its source");
        }
        let references = crate::vm::admission::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            crate::vm::admission::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog,
            Rc::clone(&setup),
        )
        .unwrap();
        let roots = InputRoots {
            callables: Vec::new(),
        };
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, Rc::clone(&meter))
            .unwrap();
        assert!(trace
            .contexts
            .iter()
            .any(|context| context.body == program.main));
        if let Some(initializer) = initializer {
            assert!(trace
                .contexts
                .iter()
                .any(|context| context.body == initializer));
        }
        let tables = program.tables.borrow();
        let echo = tables
            .declarations
            .iter()
            .position(|declaration| declaration.label == "echo")
            .unwrap();
        let call = trace.calls.iter().find(|call| call.complete && matches!(
            &program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(declaration), ..}
                | crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(declaration), ..}
                    if *declaration == echo)).expect("the actual computing body joins the graph");
        let (_, contract) = crate::vm::admission::call_contract(
            program,
            call.site,
            Rc::clone(&setup),
        )
        .unwrap()
        .expect("original selected source use");
        assert_eq!(contract.member.name, "echo");
        assert!(contract.member.provider);
        let integer = prepared.prelude().integer.unwrap();
        assert!(
            matches!(call.shape.parameters(), [ir::Type::Meaning {index, arguments}]
            if *index == integer && arguments.is_empty())
        );
        assert!(
            matches!(call.shape.result(), ir::Type::Meaning {index, arguments}
            if *index == integer && arguments.is_empty())
        );
        drop(tables);
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
        let used = meter.charges();
        drop(trace);
        for limits in [
            RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            },
            RunLimits {
                nodes: used.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: used.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: used.work - 1,
                ..RunLimits::default()
            },
        ] {
            let exact = limits.nodes == used.nodes
                && limits.edges == used.edges
                && limits.work == used.work;
            let result = roots.calls_prepared(
                &prepared,
                &references,
                &machine,
                Rc::new(RunMeter::new(limits)),
            );
            if exact {
                assert!(result.is_ok());
            } else {
                assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
            }
            assert!(machine.program().is_none());
            assert_eq!(machine.charged(), 0);
        }
        let ready = prepared.finish(&[], Rc::clone(&setup)).unwrap();
        let (program, owners, lease) = ready.install(&mut machine);
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = crate::vm::admission::run_installed(&mut machine)
        else {
            panic!("original main executes only after installation");
        };
        assert_eq!(declaration, echo);
        assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
        assert!(matches!(
            machine
                .reply(&program, crate::embed::Reply::Value(Ok(Value::Int(7)))),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        if !lazy {
            let old = machine.globals().find(|(index, _)| *index == definition).unwrap().1;
            let charged = machine.charged();
            let repeated = crate::vm::admission::prepare_program(&machine, &lease, &owners,
                Some(&lease.0.catalog), false, Rc::clone(&setup)).unwrap();
            let program = repeated.program();
            let references = crate::vm::admission::program_generation_references(program,
                repeated.shapes(), &[program.main],
                crate::vm::admission::ReferenceOrigins::Bodies(repeated.owners()),
                &lease.0.catalog, Rc::clone(&setup)).unwrap();
            let mut trace = roots.calls_prepared(&repeated, &references, &machine,
                Rc::clone(&setup)).unwrap();
            let context = trace.contexts.iter().position(|context| context.body == program.main).unwrap();
            let (block, statement) = program.bodies[program.main].blocks.iter().enumerate()
                .find_map(|(block, value)| value.statements.iter().position(|value|
                    matches!(value, crate::mir::Statement::Store {definition: stored, ..}
                        if *stored == definition)).map(|statement| (block, statement))).unwrap();
            let probe = Rc::new(RunMeter::new(RunLimits::default()));
            let query = |before| OperandUse { default: None,context, block, before,
                operand: crate::mir::Operand::Global(definition), fields: Vec::new()};
            let (before, complete) = trace.sources(program, &references, query(statement), &probe).unwrap();
            assert!(complete && before.iter().any(|source|
                matches!(source, ValueSource::Value(value) if core::ptr::eq(*value, old))),
                "the original live slot is visible before the new Store");
            let (after, complete) = trace.sources(program, &references, query(statement + 1), &probe).unwrap();
            // The future reply is a complete Host call's Integer, which
            // needs no value source; the old slot value is never visible.
            assert!(complete && after.is_empty(),
                "the preceding Store's future Host result replaces the old physical value");
            assert!(core::ptr::eq(machine.globals().find(|(index, _)| *index == definition).unwrap().1, old));
            assert_eq!(machine.charged(), charged);
        }
    }

    #[test]
    fn prepared_graph_borrows_only_surviving_initialized_globals() {
        use crate::admission::producer::{CheckedReport, CheckedSession};
        use crate::vm::admission::{
            prepare_program, run_installed, ReferenceOrigins,
        };
        fn checked(source: &mut CheckedSession, text: &str) -> CheckedReport {
            let Outcome::Done(result) = source.line(text) else {
                panic!("original source publication");
            };
            let report = result.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{:?}",
                report.diagnostics()
            );
            report
        }
        let mut source = CheckedSession::new(
            crate::decl::Declarations::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let first = checked(&mut source, "identity: Integer -> Integer = n => n\nfactory: () -> (Integer -> Integer) = _ => identity\nsaved: Integer -> Integer = factory ()\nwrapper: () -> Integer = _ => saved 7\n(wrapper, ())");
        let code = first.executable().unwrap();
        let installed_catalog = Rc::clone(&code.0.catalog);
        let mut machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let ready =
            prepare_program(&machine, code, &[], None, true, Rc::clone(&setup))
                .unwrap()
                .finish(&[], Rc::clone(&setup))
                .unwrap();
        let (installed, owners, lease) = ready.install(&mut machine);
        let Outcome::Done(Ok(Value::Tuple(values))) =
            run_installed(&mut machine)
        else {
            panic!("original initialized callback and retained wrapper");
        };
        let Value::Function(wrapper) = &values[0] else {
            panic!("actual retained wrapper");
        };
        let saved = installed_catalog
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == "saved")
            .unwrap();
        let saved_value = machine
            .globals()
            .find(|(index, _)| *index == saved)
            .unwrap()
            .1;
        let Value::Function(saved_closure) = saved_value else {
            panic!("initialized callable global");
        };
        assert!(installed.bodies[wrapper.body].blocks.iter().any(|block|
            block.statements.iter().any(|statement| matches!(statement,
                crate::mir::Statement::Assign(_, crate::mir::Rvalue::Use(crate::mir::Operand::Global(index)))
                    if *index == saved)) || matches!(&block.terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(crate::mir::Operand::Global(index)), ..}
                    if *index == saved)), "actual retained code reads initialized saved global");
        let next = checked(&mut source, "fresh = ()\n()");
        let next_code = next.executable().unwrap();
        let fresh = next_code
            .0
            .catalog
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == "fresh")
            .unwrap();
        assert!(fresh >= installed_catalog.tables.borrow().definitions.len());
        let prepared = prepare_program(
            &machine,
            next_code,
            &owners,
            Some(&installed_catalog),
            false,
            Rc::clone(&setup),
        )
        .unwrap();
        let program = prepared.program();
        let lookup = Rc::new(RunMeter::new(RunLimits::default()));
        assert!(core::ptr::eq(
            prepared
                .known_global(&machine, program, saved, &lookup)
                .unwrap()
                .unwrap(),
            saved_value
        ));
        assert!(
            prepared
                .known_global(&machine, program, fresh, &lookup)
                .unwrap()
                .is_none(),
            "new definitions have no prior initialized value"
        );
        assert!(
            matches!(
                crate::vm::admission::known_global(
                    &machine, program, saved, &lookup
                ),
                Err(RunError::InvalidReference { .. })
            ),
            "ordinary lookup still requires exact current program"
        );
        assert!(
            matches!(
                prepared.known_global(&machine, &installed, saved, &lookup),
                Err(RunError::InvalidReference { .. })
            ),
            "a different program cannot borrow this prepared proof"
        );
        let fresh_prepared = prepare_program(
            &machine,
            next_code,
            &[],
            None,
            true,
            Rc::clone(&setup),
        )
        .unwrap();
        assert!(fresh_prepared
            .known_global(&machine, fresh_prepared.program(), saved, &lookup)
            .unwrap()
            .is_none());
        let foreign = Machine::new(None);
        let mut visited = false;
        assert!(matches!(
            prepared.visit_entries(&foreign, &lookup, |_, _| {
                visited = true;
                Ok(())
            }),
            Err(RunError::StaleContext { .. })
        ));
        assert!(
            !visited,
            "wrong-machine stage flags are never consulted or published"
        );
        let integer = prepared.prelude().integer.unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &program.tables.borrow(),
            prepared.prelude(),
            Rc::clone(&setup),
        )
        .unwrap();
        roots
            .closure_parts(
                program,
                prepared.shapes(),
                prepared.prelude(),
                Rc::clone(&setup),
            )
            .unwrap();
        let references = crate::vm::admission::program_generation_references(
            program,
            prepared.shapes(),
            &[wrapper.body],
            ReferenceOrigins::Bodies(prepared.owners()),
            &next_code.0.catalog,
            Rc::clone(&setup),
        )
        .unwrap();
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, Rc::clone(&meter))
            .unwrap();
        assert!(trace.calls.iter().any(|call| call.complete && call.targets.iter()
            .any(|context| trace.contexts[*context].body == saved_closure.body)),
            "actual old callback is validated and reached through prospective globals");
        let used = meter.charges();
        drop(trace);
        for limits in [
            RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            },
            RunLimits {
                nodes: 0,
                ..RunLimits::default()
            },
            RunLimits {
                edges: 0,
                ..RunLimits::default()
            },
            RunLimits {
                work: 0,
                ..RunLimits::default()
            },
            RunLimits {
                nodes: used.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: used.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: used.work - 1,
                ..RunLimits::default()
            },
        ] {
            let exact = limits.nodes == used.nodes
                && limits.edges == used.edges
                && limits.work == used.work;
            let proof = Rc::new(RunMeter::new(limits));
            let result = roots.calls_prepared(
                &prepared,
                &references,
                &machine,
                Rc::clone(&proof),
            );
            if exact {
                assert!(result.is_ok());
            } else {
                assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
            }
            assert_eq!(machine.charged(), fuel);
            assert!(core::ptr::eq(machine.program().unwrap(), &*installed));
            assert!(core::ptr::eq(
                machine
                    .globals()
                    .find(|(index, _)| *index == saved)
                    .unwrap()
                    .1,
                saved_value
            ));
        }
        drop(lease);
    }

    fn stored_callback_fixture(
        source: &str,
        declarations: crate::decl::Declarations,
    ) -> (
        Machine,
        Rc<Vec<Value>>,
        Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    ) {
        let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
            panic!("original stored callback fixture")
        };
        (machine, values, shapes)
    }

    fn stored_checked_callback_fixture(
        source: &str,
        declarations: crate::decl::Declarations,
    ) -> (
        Executable,
        Machine,
        Rc<Vec<Value>>,
        Vec<Option<Rc<crate::compile::admission::BodyShape>>>,
    ) {
        let executable = Executable::check_source(
            source,
            declarations,
            Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let code = &executable.0;
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &code.program,
            |machine, program, mapping| {
                crate::vm::admission::install_meter(machine, Rc::clone(&meter));
                crate::vm::admission::install_shapes(
                    machine,
                    program,
                    mapping,
                    &code.shapes,
                    &meter,
                )?;
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&code.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let values = match outcome {
            Outcome::Done(Ok(Value::Tuple(values))) => values,
            Outcome::Done(Err(fault)) => panic!(
                "checked original source factory reason={:?}",
                fault.reason
            ),
            Outcome::Done(Ok(_)) => {
                panic!("checked factory returned another value kind")
            }
            Outcome::Request(_) => {
                panic!("checked factory unexpectedly suspended")
            }
        };
        (executable, machine, values, shapes)
    }

    fn check_graph_quotas<'a>(
        roots: &InputRoots<'a>,
        program: &'a crate::mir::Program,
        shapes: &'a [Option<Rc<crate::compile::admission::BodyShape>>],
        references: &[(usize, usize)],
        machine: &'a Machine,
        charged: crate::admission::Charges,
        expected_calls: usize,
    ) {
        let fuel = machine.charged();
        let globals = machine
            .globals()
            .map(|(index, value)| (index, value as *const Value))
            .collect::<Vec<_>>();
        let Value::Function(root) = roots.callables[0].value else {
            unreachable!()
        };
        let strong = Rc::strong_count(root);
        let exact = RunLimits {
            nodes: charged.nodes,
            edges: charged.edges,
            members: charged.members,
            work: charged.work,
        };
        for (bound, zero) in [
            (None, false),
            (Some(RunBound::Nodes), true),
            (Some(RunBound::Edges), true),
            (Some(RunBound::Work), true),
            (Some(RunBound::Nodes), false),
            (Some(RunBound::Edges), false),
            (Some(RunBound::Work), false),
        ] {
            let mut limits = exact;
            match bound {
                Some(RunBound::Nodes) => {
                    limits.nodes = if zero { 0 } else { limits.nodes - 1 }
                }
                Some(RunBound::Edges) => {
                    limits.edges = if zero { 0 } else { limits.edges - 1 }
                }
                Some(RunBound::Work) => {
                    limits.work = if zero { 0 } else { limits.work - 1 }
                }
                _ => (),
            }
            let result = roots.calls(
                program,
                shapes,
                references,
                machine,
                Rc::new(RunMeter::new(limits)),
            );
            if let Some(bound) = bound {
                assert!(
                    matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            } else {
                assert_eq!(result.unwrap().calls.len(), expected_calls);
            }
            assert_eq!(machine.charged(), fuel);
            assert_eq!(
                machine
                    .globals()
                    .map(|(index, value)| (index, value as *const Value))
                    .collect::<Vec<_>>(),
                globals
            );
            assert_eq!(Rc::strong_count(root), strong);
        }
    }

    #[test]
    fn typed_input_roots_preserve_domain_precedence_aliases_and_quotas() {
        let executable = Executable::check_source(
            "identity = x => x\n(identity 7, identity \"s\", identity)",
            crate::decl::Declarations::new(),
            Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let code = &executable.0;
        let mut machine = Machine::new(None);
        let Outcome::Done(Ok(Value::Tuple(result))) =
            machine.run(&code.program)
        else {
            panic!("original generic closure and primitive uses")
        };
        assert!(matches!(result[0], Value::Int(7)));
        assert!(matches!(&result[1],Value::Text(text) if text.as_str()=="s"));
        let function = result[2].clone();
        let Value::Function(closure) = &function else {
            panic!("function result")
        };
        let tables = code.program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let callable = |index| ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index,
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index,
                arguments: Vec::new(),
            }),
        };
        let expected = ir::Type::Tuple(vec![
            callable(prelude.integer.unwrap()),
            callable(prelude.string.unwrap()),
        ]);
        let input =
            Value::Tuple(Rc::new(vec![function.clone(), function.clone()]));
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let roots = InputRoots::collect(
            &input,
            &expected,
            &tables,
            &prelude,
            Rc::clone(&meter),
        )
        .unwrap();
        assert_eq!(
            roots.callables.len(),
            2,
            "one alias at two actual callable types"
        );
        for root in &roots.callables {
            let Value::Function(actual) = root.value else {
                panic!("typed callable root")
            };
            assert!(
                Rc::ptr_eq(actual, closure),
                "collection preserves original closure identity"
            );
        }
        assert!(
            matches!(&roots.callables[0].expected.as_ref().unwrap().0[0],ir::Type::Function {parameter,..} if matches!(parameter.as_ref(),ir::Type::Meaning {index,..} if Some(*index)==prelude.string))
        );
        assert!(
            matches!(&roots.callables[1].expected.as_ref().unwrap().0[0],ir::Type::Function {parameter,..} if matches!(parameter.as_ref(),ir::Type::Meaning {index,..} if Some(*index)==prelude.integer))
        );
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        InputRoots::collect(
            &input,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(exact)),
        )
        .unwrap();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                _ => unreachable!(),
            }
            assert!(
                matches!(InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
        let malformed = Value::Function(Rc::new(Closure {
            body: usize::MAX,
            captures: Vec::new(),
            meanings: Vec::new(),
            filled: Vec::new(),
            guards: Vec::new(),
        }));
        let input = Value::Tuple(Rc::new(vec![Value::Int(7), malformed]));
        let expected = ir::Type::Tuple(vec![
            ir::Type::Unit,
            callable(prelude.integer.unwrap()),
        ]);
        assert!(matches!(InputRoots::collect(&input,&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InputMismatch {..})),"a collected malformed function cannot outrank the later domain mismatch");
        let opaque = InputRoots::collect(
            &input,
            &ir::Type::Parameter(0),
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert_eq!(
            opaque.callables.len(),
            1,
            "transparent Core function is still an actual reference root"
        );
        assert!(
            opaque.callables[0].expected.is_none(),
            "opaque data shape does not invent typed callback evidence"
        );
        for malformed in [
            Value::Record(Rc::new(crate::value::Record {
                meaning: usize::MAX,
                constructor: 0,
                fields: Vec::new(),
            })),
            Value::Meaning(Rc::new(crate::value::Meaning::new(
                ir::Type::Session(usize::MAX),
            ))),
            Value::Meaning(Rc::new(crate::value::Meaning::new(
                ir::Type::Meaning {
                    index: prelude.integer.unwrap(),
                    arguments: vec![ir::Type::Unit],
                },
            ))),
        ] {
            assert!(
                matches!(
                    InputRoots::collect(
                        &malformed,
                        &ir::Type::Unit,
                        &tables,
                        &prelude,
                        Rc::new(RunMeter::new(RunLimits::default()))
                    ),
                    Err(RunError::InputMismatch { .. })
                ),
                "domain mismatch precedes actual opaque reference validation"
            );
            assert!(matches!(
                InputRoots::collect(
                    &malformed,
                    &ir::Type::Parameter(0),
                    &tables,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ));
        }
        let nested = Value::Function(Rc::new(Closure {
            body: usize::MAX,
            captures: vec![function.clone()],
            meanings: Vec::new(),
            filled: vec![function.clone()],
            guards: Vec::new(),
        }));
        let opaque = Value::Tuple(Rc::new(vec![Value::F64(f64::NAN), nested]));
        let opaque = InputRoots::collect(
            &opaque,
            &ir::Type::Parameter(0),
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert_eq!(
            opaque.callables.len(),
            2,
            "captures and filled aliases share the actual-value traversal"
        );
        assert!(opaque.callables.iter().all(|root| root.expected.is_none()));
    }
    #[test]
    fn capture_parts_require_actual_values_to_match_projected_places() {
        let module = crate::parse::parse(crate::lex::lex(
            "make = x => { y => (x,y) }\n(make 7, \"s\")",
        ))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
            panic!("genuine returned capture")
        };
        let Value::Function(closure) = &result[0] else {
            panic!("returned function")
        };
        assert!(matches!(closure.captures.as_slice(), [Value::Int(7)]));
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let scalar = |index| ir::Type::Meaning {
            index,
            arguments: Vec::new(),
        };
        let expected = ir::Type::Function {
            parameter: Box::new(scalar(prelude.string.unwrap())),
            result: Box::new(ir::Type::Tuple(vec![
                scalar(prelude.integer.unwrap()),
                scalar(prelude.string.unwrap()),
            ])),
        };
        let mut valid = InputRoots::collect(
            &result[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        valid
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        assert!(valid.callables.iter().all(|root| root.meanings.is_some()));
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        for bound in [
            None,
            Some(RunBound::Nodes),
            Some(RunBound::Edges),
            Some(RunBound::Work),
        ] {
            let mut limits = exact;
            match bound {
                Some(RunBound::Nodes) => limits.nodes -= 1,
                Some(RunBound::Edges) => limits.edges -= 1,
                Some(RunBound::Work) => limits.work -= 1,
                _ => (),
            }
            let mut roots = InputRoots::collect(
                &result[0],
                &expected,
                &program.tables.borrow(),
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let outcome = roots.closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(limits)),
            );
            if let Some(bound) = bound {
                assert!(
                    matches!(outcome,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            } else {
                outcome.unwrap();
            }
            assert_eq!(
                machine.charged(),
                fuel,
                "pure capture traversal never charges original VM fuel"
            );
            assert!(matches!(closure.captures.as_slice(), [Value::Int(7)]));
        }
        let mut forged = closure.as_ref().clone();
        forged.captures[0] = result[1].clone();
        let forged = Value::Function(Rc::new(forged));
        let mut roots = InputRoots::collect(
            &forged,
            &expected,
            &program.tables.borrow(),
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(
            matches!(
                roots.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "matching callable syntax cannot certify a wrong actual capture"
        );
        assert!(roots.callables.iter().all(|root| root.meanings.is_none()));
        assert!(
            matches!(closure.captures.as_slice(), [Value::Int(7)]),
            "original surviving closure stays healthy"
        );
    }

    #[test]
    fn genuine_generic_callable_contexts_keep_integer_and_string_calls_separate(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module = crate::parse::parse(crate::lex::lex(
            "f = x => echo x\n(f, 7, \"s\")",
        ))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
            panic!("uninvoked stored generic callback")
        };
        let Value::Function(function) = &result[0] else {
            panic!("source function")
        };
        let [ir::Type::Parameter(original_witness)] =
            function.meanings.as_slice()
        else {
            panic!("actual original hidden fresh witness")
        };
        let original_witness = *original_witness;
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let scalar = |index| ir::Type::Meaning {
            index,
            arguments: Vec::new(),
        };
        let integer = prelude.integer.unwrap();
        let string = prelude.string.unwrap();
        let callable = |index| ir::Type::Function {
            parameter: Box::new(scalar(index)),
            result: Box::new(scalar(index)),
        };
        let expected =
            ir::Type::Tuple(vec![callable(integer), callable(string)]);
        let input =
            Value::Tuple(Rc::new(vec![result[0].clone(), result[0].clone()]));
        let mut roots = InputRoots::collect(
            &input,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[function.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let calls = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        assert_eq!(calls.calls.len(), 2);
        let mut actual = Vec::new();
        for call in &calls.calls {
            let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Host(declaration),
                ..
            } = &program.bodies[call.site.0].blocks[call.site.1].terminator
            else {
                panic!("actual original Host call")
            };
            assert_eq!(
                program.tables.borrow().declarations[*declaration].label,
                "echo"
            );
            let [ir::Type::Meaning { index, arguments }] =
                call.shape.parameters()
            else {
                let body = &program.bodies[call.site.0];
                let descriptor = shapes[call.site.0].as_ref().unwrap();
                let root=roots.callables.iter().find(|root|matches!(root.value,Value::Function(value) if value.body==call.site.0)).unwrap();
                panic!("one concrete parameter: actual={:?}, hidden={:?}, suffix={:?}, owner={:?}, context={:?}, callable={:?}",call.shape.parameters(),body.hidden,descriptor.parameters,descriptor.owner,root.meanings.as_ref().unwrap().0,descriptor.callable.0);
            };
            assert!(arguments.is_empty());
            assert!(
                matches!(call.shape.result(),ir::Type::Meaning {index:result,arguments} if result==index && arguments.is_empty())
            );
            assert!(
                matches!(call.shape.witnesses(),[ir::Type::Meaning {index:witness,arguments}] if witness==index && arguments.is_empty())
            );
            actual.push(*index);
        }
        assert!(actual.contains(&integer) && actual.contains(&string));
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        assert_eq!(
            roots
                .calls(
                    program,
                    &shapes,
                    &references,
                    &machine,
                    Rc::new(RunMeter::new(exact))
                )
                .unwrap()
                .calls
                .len(),
            2
        );
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                _ => unreachable!(),
            }
            assert!(
                matches!(roots.calls(program,&shapes,&references,&machine,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
        assert_eq!(machine.charged(), fuel);
        assert!(
            matches!(function.meanings.as_slice(),[ir::Type::Parameter(actual)] if *actual==original_witness),
            "the stored polymorphic Rc retains its original existing prefix"
        );
    }

    #[test]
    fn returned_partial_adapters_project_body_results_without_changing_stored_callables(
    ) {
        use crate::embed::{Reply, Request};
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host","pub type M { pub n: Integer }\npub save: a -> ()\nimpl M { op: Integer -> Integer -> (self: Self) -> a }").unwrap();
        let module=crate::parse::parse(crate::lex::lex("use host\npartial = m => m.op\n[f] = [partial (host.M 7)]\ng = f 3\nhost.save (f,g)\nx: Integer = g 4\nx")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut fuel = None;
        for checked in [false, true] {
            let mut machine = Machine::new(None);
            let mut shapes = Vec::new();
            let outcome = crate::vm::admission::evaluate_prepared(
                &mut machine,
                &compiled.program,
                |machine, program, mapping| {
                    shapes.resize_with(program.bodies.len(), || None);
                    for (original, physical) in mapping.iter().enumerate() {
                        if let Some(physical) = physical {
                            shapes[*physical] =
                                Some(Rc::clone(&compiled.shapes[original]));
                        }
                    }
                    if checked {
                        crate::vm::admission::install_shapes(
                            machine,
                            program,
                            mapping,
                            &compiled.shapes,
                            &RunMeter::new(RunLimits::default()),
                        )?;
                        crate::vm::admission::install_meter(
                            machine,
                            Rc::new(RunMeter::new(RunLimits::default())),
                        );
                    }
                    Ok::<_, crate::admission::PrepareError>(())
                },
            )
            .unwrap();
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("stored partial save request")
            };
            {
                let program = machine.program().unwrap();
                assert_eq!(
                    program.tables.borrow().declarations[declaration].label,
                    "save"
                );
                let [Value::Tuple(parts)] = arguments.as_slice() else {
                    panic!("two actual returned/partial adapters")
                };
                for (value, filled) in parts.iter().zip([1, 2]) {
                    let Value::Function(closure) = value else {
                        panic!("adapter")
                    };
                    assert_eq!(closure.filled.len(), filled);
                    let result = program.receiver_contexts[closure.body]
                        .as_ref()
                        .unwrap()
                        .protocol_result
                        .as_ref()
                        .unwrap();
                    let mut callable = &closure.meanings[result.meaning];
                    for _ in 0..result.arity {
                        let ir::Type::Function { result, .. } = callable else {
                            panic!("original full caller callable")
                        };
                        callable = result;
                    }
                    assert!(matches!(
                        callable,
                        ir::Type::Meaning { .. } | ir::Type::Session(_)
                    ));
                }
                if checked {
                    for value in parts.iter() {
                        let Value::Function(closure) = value else {
                            unreachable!()
                        };
                        let meter =
                            Rc::new(RunMeter::new(RunLimits::default()));
                        crate::vm::admission::closure_context(
                            program,
                            &shapes,
                            closure,
                            None,
                            Rc::clone(&meter),
                        )
                        .unwrap();
                        let used = meter.charges();
                        let exact = RunLimits {
                            nodes: used.nodes,
                            edges: used.edges,
                            members: used.members,
                            work: used.work,
                        };
                        crate::vm::admission::closure_context(
                            program,
                            &shapes,
                            closure,
                            None,
                            Rc::new(RunMeter::new(exact)),
                        )
                        .unwrap();
                        // With no callable specialization, the peel is the last
                        // allocating step: one less edge refuses its final layer.
                        assert!(matches!(
                            crate::vm::admission::closure_context(
                                program,
                                &shapes,
                                closure,
                                None,
                                Rc::new(RunMeter::new(RunLimits {
                                    edges: exact.edges - 1,
                                    ..exact
                                }))
                            ),
                            Err(RunError::LimitExceeded {
                                bound: RunBound::Edges,
                                ..
                            })
                        ));
                    }
                    let (parameters, _, _) =
                        crate::vm::admission::pending_shape(&machine).unwrap();
                    assert_eq!(parameters.len(), 1);
                    let prelude = Prelude::new(&program.tables.borrow());
                    let mut roots = InputRoots::collect(
                        &arguments[0],
                        &parameters[0],
                        &program.tables.borrow(),
                        &prelude,
                        Rc::new(RunMeter::new(RunLimits::default())),
                    )
                    .unwrap();
                    let meter = Rc::new(RunMeter::new(RunLimits::default()));
                    let before = machine.charged();
                    roots
                        .closure_parts(
                            program,
                            &shapes,
                            &prelude,
                            Rc::clone(&meter),
                        )
                        .unwrap();
                    let used = meter.charges();
                    let exact = RunLimits {
                        nodes: used.nodes,
                        edges: used.edges,
                        members: used.members,
                        work: used.work,
                    };
                    for bound in [
                        None,
                        Some(RunBound::Nodes),
                        Some(RunBound::Edges),
                        Some(RunBound::Work),
                    ] {
                        let mut limits = exact;
                        match bound {
                            Some(RunBound::Nodes) => limits.nodes -= 1,
                            Some(RunBound::Edges) => limits.edges -= 1,
                            Some(RunBound::Work) => limits.work -= 1,
                            _ => (),
                        }
                        let mut trial = InputRoots::collect(
                            &arguments[0],
                            &parameters[0],
                            &program.tables.borrow(),
                            &prelude,
                            Rc::new(RunMeter::new(RunLimits::default())),
                        )
                        .unwrap();
                        let result = trial.closure_parts(
                            program,
                            &shapes,
                            &prelude,
                            Rc::new(RunMeter::new(limits)),
                        );
                        if let Some(bound) = bound {
                            assert!(
                                matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                            );
                        } else {
                            result.unwrap();
                        }
                        assert_eq!(machine.charged(), before);
                    }
                    assert_eq!(roots.callables.len(), 2);
                    for root in &roots.callables {
                        let Value::Function(closure) = root.value else {
                            unreachable!()
                        };
                        let result = program.receiver_contexts[closure.body]
                            .as_ref()
                            .unwrap()
                            .protocol_result
                            .as_ref()
                            .unwrap();
                        assert!(matches!(closure.meanings[result.meaning],ir::Type::Function {..}),"pure body projection never peels the stored callable");
                        assert!(
                            matches!(&root.meanings.as_ref().unwrap().0[result.meaning],ir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer && arguments.is_empty()),
                            "scratch uses the entered Integer result"
                        );
                    }
                    let bodies = roots
                        .callables
                        .iter()
                        .map(|root| {
                            if let Value::Function(closure) = root.value {
                                closure.body
                            } else {
                                unreachable!()
                            }
                        })
                        .collect::<Vec<_>>();
                    let references = crate::vm::admission::program_references(
                        program,
                        &shapes,
                        &bodies,
                        Rc::new(RunMeter::new(RunLimits::default())),
                    )
                    .unwrap();
                    let calls = roots
                        .calls(
                            program,
                            &shapes,
                            &references,
                            &machine,
                            Rc::new(RunMeter::new(RunLimits::default())),
                        )
                        .unwrap();
                    assert_eq!(calls.calls.len(), 2);
                    for call in calls.calls {
                        assert_eq!(call.shape.parameters().len(), 3);
                        assert!(
                            matches!(call.shape.result(),ir::Type::Meaning {index,..} if Some(*index)==prelude.integer)
                        );
                        assert!(
                            matches!(call.shape.witnesses(),[ir::Type::Meaning {index,..}] if Some(*index)==prelude.integer),
                            "adapter witnesses: {:?}",
                            call.shape.witnesses()
                        );
                    }
                }
            }
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) =
                machine.reply(&compiled.program, Reply::Value(Ok(Value::Unit)))
            else {
                panic!("full adapter invocation")
            };
            assert_eq!(
                machine.program().unwrap().tables.borrow().declarations
                    [declaration]
                    .label,
                "op"
            );
            assert!(matches!(
                arguments.as_slice(),
                [Value::Int(3), Value::Int(4), Value::Record(_)]
            ));
            if checked {
                let (parameters, result, witnesses) =
                    crate::vm::admission::pending_shape(&machine).unwrap();
                let prelude =
                    Prelude::new(&machine.program().unwrap().tables.borrow());
                assert_eq!(parameters.len(), 3);
                assert!(
                    matches!(result,ir::Type::Meaning {index,..} if Some(*index)==prelude.integer)
                );
                assert!(
                    matches!(witnesses,[ir::Type::Meaning {index,..}] if Some(*index)==prelude.integer)
                );
            }
            assert!(matches!(
                machine
                    .reply(&compiled.program, Reply::Value(Ok(Value::Int(42)))),
                Outcome::Done(Ok(Value::Int(42)))
            ));
            if let Some(previous) = fuel {
                assert_eq!(
                    machine.charged(),
                    previous,
                    "shared peel preserves original runtime fuel"
                );
            } else {
                fuel = Some(machine.charged());
            }
        }
    }

    #[test]
    fn two_hop_body_calls_keep_distinct_inner_contexts_and_recursive_contexts_terminate(
    ) {
        for (source, recursive) in [
            (
                "inner = x => echo x\nouter = x => inner x\n(outer, 7, \"s\")",
                false,
            ),
            (
                "f = n => if n == 0 { n } else { f (n - 1) }\n(f, 7, \"s\")",
                true,
            ),
        ] {
            let mut declarations = crate::decl::Declarations::new();
            declarations.commands("pub echo: a -> a").unwrap();
            let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit = crate::check::check(
                &module,
                &declarations,
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let compiled = crate::compile::admission::compile(
                &unit,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let mut machine = Machine::new(None);
            let mut shapes = Vec::new();
            let outcome = crate::vm::admission::evaluate_prepared(
                &mut machine,
                &compiled.program,
                |_, program, mapping| {
                    shapes.resize_with(program.bodies.len(), || None);
                    for (original, physical) in mapping.iter().enumerate() {
                        if let Some(physical) = physical {
                            shapes[*physical] =
                                Some(Rc::clone(&compiled.shapes[original]));
                        }
                    }
                    Ok::<_, crate::admission::PrepareError>(())
                },
            )
            .unwrap();
            let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
                panic!("genuine stored source functions")
            };
            let Value::Function(function) = &result[0] else {
                panic!("root function")
            };
            let program = machine.program().unwrap();
            let tables = program.tables.borrow();
            let prelude = Prelude::new(&tables);
            let integer = prelude.integer.unwrap();
            let string = prelude.string.unwrap();
            let scalar = |index| ir::Type::Meaning {
                index,
                arguments: Vec::new(),
            };
            let callable = |index| ir::Type::Function {
                parameter: Box::new(scalar(index)),
                result: Box::new(scalar(index)),
            };
            let input = if recursive {
                result[0].clone()
            } else {
                Value::Tuple(Rc::new(vec![
                    result[0].clone(),
                    result[0].clone(),
                ]))
            };
            let expected = if recursive {
                callable(integer)
            } else {
                ir::Type::Tuple(vec![callable(integer), callable(string)])
            };
            let mut roots = InputRoots::collect(
                &input,
                &expected,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            drop(tables);
            roots
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            let references = crate::vm::admission::program_references(
                program,
                &shapes,
                &[function.body],
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let fuel = machine.charged();
            let trace = roots
                .calls(
                    program,
                    &shapes,
                    &references,
                    &machine,
                    Rc::clone(&meter),
                )
                .unwrap();
            if recursive {
                // The generic scalar comparison and subtraction also enter
                // their selected rows; the recursive body keeps one context.
                assert_eq!(trace.contexts.iter().filter(|context| context.body == function.body).count(),1,"same recursive body/witness/provenance reaches the existing context");
                assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(target),..} if target==function.body)));
                assert!(trace.calls.iter().all(|call| call.context == 0 || trace.contexts[call.context].body != function.body));
            } else {
                let host = trace
                    .calls
                    .iter()
                    .filter(|call| {
                        matches!(
                            program.bodies[call.site.0].blocks[call.site.1]
                                .terminator,
                            crate::mir::Terminator::Call {
                                callee: crate::mir::Callee::Host(_),
                                ..
                            }
                        )
                    })
                    .collect::<Vec<_>>();
                assert_eq!(
                    host.len(),
                    2,
                    "inner Host site under two outer invocations"
                );
                assert_eq!(host[0].site, host[1].site);
                assert_ne!(host[0].context, host[1].context);
                assert_eq!(
                    trace.contexts[host[0].context].body,
                    trace.contexts[host[1].context].body
                );
                let mut actual = Vec::new();
                for call in host {
                    let [ir::Type::Meaning { index, .. }] =
                        call.shape.parameters()
                    else {
                        panic!("concrete inner parameter")
                    };
                    assert!(
                        matches!(call.shape.result(),ir::Type::Meaning {index:result,..} if result==index)
                    );
                    assert!(
                        matches!(call.shape.witnesses(),[ir::Type::Meaning {index:witness,..}] if witness==index)
                    );
                    actual.push(*index);
                }
                assert!(actual.contains(&integer) && actual.contains(&string));
            }
            let used = meter.charges();
            let exact = RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            };
            assert_eq!(
                roots
                    .calls(
                        program,
                        &shapes,
                        &references,
                        &machine,
                        Rc::new(RunMeter::new(exact))
                    )
                    .unwrap()
                    .contexts
                    .len(),
                trace.contexts.len()
            );
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => limits.nodes -= 1,
                    RunBound::Edges => limits.edges -= 1,
                    RunBound::Work => limits.work -= 1,
                    _ => unreachable!(),
                }
                assert!(
                    matches!(roots.calls(program,&shapes,&references,&machine,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
            assert_eq!(machine.charged(), fuel);
        }
    }

    #[test]
    fn original_generic_value_thunks_and_written_receiver_adapters_enter_static_contexts(
    ) {
        for (source,adapter) in [
            ("echoer = x => echo x\nalias = echoer\nouter = x => alias x\n(outer, 7, \"s\")",false),
            ("type Token<T>: Eq { unit: () }\nimpl Token<a>: Eq { eq = other self => { ignored = tick ()\nTrue } }\nx: Token<Integer> = Token ()\n(x.eq, 7, \"s\")",true),
        ] {
            let mut declarations=crate::decl::Declarations::new();
            declarations.commands("pub echo: a -> a\npub tick: () -> Integer").unwrap();
            let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
            let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let mut machine=Machine::new(None);let mut shapes=Vec::new();
            let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
                shapes.resize_with(program.bodies.len(),||None);
                for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
                Ok::<_,crate::admission::PrepareError>(())
            }).unwrap();
            let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("original stored callable")};
            let Value::Function(function)=&result[0] else {panic!("actual function")};
            let program=machine.program().unwrap();let tables=program.tables.borrow();let prelude=Prelude::new(&tables);
            let integer=prelude.integer.unwrap();
            let parameter=if adapter {
                let token=tables.meanings.iter().position(|meaning|meaning.label=="Token").unwrap();
                ir::Type::Meaning {index:token,arguments:vec![ir::Type::Meaning {index:integer,arguments:Vec::new()}]}
            } else {ir::Type::Meaning {index:integer,arguments:Vec::new()}};
            let result_type=if adapter {prelude.bool.unwrap()} else {integer};
            let expected=ir::Type::Function {parameter:Box::new(parameter),result:Box::new(ir::Type::Meaning {index:result_type,arguments:Vec::new()})};
            let mut roots=InputRoots::collect(&result[0],&expected,&tables,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();drop(tables);
            roots.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let references=crate::vm::admission::program_references(program,&shapes,&[function.body],Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let fuel=machine.charged();
            let trace=roots.calls(program,&shapes,&references,&machine,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
            let static_calls=trace.calls.iter().filter(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(_),..})).collect::<Vec<_>>();
            assert!(!static_calls.is_empty(),"fixture must reach original static producer");
            if adapter {
                assert!(static_calls.iter().any(|call|shapes[call.site.0].as_ref().unwrap().calls.iter().any(|original|original.block==call.site.1&&original.instantiation.is_none())),"written adapter has authentic absent direct-use evidence");
                assert!(trace.calls.iter().any(|call|matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[*index].label=="tick") && matches!(call.shape.parameters(),[ir::Type::Unit]) && matches!(call.shape.result(),ir::Type::Meaning {index,..} if *index==integer)));
            } else {
                assert!(static_calls.iter().any(|call|matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(target),args,..} if args.is_empty()&&program.bodies[*target].arity==0)),"generic alias uses the original zero-argument value thunk");
            }
            assert_eq!(machine.charged(),fuel);
        }
    }

    #[test]
    fn original_open_wrapper_capture_enters_the_actual_callback_context() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex("make = _ => { pair = a b => echo (a,b)\npair --b 2 }\n(make (), 7, \"s\")")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
            panic!("source open callback")
        };
        let Value::Function(wrapper) = &result[0] else {
            panic!("open wrapper")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let string = prelude.string.unwrap();
        let scalar = |index| ir::Type::Meaning {
            index,
            arguments: Vec::new(),
        };
        let original = wrapper.meanings.clone();
        let strong = Rc::strong_count(wrapper);
        let fuel = machine.charged();
        for expected_first in [integer, string] {
            let expected = ir::Type::Function {
                parameter: Box::new(scalar(expected_first)),
                result: Box::new(ir::Type::Tuple(vec![
                    scalar(expected_first),
                    scalar(integer),
                ])),
            };
            let mut roots = InputRoots::collect(
                &result[0],
                &expected,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            roots
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            let bodies = roots
                .callables
                .iter()
                .map(|root| {
                    let Value::Function(closure) = root.value else {
                        unreachable!()
                    };
                    closure.body
                })
                .collect::<Vec<_>>();
            assert!(
                bodies.iter().any(|body| *body != wrapper.body),
                "actual captured callback is structurally validated"
            );
            let references = crate::vm::admission::program_references(
                program,
                &shapes,
                &bodies,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            // Start semantic execution at the requested outer callback only.
            // Its previously validated captured functions must be reached by edges.
            roots.callables.truncate(1);
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let trace = roots
                .calls(
                    program,
                    &shapes,
                    &references,
                    &machine,
                    Rc::clone(&meter),
                )
                .unwrap();
            assert!(
                trace.calls.iter().any(|call| call.site.0 == wrapper.body
                    && matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Value(
                                crate::mir::Operand::Capture(_)
                            ),
                            ..
                        }
                    )),
                "actual original wrapper captures its value callee"
            );
            let host = trace
                .calls
                .iter()
                .find(|call| {
                    matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Host(_),
                            ..
                        }
                    )
                })
                .expect("Value edge reaches inner Host code");
            assert_ne!(host.site.0, wrapper.body);
            let pair = |ty: &ir::Type| {
                assert!(
                    matches!(ty,ir::Type::Tuple(parts) if matches!(parts.as_slice(),[ir::Type::Meaning {index:first,..},ir::Type::Meaning {index:second,..}] if *first==expected_first&&*second==integer))
                )
            };
            assert_eq!(host.shape.parameters().len(), 1);
            pair(&host.shape.parameters()[0]);
            pair(host.shape.result());
            assert_eq!(host.shape.witnesses().len(), 1);
            pair(&host.shape.witnesses()[0]);
            let used = meter.charges();
            let exact = RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            };
            roots
                .calls(
                    program,
                    &shapes,
                    &references,
                    &machine,
                    Rc::new(RunMeter::new(exact)),
                )
                .unwrap();
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => limits.nodes -= 1,
                    RunBound::Edges => limits.edges -= 1,
                    RunBound::Work => limits.work -= 1,
                    _ => unreachable!(),
                }
                assert!(
                    matches!(roots.calls(program,&shapes,&references,&machine,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
            assert_eq!(wrapper.meanings, original);
            assert_eq!(Rc::strong_count(wrapper), strong);
            assert_eq!(machine.charged(), fuel);
        }
    }

    #[test]
    fn borrowed_local_sources_follow_reachable_branch_and_constructor_definitions(
    ) {
        for (source,roots_count) in [
            ("make = callback => { flag => { v = if flag { Just callback } else { Nothing }\nv | { Just f => f, Nothing => callback } } }\n(make (x => echo x), 7, \"s\")",1),
            ("make = boxed callback => { _ => boxed | { Just f => f, Nothing => callback } }\ncallback = x => echo x\n(make (Just callback) callback, make Nothing callback, 7, \"s\")",2),
        ] {
        let mut declarations=crate::decl::Declarations::new();declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let mut machine=Machine::new(None);let mut shapes=Vec::new();
        let outcome=crate::vm::admission::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("genuine captured branch function")};
        for value in result.iter().take(roots_count) {
        let Value::Function(wrapper)=value else {panic!("branch callback")};
        let mut callbacks=Vec::new();
        crate::vm::admission::visit_values(value,Rc::new(RunMeter::new(RunLimits::default())),|value| {
            if let Value::Function(closure)=value {if !Rc::ptr_eq(closure,wrapper) {callbacks.push(closure);}}
            Ok(())
        }).unwrap();
        assert!(!callbacks.is_empty());
        let program=machine.program().unwrap();let body=&program.bodies[wrapper.body];
        let mut bodies=vec![wrapper.body];bodies.extend(callbacks.iter().map(|closure|closure.body));
        let references=crate::vm::admission::program_references(program,&shapes,&bodies,Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        assert!(body.blocks.iter().any(|block|block.statements.iter().any(|statement|matches!(statement,crate::mir::Statement::Assign(_,crate::mir::Rvalue::Field(..))))));
        let projection=body.blocks.iter().enumerate().find_map(|(block,current)|current.statements.iter().enumerate().find_map(|(statement,operation)| {
            let crate::mir::Statement::Assign(_,crate::mir::Rvalue::Admit {values,..})=operation else {return None};
            let crate::mir::Operand::Local(local)=values[1] else {return None};
            matches!(&body.locals[local].ty,ir::Type::Meaning {index,..} if program.tables.borrow().meanings[*index].label=="Maybe").then_some(((block,statement),values[1]))
        })).expect("original pattern-call supply has typed Maybe provenance");
        let (site,operand)=projection;
        let fuel=machine.charged();let strong=Rc::strong_count(wrapper);
        let meter=Rc::new(RunMeter::new(RunLimits::default()));
        let values=borrowed_values(program,wrapper.body,site,operand,&[0],Some(value),&references,&meter).unwrap();
        let boxed=wrapper.captures.iter().find_map(|value|if let Value::Record(record)=value {Some(record)}else{None});
        if boxed.is_some_and(|record|record.fields.is_empty()) {assert!(values.is_empty(),"Nothing contributes no field source and is not an invalid reference");}
        else {
            assert!(!values.is_empty(),"Just constructor projects its actual captured callback");
            assert!(values.iter().all(|value|matches!(value,Value::Function(actual) if callbacks.iter().any(|callback|Rc::ptr_eq(actual,callback)))));
        }
            let used=meter.charges();let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
            borrowed_values(program,wrapper.body,site,operand,&[0],Some(value),&references,&Rc::new(RunMeter::new(exact))).unwrap();
            for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
                let mut limits=exact;match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,_=>unreachable!()}
                assert!(matches!(borrowed_values(program,wrapper.body,site,operand,&[0],Some(value),&references,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
            }
        // The original Return-local query crosses a real Call.dest. Its full
        // result edge remains a separate requirement, not a borrowed alias.
        for (block,current) in body.blocks.iter().enumerate() {
            if matches!(current.terminator,crate::mir::Terminator::Return) {
                assert!(borrowed_values(program,wrapper.body,(block,current.statements.len()),crate::mir::Operand::Local(0),&[],Some(value),&references,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap().is_empty());
            }
        }
        if roots_count==1 {
            // Mechanical definition/CFG negatives, never compiled, admitted, or
            // executed. The genuine branch discovery assertions are above.
            use crate::mir::{Block,Operand,Rvalue,Statement,Terminator};
            let mut graph=program.clone();let node=body.node;
            let constant=graph.constants.iter().position(|value|matches!(value,Value::Int(7))).unwrap();
            let capture=wrapper.captures.iter().position(|value|matches!(value,Value::Function(_))).unwrap();
            let mut filled=wrapper.as_ref().clone();filled.filled=vec![Value::Function(Rc::clone(callbacks[0]))];
            let filled=Value::Function(Rc::new(filled));
            let reachable=[(wrapper.body,0),(wrapper.body,1)];
            for boundary in 0..4 {
                graph.bodies[wrapper.body].blocks=vec![
                    Block {statements:vec![Statement::Assign(1,Rvalue::Use(Operand::Const(constant)))],nodes:vec![node;2],terminator:Terminator::Goto(1)},
                    Block {statements:Vec::new(),nodes:vec![node],terminator:Terminator::Return},
                    Block {statements:vec![Statement::Assign(1,Rvalue::Use(Operand::Capture(capture)))],nodes:vec![node;2],terminator:Terminator::Goto(1)},
                ];
                match boundary {
                    0=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Assign(1,Rvalue::Use(Operand::Const(constant)))),
                    1=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Enter {entry:usize::MAX,value:Operand::Local(1)}),
                    2=>graph.bodies[wrapper.body].blocks[0].terminator=Terminator::Call {callee:crate::mir::Callee::Body(wrapper.body),args:Vec::new(),meanings:Vec::new(),dest:1,target:1},
                    3=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Assign(1,Rvalue::Admit {values:[Operand::Capture(capture),Operand::Const(constant)],spot:0})),
                    _=>unreachable!(),
                }
                let before=graph.bodies[wrapper.body].blocks[1].statements.len();
                let sources=borrowed_values(&graph,wrapper.body,(1,before),Operand::Local(1),&[],Some(&filled),&reachable,&Rc::new(RunMeter::new(RunLimits::default())));
                if boundary==1 {assert!(matches!(sources,Err(RunError::InvalidReference {..})),"invalid Enter never resurrects a stale filled source");continue;}
                let sources=sources.unwrap();
                if boundary==0 {assert!(matches!(sources.as_slice(),[Value::Int(7)]),"last Assign replaces the initial filled source");}
                else {assert!(sources.is_empty(),"guard/call definitions and unreachable predecessors cannot resurrect a stale filled source: {boundary}");}
            }
        }
        assert_eq!(Rc::strong_count(wrapper),strong);assert_eq!(machine.charged(),fuel);
        }
        }
    }

    #[test]
    fn created_admitted_returned_callables_reach_their_actual_host_context() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module=crate::parse::parse(crate::lex::lex("make = callback => { flag => { v = if flag { Just callback } else { Nothing }\nselected = v | { Just f => f, Nothing => callback }\nn: Integer = 7\nselected n } }\n(make (x => echo x), 7, \"s\")")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
            panic!("original higher-order source")
        };
        let Value::Function(wrapper) = &result[0] else {
            panic!("actual source wrapper")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.bool.unwrap(),
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &result[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let host=trace.calls.iter().find(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(_),..})).expect("created/admitted/returned Value path reaches actual callback Host");
        assert_ne!(host.site.0, wrapper.body);
        assert!(
            matches!(host.shape.parameters(),[ir::Type::Meaning {index,..}] if *index==integer)
        );
        assert!(
            matches!(host.shape.result(),ir::Type::Meaning {index,..} if *index==integer)
        );
        assert!(
            matches!(host.shape.witnesses(),[ir::Type::Meaning {index,..}] if *index==integer)
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn neutral_admit_projection_keeps_exact_candidates_and_does_not_widen_arguments(
    ) {
        admit_projection(false);
    }

    #[test]
    fn guarded_admit_keeps_the_original_selected_guard_and_argument_transform()
    {
        admit_projection(true);
    }

    fn admit_projection(guarded_supported: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host","pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }\npub echo: Integer -> Integer").unwrap();
        let prefix="use host\nget_op = m => m.op\nguarded = get_op (host.M 7)\nchoose = plain guarded argument flag => { selected = if flag { plain } else { guarded }\nselected argument }\n";
        let application =
            "choose (f => host.echo 7) guarded (x => host.echo 7)";
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{prefix}({application}, 7, \"s\")"),
            declarations.clone(),
        );
        if guarded_supported {
            let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
                "{prefix}{application}"
            )))
            .unwrap();
            let unit = crate::check::check(
                &module,
                &declarations,
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let executed = crate::compile::compile(&unit);
            let mut control = Machine::new(None);
            control
                .begin_with_input(
                    &executed,
                    Prelude::new(&executed.tables.borrow()).bool(false),
                )
                .unwrap();
            let mut before = None;
            let mut transformed = false;
            let mut requests = 0;
            let mut done = false;
            for _ in 0..10_000 {
                let stop = control.next_stop();
                let joined = control.program().unwrap();
                for frame in control.frames() {
                    if let crate::vm::Frame::Body(frame) = frame {
                        if let Some(crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Admit { values, spot },
                        )) = joined.bodies[frame.body].blocks[frame.block]
                            .statements
                            .get(frame.statement)
                        {
                            let read = |operand| match operand {
                                crate::mir::Operand::Local(index) => {
                                    frame.locals.get(index)
                                }
                                crate::mir::Operand::Capture(index) => {
                                    frame.captures.get(index)
                                }
                                crate::mir::Operand::Const(index) => {
                                    joined.constants.get(index)
                                }
                                _ => None,
                            };
                            if let (
                                Some(Value::Function(callee)),
                                Some(Value::Function(argument)),
                            ) = (read(values[0]), read(values[1]))
                            {
                                if let Some(entry) = joined.receiver_contexts
                                    [callee.body]
                                    .as_ref()
                                    .and_then(|context| context.input_contract)
                                {
                                    let position = spot + callee.filled.len();
                                    if callee.guards.iter().any(|guard| {
                                        guard.entry == entry
                                            && guard.spot == position
                                    }) {
                                        before = Some((
                                            Rc::clone(callee),
                                            Rc::clone(argument),
                                            entry,
                                            position,
                                        ));
                                    }
                                }
                            }
                        }
                        if let Some((callee, argument, entry, position)) =
                            &before
                        {
                            for value in &frame.locals {
                                let Value::Tuple(parts) = value else {
                                    continue;
                                };
                                let [Value::Function(after), Value::Function(admitted)] =
                                    parts.as_slice()
                                else {
                                    continue;
                                };
                                if after.body != callee.body
                                    || admitted.body != argument.body
                                    || Rc::ptr_eq(after, callee)
                                    || Rc::ptr_eq(admitted, argument)
                                {
                                    continue;
                                }
                                let selected = callee
                                    .guards
                                    .iter()
                                    .filter(|guard| {
                                        guard.entry == *entry
                                            && guard.spot == *position
                                    })
                                    .collect::<Vec<_>>();
                                if after.guards.len() + selected.len()
                                    == callee.guards.len()
                                    && after.guards.iter().all(|guard| {
                                        guard.entry != *entry
                                            || guard.spot != *position
                                    })
                                    && admitted.guards.len()
                                        > argument.guards.len()
                                    && selected.iter().any(|original| {
                                        admitted.guards.last().is_some_and(
                                            |guard| {
                                                guard.entry == original.entry
                                                    && Rc::ptr_eq(
                                                        &guard.witnesses,
                                                        &original.witnesses,
                                                    )
                                            },
                                        )
                                    })
                                {
                                    transformed = true;
                                }
                            }
                        }
                    }
                }
                match stop {
                    crate::vm::Stop::Request(crate::embed::Request::Call {
                        declaration,
                        arguments,
                        ..
                    }) => {
                        assert_eq!(
                            joined.tables.borrow().declarations[declaration]
                                .label,
                            "op"
                        );
                        assert!(arguments.iter().any(|value|matches!(value,Value::Function(closure) if !closure.guards.is_empty())));
                        requests += 1;
                        control.answer(crate::embed::Reply::Value(Ok(
                            Value::Int(7),
                        )));
                    }
                    crate::vm::Stop::Done(result) => {
                        assert!(matches!(result, Ok(Value::Int(7))));
                        done = true;
                        break;
                    }
                    crate::vm::Stop::Before(_)
                    | crate::vm::Stop::After(_, _) => {}
                    _ => panic!("only original declared op is requested"),
                }
            }
            assert!(done&&before.is_some()&&transformed,"original selected receiver guard must move from private callee to argument before op");
            assert_eq!(requests, 1);
        }
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.bool.unwrap(),
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "choose")
            .unwrap();
        let body = program.definitions[definition].unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == body)
            .unwrap();
        let source = |index| {
            let Some(ArgumentSource::Sources(sources)) = trace.contexts
                [context]
                .arguments
                .get(index)
                .and_then(Option::as_ref)
            else {
                panic!("canonical actual argument")
            };
            let [ValueSource::Value(value)] = sources.as_slice() else {
                panic!("one actual source")
            };
            *value
        };
        let plain = source(0);
        let guarded = source(1);
        let argument = source(2);
        let (
            Value::Function(plain_closure),
            Value::Function(guarded_closure),
            Value::Function(_),
        ) = (plain, guarded, argument)
        else {
            panic!("three genuine function arguments")
        };
        assert!(program.receiver_contexts[plain_closure.body]
            .as_ref()
            .is_none_or(|context| context.input_contract.is_none()));
        assert!(program.receiver_contexts[guarded_closure.body].as_ref().is_some_and(|context|context.input_contract.is_some()),"guarded body={} binding={:?} filled={} captures={:?} guards={:?} adapters={:?}",guarded_closure.body,program.bodies[guarded_closure.body].binding,guarded_closure.filled.len(),guarded_closure.captures.iter().map(|value|if let Value::Function(closure)=value {Some((closure.body,program.bodies[closure.body].binding.as_ref().map(|binding|(binding.callee_capture,binding.open.len())),program.receiver_contexts[closure.body].as_ref().and_then(|context|context.input_contract)))}else{None}).collect::<Vec<_>>(),guarded_closure.guards.iter().map(|guard|(guard.entry,guard.spot)).collect::<Vec<_>>(),program.receiver_adapters.iter().map(|adapter|(adapter.body,program.receiver_contexts[adapter.body].as_ref().and_then(|context|context.input_contract))).collect::<Vec<_>>());
        let (block, statement, tuple, admit_spot) = program.bodies[body]
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, current)| {
                current.statements.iter().enumerate().find_map(
                    |(statement, operation)| {
                        if let crate::mir::Statement::Assign(
                            tuple,
                            crate::mir::Rvalue::Admit { spot, .. },
                        ) = operation
                        {
                            Some((block, statement, *tuple, *spot))
                        } else {
                            None
                        }
                    },
                )
            })
            .unwrap();
        let entry = program.receiver_contexts[guarded_closure.body]
            .as_ref()
            .unwrap()
            .input_contract
            .unwrap();
        let position = admit_spot + guarded_closure.filled.len();
        let Value::Function(argument_closure) = argument else {
            unreachable!()
        };
        for (fields, part) in [(vec![0], 0), (vec![1], 1)] {
            let (sources, complete) = trace
                .sources(
                    program,
                    &references,
                    OperandUse { default: None,
                        context,
                        block,
                        before: statement + 1,
                        operand: crate::mir::Operand::Local(tuple),
                        fields,
                    },
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(complete,"qualified guarded Admit must preserve complete original callee/argument transformations");
            if part == 0 {
                assert!(sources.iter().any(|source|matches!(source,ValueSource::Value(value) if core::ptr::eq(*value,plain))));
                let changed = sources
                    .iter()
                    .find_map(|source| {
                        if let ValueSource::View(index) = source {
                            let view = &trace.views[*index];
                            (view.source == ValueSource::Value(guarded))
                                .then_some(view)
                        } else {
                            None
                        }
                    })
                    .expect("selected private callee");
                let remaining = guarded_closure
                    .guards
                    .iter()
                    .filter(|guard| {
                        guard.entry != entry || guard.spot != position
                    })
                    .collect::<Vec<_>>();
                assert_eq!(changed.guards.len(), remaining.len());
                assert_eq!(changed.supplied, guarded_closure.filled.len());
                for (guard, original) in changed.guards.iter().zip(remaining) {
                    assert!(
                        matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
                    );
                    assert!(guard.path.is_empty());
                    assert_eq!(guard.spot, original.spot);
                }
            } else {
                assert!(sources.iter().any(|source|matches!(source,ValueSource::Value(value) if core::ptr::eq(*value,argument))));
                let changed = sources
                    .iter()
                    .find_map(|source| {
                        if let ValueSource::View(index) = source {
                            let view = &trace.views[*index];
                            (view.source == ValueSource::Value(argument))
                                .then_some(view)
                        } else {
                            None
                        }
                    })
                    .expect("guarded argument alternative");
                let mut next = 0;
                for original in &argument_closure.guards {
                    let guard = &changed.guards[next];
                    assert!(
                        matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
                    );
                    assert!(guard.path.is_empty());
                    assert_eq!(guard.spot, original.spot);
                    next += 1;
                }
                for original in guarded_closure.guards.iter().filter(|guard| {
                    guard.entry == entry && guard.spot == position
                }) {
                    let mut predicate = &original.predicate;
                    let mut path = Vec::new();
                    let mut spot = argument_closure.filled.len();
                    while let ir::Predicate::Function { parameter, result } =
                        predicate
                    {
                        if !matches!(&**parameter,ir::Predicate::All(parts) if parts.is_empty())
                        {
                            let guard = &changed.guards[next];
                            assert!(
                                matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
                            );
                            let mut expected = path.clone();
                            expected.push(false);
                            assert_eq!(guard.path, expected);
                            assert_eq!(guard.spot, spot);
                            let witness = trace
                                .guard_witnesses(
                                    guard.root,
                                    program,
                                    &Rc::new(RunMeter::new(
                                        RunLimits::default(),
                                    )),
                                )
                                .unwrap();
                            assert!(Rc::ptr_eq(&witness, &original.witnesses));
                            next += 1;
                        }
                        path.push(true);
                        spot += 1;
                        predicate = result;
                    }
                }
                assert_eq!(changed.guards.len(), next);
                assert!(next > argument_closure.guards.len());
            }
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn guarded_admit_rebuilds_actual_nested_binding_capture_paths() {
        fn path<'a>(
            program: &crate::mir::Program,
            root: &'a Rc<Closure>,
        ) -> Vec<&'a Rc<Closure>> {
            let mut values = Vec::new();
            let mut current = root;
            for _ in 0..8 {
                values.push(current);
                let Some(binding) = &program.bodies[current.body].binding
                else {
                    return values;
                };
                let Value::Function(child) =
                    &current.captures[binding.callee_capture]
                else {
                    panic!("original binding captures callable")
                };
                current = child;
            }
            panic!("bounded original binding fixture");
        }
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("methods","pub type Checked: Integer where self < 10\npub type M { pub n: Integer }\nimpl M { op: (enabled: Bool) -> (a: Integer) -> (b: Integer) -> (n: Checked) -> (self: Self) -> Integer }").unwrap();
        let source="use methods\nget = m => m.op\nf = get (methods.M 7)\ng = f 2\nh = g 3\napply = argument => { next = h argument\nTrue | next }\nwrapper = _ => apply 7\n";
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations.clone(),
        );
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        control.begin(&executed);
        let mut before = None;
        let mut rebuilt = false;
        let mut requests = 0;
        let mut done = false;
        for _ in 0..10_000 {
            let stop = control.next_stop();
            let joined = control.program().unwrap();
            for frame in control.frames() {
                if let crate::vm::Frame::Body(frame) = frame {
                    if let Some(crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Admit { values, spot },
                    )) = joined.bodies[frame.body].blocks[frame.block]
                        .statements
                        .get(frame.statement)
                    {
                        {
                            let callee = match values[0] {
                                crate::mir::Operand::Local(local) => {
                                    frame.locals.get(local)
                                }
                                crate::mir::Operand::Capture(index) => {
                                    frame.captures.get(index)
                                }
                                crate::mir::Operand::Global(index) => control
                                    .globals()
                                    .find_map(|(current, value)| {
                                        (current == index).then_some(value)
                                    }),
                                _ => None,
                            };
                            if let Some(Value::Function(callee)) = callee {
                                let original = path(joined, callee);
                                if original.len() == 3 {
                                    let mut relative = *spot;
                                    for parent in &original[..2] {
                                        let binding = joined.bodies
                                            [parent.body]
                                            .binding
                                            .as_ref()
                                            .unwrap();
                                        relative = binding.open
                                            [relative + parent.filled.len()];
                                    }
                                    let leaf = original[2];
                                    let entry = joined.receiver_contexts
                                        [leaf.body]
                                        .as_ref()
                                        .unwrap()
                                        .input_contract
                                        .unwrap();
                                    let position = relative + leaf.filled.len();
                                    if leaf.guards.iter().any(|guard| {
                                        guard.entry == entry
                                            && guard.spot == position
                                    }) {
                                        before = Some((
                                            Rc::clone(callee),
                                            entry,
                                            position,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                    if let Some((original, entry, position)) = &before {
                        for value in &frame.locals {
                            let Value::Tuple(parts) = value else {
                                continue;
                            };
                            let [Value::Function(changed), Value::Int(7)] =
                                parts.as_slice()
                            else {
                                continue;
                            };
                            if changed.body != original.body
                                || Rc::ptr_eq(changed, original)
                            {
                                continue;
                            }
                            let old = path(joined, original);
                            let new = path(joined, changed);
                            if old.len() != new.len() {
                                continue;
                            }
                            for (a, b) in old.iter().zip(&new) {
                                assert_eq!(a.body, b.body);
                                assert!(!Rc::ptr_eq(a, b));
                                if let Some(binding) =
                                    &joined.bodies[a.body].binding
                                {
                                    for (index, (a, b)) in a
                                        .captures
                                        .iter()
                                        .zip(&b.captures)
                                        .enumerate()
                                    {
                                        if index != binding.callee_capture {
                                            assert_eq!(a, b);
                                        }
                                    }
                                }
                            }
                            let leaf = old.last().unwrap();
                            let changed = new.last().unwrap();
                            let selected = leaf
                                .guards
                                .iter()
                                .filter(|guard| {
                                    guard.entry == *entry
                                        && guard.spot == *position
                                })
                                .count();
                            assert_eq!(
                                changed.guards.len() + selected,
                                leaf.guards.len()
                            );
                            assert!(changed
                                .guards
                                .iter()
                                .all(|guard| guard.entry != *entry
                                    || guard.spot != *position));
                            rebuilt = true;
                        }
                    }
                }
            }
            match stop {
                crate::vm::Stop::Request(crate::embed::Request::Call {
                    declaration,
                    ..
                }) => {
                    assert_eq!(
                        joined.tables.borrow().declarations[declaration].label,
                        "op"
                    );
                    requests += 1;
                    control
                        .answer(crate::embed::Reply::Value(Ok(Value::Int(7))));
                }
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
                _ => panic!("original op only"),
            }
        }
        assert!(done && rebuilt && before.is_some());
        assert_eq!(requests, 1);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let h = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "h")
            .unwrap();
        let (_, Value::Function(h)) =
            machine.globals().find(|(index, _)| *index == h).unwrap()
        else {
            panic!("actual retained h")
        };
        let original = path(program, h);
        assert_eq!(original.len(), 3);
        let apply = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "apply")
            .and_then(|index| program.definitions[index])
            .unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let charged = meter.charges();
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == apply)
            .unwrap();
        let (block, statement, tuple, spot) = program.bodies[apply]
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, value)| {
                value.statements.iter().enumerate().find_map(
                    |(statement, value)| {
                        if let crate::mir::Statement::Assign(
                            local,
                            crate::mir::Rvalue::Admit { spot, .. },
                        ) = value
                        {
                            Some((block, statement, *local, *spot))
                        } else {
                            None
                        }
                    },
                )
            })
            .unwrap();
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context,
                    block,
                    before: statement + 1,
                    operand: crate::mir::Operand::Local(tuple),
                    fields: alloc::vec![0],
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(complete,"original projected Integer argument is callback-free; missing opaque/callable provenance remains pending");
        let mut source = *sources
            .iter()
            .find(|source| matches!(source, ValueSource::View(_)))
            .expect("rebuilt binding source");
        let rebuilt = source;
        for prior in &original[..2] {
            let ValueSource::View(index) = source else {
                panic!("changed parent view")
            };
            let view = &trace.views[index];
            assert_eq!(trace.view_body(view, program).unwrap(), prior.body);
            let binding = program.bodies[prior.body].binding.as_ref().unwrap();
            assert_eq!(view.captures.len(), 1);
            assert_eq!(view.captures[0].0, binding.callee_capture);
            source = view.captures[0].1;
        }
        let ValueSource::View(index) = source else {
            panic!("changed leaf view")
        };
        let mut relative = spot;
        for parent in &original[..2] {
            relative =
                program.bodies[parent.body].binding.as_ref().unwrap().open
                    [relative + parent.filled.len()];
        }
        let leaf = original[2];
        let position = relative + leaf.filled.len();
        let entry = program.receiver_contexts[leaf.body]
            .as_ref()
            .unwrap()
            .input_contract
            .unwrap();
        let remaining = leaf
            .guards
            .iter()
            .filter(|guard| guard.entry != entry || guard.spot != position)
            .collect::<Vec<_>>();
        let changed = &trace.views[index];
        assert_eq!(changed.guards.len(), remaining.len());
        for (guard, original) in changed.guards.iter().zip(remaining) {
            assert!(
                matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
            );
            assert!(guard.path.is_empty());
            assert_eq!(guard.spot, original.spot);
        }
        assert_eq!(changed.supplied, leaf.filled.len());
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut overlay = trace
            .view_state(rebuilt, program, &shapes, &meter)
            .unwrap()
            .unwrap();
        let slot = program.bodies[original[0].body]
            .binding
            .as_ref()
            .unwrap()
            .callee_capture;
        let child = overlay
            .captures
            .iter()
            .find(|(index, _)| *index == slot)
            .unwrap()
            .1;
        let other = (0..original[0].captures.len())
            .find(|index| *index != slot)
            .expect("actual unrelated stored binding argument");
        let alias = ValueSource::Value(&original[0].captures[other]);
        Trace::replace_capture(&mut overlay, other, alias, &meter).unwrap();
        Trace::replace_capture(&mut overlay, slot, child, &meter).unwrap();
        Trace::replace_capture(&mut overlay, slot, child, &meter).unwrap();
        assert_eq!(overlay.captures.len(), 2);
        assert!(overlay.captures[0].0 < overlay.captures[1].0);
        assert!(overlay.captures.contains(&(other, alias)));
        assert!(overlay.captures.contains(&(slot, child)));
        let overlay = trace.insert_view(overlay, &meter).unwrap();
        meter.nodes(1).unwrap();
        let mut pending = Vec::new();
        assert!(trace
            .read_capture(
                &mut pending,
                ValueSource::View(overlay),
                slot,
                &[],
                0,
                program,
                &meter
            )
            .unwrap());
        assert!(matches!(pending.as_slice(),[SourceWork::Emit {source,..}] if *source==child),"actual rebuilt callee overlay takes priority over the original captured alias");
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            charged,
            trace.calls.len(),
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn constructed_receiver_fields_preserve_the_original_callback_requirement()
    {
        constructed_callback_receiver(true);
    }

    #[test]
    fn constructed_receiver_missing_field_source_stays_pending() {
        constructed_callback_receiver(false);
    }

    fn constructed_callback_receiver(known: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands("pub echo: Integer -> Integer")
            .unwrap();
        let prefix="type M { callback: Integer -> Integer }\nimpl M { op = number text self => self.callback number }\ninvoke = receiver number text => receiver.op number text\n";
        let source = alloc::format!(
            "{prefix}{}",
            if known {
                "wrapper = _ => invoke (M (n => echo n)) 13 \"word\"\n"
            } else {
                "wrapper = callback => invoke (M callback) 13 \"word\"\n"
            }
        );
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}{}",
            if known {
                "wrapper ()"
            } else {
                "wrapper (n => echo n)"
            }
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = control.run(&executed)
        else {
            panic!("original field callback")
        };
        assert_eq!(
            control.program().unwrap().tables.borrow().declarations
                [declaration]
                .label,
            "echo"
        );
        assert!(matches!(arguments.as_slice(), [Value::Int(13)]));
        assert!(matches!(
            control.reply(
                &executed,
                crate::embed::Reply::Value(Ok(Value::Int(7)))
            ),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}actual: Integer -> Integer = n => echo n\n(wrapper, actual, 7, \"s\")"),
            declarations,
        );
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = ir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        };
        let parameter = if known {
            ir::Type::Unit
        } else {
            ir::Type::Function {
                parameter: Box::new(integer.clone()),
                result: Box::new(integer.clone()),
            }
        };
        let expected = ir::Type::Function {
            parameter: Box::new(parameter),
            result: Box::new(integer),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        assert!(program.bodies[wrapper.body].blocks.iter().flat_map(|block|&block.statements).any(|statement|matches!(statement,crate::mir::Statement::Assign(_,crate::mir::Rvalue::Construct {fields,..}) if fields.len()==1)));
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == wrapper.body)
            .unwrap();
        let (block, statement) = program.bodies[wrapper.body]
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, value)| {
                value.statements.iter().enumerate().find_map(
                    |(statement, value)| {
                        matches!(
                            value,
                            crate::mir::Statement::Assign(
                                _,
                                crate::mir::Rvalue::Construct { .. }
                            )
                        )
                        .then_some((block, statement))
                    },
                )
            })
            .unwrap();
        let ready = trace
            .preflight_source(
                ValueSource::Aggregate { kind: AggregateKind::Record,
                    context,
                    block,
                    statement,
                },
                program,
                &references,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert_eq!(ready,known,"a future callback input must not be certified as current field provenance");
        let mut malformed = program.clone();
        let crate::mir::Statement::Assign(
            _,
            crate::mir::Rvalue::Construct { fields, .. },
        ) = &mut malformed.bodies[wrapper.body].blocks[block].statements
            [statement]
        else {
            unreachable!()
        };
        fields[0] = crate::mir::Operand::Const(usize::MAX);
        assert!(matches!(
            crate::vm::admission::program_references(
                &malformed,
                &shapes,
                &[wrapper.body],
                Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidReference { .. })
        ));
        if known {
            assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="echo")),"original callback field reaches its host call");
            let mut missing = program.clone();
            let crate::mir::Statement::Assign(
                _,
                crate::mir::Rvalue::Construct { fields, .. },
            ) = &missing.bodies[wrapper.body].blocks[block].statements
                [statement]
            else {
                unreachable!()
            };
            let crate::mir::Operand::Local(callback) = fields[0] else {
                panic!("actual emitted callback local")
            };
            let scalar = missing
                .constants
                .iter()
                .position(|value| matches!(value, Value::Int(_)))
                .unwrap();
            let prior=missing.bodies[wrapper.body].blocks[block].statements[..statement].iter_mut().find(|value|matches!(value,crate::mir::Statement::Assign(local,_) if *local==callback)).unwrap();
            *prior = crate::mir::Statement::Assign(
                callback,
                crate::mir::Rvalue::Field(
                    crate::mir::Operand::Const(scalar),
                    usize::MAX,
                ),
            );
            let missing_references = crate::vm::admission::program_references(
                &missing,
                &shapes,
                &[wrapper.body],
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let mut missing_trace = roots
                .calls(
                    &missing,
                    &shapes,
                    &missing_references,
                    &machine,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            let context = missing_trace
                .contexts
                .iter()
                .position(|context| context.body == wrapper.body)
                .unwrap();
            let (found, complete) = missing_trace
                .sources(
                    &missing,
                    &missing_references,
                    OperandUse { default: None,
                        context,
                        block,
                        before: statement,
                        operand: crate::mir::Operand::Local(callback),
                        fields: Vec::new(),
                    },
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(found.is_empty()&&!complete,"shared projection owner cannot certify a missing field source as complete-empty");
            assert!(!missing_trace.preflight_source(ValueSource::Aggregate { kind: AggregateKind::Record,context,block,statement},&missing,&missing_references,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap(),"impossible projected field has no source, not a primitive empty proof");
            assert!(trace.calls.iter().any(|call|call.targets.iter().any(|target|trace.contexts[*target].arguments.iter().any(|argument|matches!(argument,Some(ArgumentSource::Sources(sources)) if sources.iter().any(|source|matches!(source,ValueSource::Aggregate { kind: AggregateKind::Record,..})))))));
        }
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            meter.charges(),
            trace.calls.len(),
        );
        if !known {
            let ir::Type::Function { parameter, .. } = &expected else {
                unreachable!()
            };
            let mut admitted = InputRoots::typed(
                &values[1],
                parameter,
                &program.tables.borrow(),
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            admitted
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(!trace
                .preflight_source(
                    ValueSource::Aggregate { kind: AggregateKind::Record,
                        context,
                        block,
                        statement
                    },
                    program,
                    &references,
                    &Rc::new(RunMeter::new(RunLimits::default()))
                )
                .unwrap());
            trace.contexts[context].arguments.resize_with(1, || None);
            trace.contexts[context].arguments[0] =
                Some(ArgumentSource::Sources(alloc::vec![ValueSource::Value(
                    &values[1]
                )]));
            assert!(
                trace
                    .preflight_source(
                        ValueSource::Aggregate { kind: AggregateKind::Record,
                            context,
                            block,
                            statement
                        },
                        program,
                        &references,
                        &Rc::new(RunMeter::new(RunLimits::default()))
                    )
                    .unwrap(),
                "a fresh query observes the newly validated callback source"
            );
        }
        assert_eq!(machine.charged(), fuel);
    }

    fn admit_capture_projection(
        block: &crate::mir::Block,
        mut before: usize,
        mut operand: crate::mir::Operand,
    ) -> Option<(usize, usize)> {
        loop {
            let crate::mir::Operand::Local(local) = operand else {
                return None;
            };
            let (index, value) = block.statements[..before]
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, statement)| match statement {
                    crate::mir::Statement::Assign(target, value)
                        if *target == local =>
                    {
                        Some((index, value))
                    }
                    _ => None,
                })?;
            match value {
                crate::mir::Rvalue::Use(value) => {
                    operand = *value;
                    before = index;
                }
                crate::mir::Rvalue::Field(
                    crate::mir::Operand::Local(tuple),
                    part,
                ) => {
                    let admitted = block.statements[..index].iter().rev()
                        .any(|statement| matches!(statement,
                            crate::mir::Statement::Assign(target, crate::mir::Rvalue::Admit {..}) if target == tuple));
                    return admitted.then_some((*tuple, *part));
                }
                _ => return None,
            }
        }
    }

    #[test]
    fn repeated_function_guards_preserve_actual_bound_aliases_and_order() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub arg: () -> Integer\npub recall: () -> a")
            .unwrap();
        declarations.module("methods", "pub type Positive: Integer where self > 0\npub type Small: Integer where self < 10\npub type M { pub n: Integer }\nimpl M { first: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer, second: (enabled: Bool) -> (callback: ((Small -> Integer) -> Integer)) -> (self: Self) -> Integer }").unwrap();
        let source = "use host\nuse methods\nget_first = m => m.first\nget_second = m => m.second\nfirst = get_first (methods.M 7)\nsecond = get_second (methods.M 7)\noriginal = fn => fn (host.arg ())\nid = value => value\nraw: (Integer -> Integer) -> Integer = id original\nfirst raw\nmiddle: (Integer -> Integer) -> Integer = host.recall ()\nwrapper = _ => { next = second middle\nTrue | next }\n";
        let factory = alloc::format!("{source}(wrapper, raw, middle, second)");
        let module = crate::parse::parse(crate::lex::lex(&factory)).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let mut outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let mut saved = None;
        let mut requests = Vec::new();
        let values = loop {
            match outcome {
                Outcome::Request(crate::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label =
                        machine.program().unwrap().tables.borrow().declarations
                            [declaration]
                            .label
                            .clone();
                    let reply = match label.as_str() {
                        "first" => {
                            let [Value::Function(value), _] =
                                arguments.as_slice()
                            else {
                                panic!("original first argument");
                            };
                            assert_eq!(value.guards.len(), 1);
                            assert_eq!(value.guards[0].spot, 0);
                            saved = Some(Value::Function(Rc::clone(value)));
                            Value::Int(7)
                        }
                        "recall" => saved.as_ref().unwrap().clone(),
                        _ => panic!(
                            "factory only executes first/recall: {label}"
                        ),
                    };
                    requests.push(label);
                    outcome = machine.reply(
                        &compiled.program,
                        crate::embed::Reply::Value(Ok(reply)),
                    );
                }
                Outcome::Done(Ok(Value::Tuple(values))) => break values,
                other => panic!("original factory outcome: {other:?}"),
            }
        };
        assert_eq!(requests, ["first", "recall"]);
        let [Value::Function(wrapper), Value::Function(raw), Value::Function(middle), Value::Function(second)] =
            values.as_slice()
        else {
            panic!("original stored aliases");
        };
        let Value::Function(saved) = saved.as_ref().unwrap() else {
            unreachable!()
        };
        assert!(Rc::ptr_eq(saved, middle));
        assert!(!Rc::ptr_eq(raw, middle));
        assert_eq!(raw.body, middle.body);
        assert!(raw.guards.is_empty());
        assert_eq!(middle.guards.len(), 1);
        let program = machine.program().unwrap();
        assert_eq!(program.bodies[second.body].arity, 3);
        assert_eq!(second.filled.len(), 1);
        let selected = second
            .guards
            .iter()
            .filter(|guard| {
                guard.spot == 2
                    && matches!(guard.predicate, ir::Predicate::Function { .. })
            })
            .collect::<Vec<_>>();
        assert_eq!(selected.len(), 1);
        let selected = selected[0];
        let raw_state = (raw.meanings.as_ptr(), raw.guards.as_ptr());
        let middle_state = (middle.meanings.as_ptr(), middle.guards.as_ptr());
        let second_state = (second.meanings.as_ptr(), second.guards.as_ptr());
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        control.begin(&executed);
        let mut first_copy = None;
        let mut captured = None;
        let mut published = None;
        let mut rebuilt = false;
        let mut order = Vec::new();
        let mut done = false;
        for _ in 0..10_000 {
            let stop = control.next_stop();
            let joined = control.program().unwrap();
            for frame in control.frames() {
                let crate::vm::Frame::Body(frame) = frame else {
                    continue;
                };
                for value in &frame.locals {
                    let Value::Function(binding) = value else {
                        continue;
                    };
                    let Some(layout) = &joined.bodies[binding.body].binding
                    else {
                        continue;
                    };
                    if binding.captures.len() != 2 {
                        continue;
                    }
                    let Value::Function(private) =
                        &binding.captures[layout.callee_capture]
                    else {
                        continue;
                    };
                    let Value::Function(argument) =
                        &binding.captures[1 - layout.callee_capture]
                    else {
                        continue;
                    };
                    if argument.guards.len() == 2 && private.filled.len() == 1 {
                        let second = joined
                            .tables
                            .borrow()
                            .definitions
                            .iter()
                            .position(|definition| definition.label == "second")
                            .unwrap();
                        let (_, Value::Function(owner)) = control
                            .globals()
                            .find(|(index, _)| *index == second)
                            .unwrap()
                        else {
                            unreachable!()
                        };
                        if private.body != owner.body {
                            continue;
                        }
                        let remaining = owner
                            .guards
                            .iter()
                            .filter(|guard| {
                                guard.spot != 2
                                    || !matches!(
                                        guard.predicate,
                                        ir::Predicate::Function { .. }
                                    )
                            })
                            .collect::<Vec<_>>();
                        assert!(joined.bodies[frame.body].blocks.iter()
                            .flat_map(|block| &block.statements).any(|statement|
                                matches!(statement, crate::mir::Statement::Assign(_,
                                    crate::mir::Rvalue::Closure {body, ..}) if *body == binding.body)),
                            "observe the actual wrapper's published binding and private call copy");
                        if private.guards.len() == remaining.len() {
                            for (guard, original) in
                                private.guards.iter().zip(remaining)
                            {
                                assert_eq!(guard.entry, original.entry);
                                assert_eq!(guard.spot, original.spot);
                                assert_eq!(guard.predicate, original.predicate);
                                assert!(Rc::ptr_eq(
                                    &guard.witnesses,
                                    &original.witnesses
                                ));
                            }
                            assert!(!Rc::ptr_eq(private, owner));
                            if published.is_none() {
                                published = Some(Rc::clone(binding));
                                captured = Some(Rc::clone(argument));
                            }
                        } else {
                            assert!(private.guards.is_empty());
                            let original: &Rc<Closure> = published.as_ref()
                                .expect("callback-only binding was published before Bool supply");
                            assert!(!Rc::ptr_eq(binding, original));
                            let Value::Function(previous) =
                                &original.captures[layout.callee_capture]
                            else {
                                unreachable!()
                            };
                            assert_eq!(previous.guards.len(), 1);
                            assert_eq!(previous.guards[0].spot, 1);
                            assert!(!Rc::ptr_eq(private, previous));
                            assert!(Rc::ptr_eq(
                                argument,
                                captured.as_ref().unwrap()
                            ));
                            rebuilt = true;
                        }
                    }
                }
            }
            match stop {
                crate::vm::Stop::Request(crate::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label = joined.tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                    let reply = match label.as_str() {
                        "first" => {
                            first_copy = Some(arguments[0].clone());
                            Value::Int(7)
                        }
                        "recall" => first_copy.as_ref().unwrap().clone(),
                        "second" => {
                            let [_, Value::Function(changed), _] =
                                arguments.as_slice()
                            else {
                                panic!("original second callback");
                            };
                            let Value::Function(previous) =
                                first_copy.as_ref().unwrap()
                            else {
                                unreachable!()
                            };
                            assert!(Rc::ptr_eq(
                                changed,
                                captured.as_ref().unwrap()
                            ));
                            assert!(!Rc::ptr_eq(changed, previous));
                            assert_eq!(previous.guards.len(), 1);
                            assert_eq!(changed.guards.len(), 2);
                            assert_eq!(
                                changed.guards[0].entry,
                                previous.guards[0].entry
                            );
                            assert_eq!(
                                changed.guards[0].predicate,
                                previous.guards[0].predicate
                            );
                            assert!(Rc::ptr_eq(
                                &changed.guards[0].witnesses,
                                &previous.guards[0].witnesses
                            ));
                            let second = joined
                                .tables
                                .borrow()
                                .definitions
                                .iter()
                                .position(|definition| {
                                    definition.label == "second"
                                })
                                .unwrap();
                            let (_, Value::Function(owner)) = control
                                .globals()
                                .find(|(index, _)| *index == second)
                                .unwrap()
                            else {
                                unreachable!()
                            };
                            let selected = owner
                                .guards
                                .iter()
                                .find(|guard| {
                                    guard.spot == 2
                                        && matches!(
                                            guard.predicate,
                                            ir::Predicate::Function { .. }
                                        )
                                })
                                .unwrap();
                            let ir::Predicate::Function { parameter, .. } =
                                &selected.predicate
                            else {
                                panic!("original Function contract");
                            };
                            assert_eq!(changed.guards[1].entry, selected.entry);
                            assert_eq!(
                                &changed.guards[1].predicate,
                                &**parameter
                            );
                            assert!(Rc::ptr_eq(
                                &changed.guards[1].witnesses,
                                &selected.witnesses
                            ));
                            assert!(changed
                                .guards
                                .iter()
                                .all(|guard| guard.spot == 0));
                            Value::Int(7)
                        }
                        _ => panic!("no guarded callback is invoked: {label}"),
                    };
                    order.push(label);
                    control.answer(crate::embed::Reply::Value(Ok(reply)));
                }
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => (),
                _ => panic!("original declared requests only"),
            }
        }
        assert!(done && published.is_some() && captured.is_some() && rebuilt);
        assert_eq!(order, ["first", "recall", "second"]);
        let fuel = machine.charged();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let (body, capture) = program.bodies[wrapper.body]
            .blocks
            .iter()
            .find_map(|block| {
                block.statements.iter().enumerate().find_map(
                    |(statement, value)| {
                        let crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Closure {
                                body, captures, ..
                            },
                        ) = value
                        else {
                            return None;
                        };
                        let binding = program.bodies[*body].binding.as_ref()?;
                        let (tuple, part) = admit_capture_projection(
                            block,
                            statement,
                            captures[binding.callee_capture],
                        )?;
                        assert_eq!(part, 0);
                        let capture = captures.iter().position(|capture| {
                            admit_capture_projection(block, statement, *capture)
                                == Some((tuple, 1))
                        })?;
                        Some((*body, capture))
                    },
                )
            })
            .expect(
                "actual nonprefix binding captures matching Admit Fields0/1",
            );
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == body)
            .expect("actual binding entry");
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context,
                    block: 0,
                    before: 0,
                    operand: crate::mir::Operand::Capture(capture),
                    fields: Vec::new(),
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(complete);
        let [ValueSource::View(index)] = sources.as_slice() else {
            panic!("actual rebuilt binding callback source");
        };
        let guarded = &trace.views[*index];
        assert!(
            matches!(guarded.source, ValueSource::Value(Value::Function(value))
            if Rc::ptr_eq(value, middle))
        );
        assert_eq!(guarded.guards.len(), 2);
        assert!(matches!(guarded.guards[0].root, GuardRoot::Retained(value)
            if core::ptr::eq(value, &middle.guards[0])));
        assert!(guarded.guards[0].path.is_empty());
        assert_eq!(guarded.guards[0].spot, 0);
        assert!(matches!(guarded.guards[1].root, GuardRoot::Retained(value)
            if core::ptr::eq(value, selected)));
        assert_eq!(guarded.guards[1].path, [false]);
        assert_eq!(guarded.guards[1].spot, 0);
        for (guard, witness) in guarded
            .guards
            .iter()
            .zip([&middle.guards[0].witnesses, &selected.witnesses])
        {
            assert!(Rc::ptr_eq(
                &trace
                    .guard_witnesses(
                        guard.root,
                        program,
                        &Rc::new(RunMeter::new(RunLimits::default()))
                    )
                    .unwrap(),
                witness
            ));
        }
        let binding = program.bodies[body].binding.as_ref().unwrap();
        let ValueSource::View(entered) =
            trace.contexts[context].origin.unwrap()
        else {
            panic!("actual rebuilt parent view");
        };
        let rebuilt = &trace.views[entered];
        assert_eq!(rebuilt.captures.len(), 1);
        assert_eq!(rebuilt.captures[0].0, binding.callee_capture);
        let ValueSource::Closure {
            context: creator,
            block,
            statement,
        } = rebuilt.source
        else {
            panic!("original emitted binding owner");
        };
        let crate::mir::Statement::Assign(
            _,
            crate::mir::Rvalue::Closure { captures, .. },
        ) = &program.bodies[trace.contexts[creator].body].blocks[block]
            .statements[statement]
        else {
            unreachable!()
        };
        let original_callee = captures[binding.callee_capture];
        let original_argument = captures[capture];
        let query_meter = Rc::new(RunMeter::new(RunLimits::default()));
        let (before, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context: creator,
                    block,
                    before: statement,
                    operand: original_callee,
                    fields: Vec::new(),
                },
                &query_meter,
            )
            .unwrap();
        assert!(complete);
        let [ValueSource::View(before)] = before.as_slice() else {
            panic!("original private callee before Bool supply");
        };
        let original_guards = &trace.views[*before].guards;
        assert_eq!(original_guards.len(), 1);
        assert_eq!(original_guards[0].spot, 1);
        assert!(matches!(original_guards[0].root, GuardRoot::Retained(value)
            if core::ptr::eq(value, &second.guards[0])));
        let (after, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context,
                    block: 0,
                    before: 0,
                    operand: crate::mir::Operand::Capture(
                        binding.callee_capture,
                    ),
                    fields: Vec::new(),
                },
                &query_meter,
            )
            .unwrap();
        assert!(complete);
        let [ValueSource::View(after)] = after.as_slice() else {
            panic!("rebuilt private callee after Bool supply");
        };
        assert_ne!(before, after);
        assert!(trace.views[*after].guards.is_empty());
        assert_eq!(trace.views[*before].guards.len(), 1);
        let (original, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context: creator,
                    block,
                    before: statement,
                    operand: original_argument,
                    fields: Vec::new(),
                },
                &query_meter,
            )
            .unwrap();
        assert!(complete);
        assert!(
            original == sources,
            "parent rebuild preserves transformed callback identity"
        );
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            meter.charges(),
            trace.calls.len(),
        );
        assert_eq!((raw.meanings.as_ptr(), raw.guards.as_ptr()), raw_state);
        assert_eq!(
            (middle.meanings.as_ptr(), middle.guards.as_ptr()),
            middle_state
        );
        assert_eq!(
            (second.meanings.as_ptr(), second.guards.as_ptr()),
            second_state
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn nonprefix_binding_fields_retain_actual_admit_projection_chains() {
        nonprefix_binding_chain(3, true);
    }

    #[test]
    fn deep_nonprefix_admission_chains_use_the_source_worklist() {
        extern crate std;
        const CHILD: &str = "FIPE_ADMISSION_SOURCE_CHAIN_CHILD";
        if std::env::var_os(CHILD).is_some() {
            std::thread::Builder::new()
                .stack_size(512 * 1024)
                .spawn(|| nonprefix_binding_chain(32, false))
                .unwrap()
                .join()
                .unwrap();
            return;
        }
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "admission::graph::tests::deep_nonprefix_admission_chains_use_the_source_worklist", "--nocapture", "--test-threads=1"])
            .env(CHILD, "1").status().unwrap();
        assert!(
            status.success(),
            "owned small-stack source-chain child: {status}"
        );
    }

    fn nonprefix_binding_chain(depth: usize, full_quotas: bool) {
        extern crate std;
        std::eprintln!("SOURCE_CHAIN setup depth={depth}");
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands("pub echo: Integer -> Integer")
            .unwrap();
        declarations.module("methods", "pub type Positive: Integer where self > 0\npub type M { pub callback: Bool -> Integer }\nimpl M { op: (enabled: Bool) -> (callback: Positive -> Integer) -> (self: Self) -> Integer }").unwrap();
        let mut source = alloc::string::String::from(
            "use methods\nget = receiver => receiver.op\nwrapper = _ => {\nm0 = methods.M (_ => 0)\n",
        );
        for index in 0..=depth {
            source.push_str(&alloc::format!(
                "f{index} = get m{index}\ng{index} = f{index} (n => echo n)\n",
            ));
            if index < depth {
                source.push_str(&alloc::format!(
                    "m{} = methods.M g{index}\n",
                    index + 1,
                ));
            }
        }
        source.push_str(&alloc::format!("True | g{depth}\n}}\n"));
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = control.run(&executed)
        else {
            panic!("original final operation");
        };
        assert_eq!(
            control.program().unwrap().tables.borrow().declarations
                [declaration]
                .label,
            "op"
        );
        let [_, Value::Function(callback), Value::Record(receiver)] =
            arguments.as_slice()
        else {
            panic!("original bound callback and receiver");
        };
        assert!(!callback.guards.is_empty());
        let mut receiver = receiver.as_ref();
        let joined = control.program().unwrap();
        for _ in 0..depth {
            let [Value::Function(binding)] = receiver.fields.as_slice() else {
                panic!("original nested binding field");
            };
            let layout = joined.bodies[binding.body].binding.as_ref().unwrap();
            let Value::Function(callee) =
                &binding.captures[layout.callee_capture]
            else {
                panic!("original private callee capture");
            };
            let [Value::Record(previous)] = callee.filled.as_slice() else {
                panic!("original filled receiver");
            };
            receiver = previous;
        }
        assert!(matches!(
            control.reply(
                &executed,
                crate::embed::Reply::Value(Ok(Value::Int(7)))
            ),
            Outcome::Done(Ok(Value::Int(7)))
        ));

        std::eprintln!("SOURCE_CHAIN original execution depth={depth}");
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations,
        );
        let program = machine.program().unwrap();
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        let mut linked = 0;
        for block in &program.bodies[wrapper.body].blocks {
            for (statement, value) in block.statements.iter().enumerate() {
                let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { body, captures, .. },
                ) = value
                else {
                    continue;
                };
                let Some(binding) = &program.bodies[*body].binding else {
                    continue;
                };
                let Some((tuple, 0)) = admit_capture_projection(
                    block,
                    statement,
                    captures[binding.callee_capture],
                ) else {
                    continue;
                };
                assert!(captures
                    .iter()
                    .any(|capture| admit_capture_projection(block, statement, *capture)
                        == Some((tuple, 1))));
                linked += 1;
            }
        }
        assert_eq!(
            linked,
            depth + 1,
            "nonprefix wrappers retain Admit Fields0/1 directly in captures"
        );
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let meaning = tables
            .meanings
            .iter()
            .position(|meaning| {
                meaning.label == "M"
                    && tables.namespaces[meaning.namespace] == "methods"
            })
            .unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let limits = if full_quotas {
            RunLimits::default()
        } else {
            RunLimits {
                nodes: 8_000_000,
                edges: 32_000_000,
                work: 1_000_000_000,
                ..RunLimits::default()
            }
        };
        std::eprintln!(
            "SOURCE_CHAIN MIR qualified depth={depth} links={linked}"
        );
        let meter = Rc::new(RunMeter::new(limits));
        let trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == wrapper.body)
            .unwrap();
        let constructors = program.bodies[wrapper.body].blocks.iter().enumerate()
            .flat_map(|(block, value)| value.statements.iter().enumerate()
                .filter_map(move |(statement, value)| matches!(value,
                    crate::mir::Statement::Assign(_, crate::mir::Rvalue::Construct {meaning: actual, ..}) if *actual == meaning)
                    .then_some((block, statement)))).collect::<Vec<_>>();
        assert_eq!(constructors.len(), depth + 1);
        let (block, statement) = *constructors.last().unwrap();
        std::eprintln!("SOURCE_CHAIN graph ready depth={depth}");
        let source = ValueSource::Aggregate { kind: AggregateKind::Record,
            context,
            block,
            statement,
        };
        // Reset only proof owners; source program, values and VM remain shared.
        let snapshot = || {
            let setup = Rc::new(RunMeter::new(limits));
            setup.nodes(5).unwrap();
            let extent = trace.contexts.len() + trace.calls.len() + trace.views.len()
                + 2 * trace.guard_entries.len() + 3 * trace.outputs.len();
            setup.edges(extent).unwrap();
            setup.work(u64::try_from(extent).unwrap()).unwrap();
            for context in &trace.contexts {
                setup.nodes(1).unwrap();
                setup.edges(context.arguments.len()).unwrap();
                setup
                    .work(u64::try_from(context.arguments.len()).unwrap())
                    .unwrap();
            }
            setup.nodes(trace.outputs.len()).unwrap();
            for call in &trace.calls {
                setup.nodes(2).unwrap();
                let extent = call.targets.len() + call.results.len();
                setup.edges(extent).unwrap();
                setup.work(u64::try_from(extent).unwrap()).unwrap();
            }
            Trace {
                contexts: trace
                    .contexts
                    .iter()
                    .map(|context| Context {
                        entered_by: context.entered_by,
                        returned_complete: context.returned_complete,
                        body: context.body,
                        meanings: Rc::clone(&context.meanings),
                        origin: context.origin,
                        arguments: context
                            .arguments
                            .iter()
                            .map(|source| {
                                source
                                    .as_ref()
                                    .map(|source| source.copied(&setup))
                                    .transpose()
                                    .unwrap()
                            })
                            .collect(),
                    })
                    .collect(),
                calls: trace
                    .calls
                    .iter()
                    .map(|call| Call {
                        site: call.site,
                        context: call.context,
                        shape: Rc::clone(&call.shape),
                        targets: call.targets.clone(),
                        results: call.results.clone(),
                        complete: call.complete,
                    })
                    .collect(),
                guard_entries: trace.guard_entries.clone(),
                outputs: trace.outputs.clone(),
                mapped_outputs: trace.mapped_snapshot(&setup).unwrap(),
                defaults: trace.default_snapshot(&setup).unwrap(),
                views: trace
                    .views
                    .iter()
                    .map(|view| view.copied(&setup).unwrap())
                    .collect(),
                shapes: trace.shapes,
                machine: trace.machine,
                prepared: trace.prepared,
                prelude: Rc::clone(&trace.prelude),
            }
        };
        let globals = machine
            .globals()
            .map(|(index, value)| (index, value as *const Value))
            .collect::<Vec<_>>();
        let strong = Rc::strong_count(wrapper);
        let proof = Rc::new(RunMeter::new(limits));
        let mut measured = snapshot();
        std::eprintln!("SOURCE_CHAIN snapshot ready depth={depth}");
        std::eprintln!("SOURCE_CHAIN direct start depth={depth}");
        assert!(measured
            .preflight_source(source, program, &references, &proof)
            .unwrap());
        let used = proof.charges();
        std::eprintln!("SOURCE_CHAIN direct finished depth={depth}");
        drop(measured);
        std::eprintln!("SOURCE_CHAIN measured snapshot dropped depth={depth}");
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        for (bound, zero) in [
            (None, false),
            (Some(RunBound::Nodes), true),
            (Some(RunBound::Edges), true),
            (Some(RunBound::Work), true),
            (Some(RunBound::Nodes), false),
            (Some(RunBound::Edges), false),
            (Some(RunBound::Work), false),
        ] {
            let mut limit = exact;
            match bound {
                Some(RunBound::Nodes) => {
                    limit.nodes = if zero { 0 } else { limit.nodes - 1 }
                }
                Some(RunBound::Edges) => {
                    limit.edges = if zero { 0 } else { limit.edges - 1 }
                }
                Some(RunBound::Work) => {
                    limit.work = if zero { 0 } else { limit.work - 1 }
                }
                _ => (),
            }
            let mut trial = snapshot();
            let result = trial.preflight_source(
                source,
                program,
                &references,
                &Rc::new(RunMeter::new(limit)),
            );
            if let Some(expected) = bound {
                assert!(
                    matches!(result, Err(RunError::LimitExceeded {bound, ..}) if bound == expected)
                );
            } else {
                assert!(result.unwrap());
            }
            drop(trial);
            assert_eq!(machine.charged(), fuel);
            assert_eq!(
                machine
                    .globals()
                    .map(|(index, value)| (index, value as *const Value))
                    .collect::<Vec<_>>(),
                globals
            );
            assert_eq!(Rc::strong_count(wrapper), strong);
        }
        std::eprintln!(
            "SOURCE_CHAIN direct traversal+refusal complete depth={depth}"
        );
        if full_quotas {
            check_graph_quotas(
                &roots,
                program,
                &shapes,
                &references,
                &machine,
                meter.charges(),
                trace.calls.len(),
            );
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn packed_receiver_choices_keep_each_selected_row_and_payload_correlated() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("methods", "pub type Shape where self.op: Integer -> Integer\npub type M: Shape { pub n: Integer }\npub type N: Shape { pub n: Integer }\nimpl M: Shape { op: Integer -> (self: Self) -> Integer }\nimpl N: Shape { op: Integer -> (self: Self) -> Integer }").unwrap();
        let source = "use methods\nleft: methods.Shape = methods.M 7\nright: methods.Shape = methods.N 9\nget = receiver => receiver.op\nwrapper = flag => { receiver = if flag { left } else { right }\ncallable = get receiver\ncallable 13 }\n";
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        for (flag, label, number) in [(true, "M", 7), (false, "N", 9)] {
            let mut control = Machine::new(None);
            let input = Prelude::new(&executed.tables.borrow()).bool(flag);
            let Outcome::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = control.run_with_input(&executed, input).unwrap()
            else {
                panic!("original selected operation");
            };
            let [Value::Int(13), Value::Record(receiver)] =
                arguments.as_slice()
            else {
                panic!("original receiver opening");
            };
            let joined = control.program().unwrap();
            let tables = joined.tables.borrow();
            assert_eq!(tables.meanings[receiver.meaning].label, label);
            assert!(
                matches!(receiver.fields.as_slice(), [Value::Int(n)] if *n == number)
            );
            assert!(tables.dispatch.iter().flat_map(|member| &member.rows)
                .any(|row| matches!(row.target, ir::Implementation::Declared(index)
                    if index == declaration)
                    && matches!(row.receiver, ir::Type::Meaning {index, ..}
                        if index == receiver.meaning)));
            drop(tables);
            assert!(matches!(control.reply(&executed,
                crate::embed::Reply::Value(Ok(Value::Int(number)))),
                Outcome::Done(Ok(Value::Int(n))) if n == number));
        }
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations,
        );
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.bool.unwrap(),
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let full = trace
            .calls
            .iter()
            .find(|call| {
                call.site.0 == wrapper.body
                    && matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Value(_),
                            ..
                        }
                    )
            })
            .unwrap();
        assert!(full.complete);
        assert_eq!(full.targets.len(), 2);
        assert_eq!(full.results.len(), 2);
        assert!(full
            .results
            .iter()
            .all(|result| matches!(result, CallResult::Body(_))));
        let tables = program.tables.borrow();
        let mut rows = Vec::new();
        for target in &full.targets {
            let context = &trace.contexts[*target];
            let adapter = program
                .receiver_adapters
                .iter()
                .find(|adapter| adapter.body == context.body)
                .unwrap();
            let row = &tables.dispatch[adapter.member].rows[adapter.row];
            let ir::Type::Meaning { index, .. } = row.receiver else {
                unreachable!()
            };
            let Some(Some(ArgumentSource::Sources(sources))) =
                context.arguments.first()
            else {
                panic!("entered receiver source");
            };
            let [ValueSource::Value(Value::Record(record))] =
                sources.as_slice()
            else {
                panic!("exactly one opened receiver belongs to each row");
            };
            assert_eq!(record.meaning, index);
            assert!(machine.globals().any(|(_, value)| matches!(value,
                Value::Packed(packed) if core::ptr::eq(packed.value(),
                    match sources[0] { ValueSource::Value(value) => value,
                        _ => unreachable!() }))));
            rows.push((adapter.member, adapter.row));
        }
        assert_ne!(rows[0], rows[1]);
        drop(tables);
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            meter.charges(),
            trace.calls.len(),
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn dynamic_adapter_preserves_full_member_argument_order() {
        dynamic_adapter_full_call(false, false);
    }

    #[test]
    fn dynamic_adapter_opens_the_actual_packed_receiver_before_full_entry() {
        dynamic_adapter_full_call(true, true);
    }

    #[test]
    fn dynamic_adapter_preserves_the_actual_stored_receiver_before_full_entry()
    {
        dynamic_adapter_full_call(false, true);
    }

    fn dynamic_adapter_full_call(packed: bool, stored: bool) {
        let mut declarations = crate::decl::Declarations::new();
        let header = if packed {
            "pub type Shape where self.op: Integer -> String -> Integer\n pub type M: Shape { pub n: Integer }\nimpl M: Shape { op: Integer -> String -> (self: Self) -> Integer }"
        } else {
            "pub type M { pub n: Integer }\nimpl M { op: Integer -> String -> (self: Self) -> Integer }"
        };
        declarations.module("methods", header).unwrap();
        let source = if packed {
            "use methods\nreceiver: methods.Shape = methods.M 7\ninvoke = receiver number text => receiver.op number text\nwrapper = _ => invoke receiver 13 \"word\"\n"
        } else if stored {
            "use methods\nreceiver: methods.M = methods.M 7\ninvoke = receiver number text => receiver.op number text\nwrapper = _ => invoke receiver 13 \"word\"\n"
        } else {
            "use methods\ninvoke = receiver number text => receiver.op number text\nwrapper = _ => invoke (methods.M 7) 13 \"word\"\n"
        };
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = control.run(&executed)
        else {
            panic!("original declared member")
        };
        let joined = control.program().unwrap();
        assert_eq!(
            joined.tables.borrow().declarations[declaration].label,
            "op"
        );
        assert!(matches!(
            arguments.as_slice(),
            [Value::Int(13), Value::Text(_), Value::Record(_)]
        ));
        assert!(matches!(
            control.reply(
                &executed,
                crate::embed::Reply::Value(Ok(Value::Int(7)))
            ),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations,
        );
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        if packed {
            let receiver = tables
                .definitions
                .iter()
                .position(|definition| definition.label == "receiver")
                .unwrap();
            assert!(
                machine.globals().any(|(index, value)| index == receiver
                    && matches!(value, Value::Packed(_))),
                "actual initialized receiver retains its protocol package"
            );
        }
        let prelude = Prelude::new(&tables);
        let invoke = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "invoke")
            .and_then(|index| program.definitions[index])
            .unwrap();
        let (block, from) = program.bodies[invoke]
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, value)| {
                if let crate::mir::Terminator::Call {
                    callee:
                        crate::mir::Callee::Dispatch {
                            witness: crate::mir::Witness::Value(receiver),
                            ..
                        },
                    args,
                    ..
                } = &value.terminator
                {
                    Some((
                        block,
                        args.iter()
                            .position(|operand| operand == receiver)
                            .unwrap(),
                    ))
                } else {
                    None
                }
            })
            .expect("actual dynamic member call");
        assert_eq!(
            from, 0,
            "member syntax emits canonical receiver-first operands"
        );
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Dispatch { member, .. },
            ..
        } = &program.bodies[invoke].blocks[block].terminator
        else {
            unreachable!()
        };
        assert!(
            tables.dispatch[*member]
                .rows
                .iter()
                .any(|row| row.receiver_spot == Some(2)),
            "selected declaration retains self after number and text"
        );
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let producer = trace
            .calls
            .iter()
            .find(|call| call.site == (invoke, block))
            .unwrap();
        assert!(producer.targets.is_empty());
        assert!(producer.results.iter().any(|result|matches!(result,CallResult::View(index) if trace.views[*index].supplied==1)));
        let call = trace
            .calls
            .iter()
            .find(|call| {
                call.site.0 == invoke
                    && matches!(
                        program.bodies[invoke].blocks[call.site.1].terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Value(_),
                            ..
                        }
                    )
            })
            .expect("ordinary full application follows receiver-only Dispatch");
        assert!(
            !call.targets.is_empty(),
            "full adapter enters its original body"
        );
        assert!(call
            .results
            .iter()
            .any(|result| matches!(result, CallResult::Body(_))));
        if packed {
            let receiver = program
                .tables
                .borrow()
                .definitions
                .iter()
                .position(|definition| definition.label == "receiver")
                .unwrap();
            let (_, Value::Packed(original)) = machine
                .globals()
                .find(|(index, _)| *index == receiver)
                .unwrap()
            else {
                unreachable!()
            };
            assert!(call.targets.iter().any(|target|matches!(trace.contexts[*target].arguments.first(),Some(Some(ArgumentSource::Sources(sources))) if sources.iter().any(|source|matches!(source,ValueSource::Value(value) if core::ptr::eq(*value,original.value()))))),"entered adapter receiver is the original opened payload");
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn emitted_unused_function_guards_validate_their_original_test_mapping() {
        emitted_guard_mapping(false);
    }

    #[test]
    fn statically_resolved_unused_receiver_does_not_issue_a_guard() {
        emitted_guard_mapping(true);
    }

    fn emitted_guard_mapping(known_receiver: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("methods","pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }").unwrap();
        let source="use methods\nget = m => m.op\nwrapper = _ => { callable = get (methods.M 7)\ncallable (callback => 7) }\n";
        let source = if known_receiver {
            source.replace("get = m => m.op","get: methods.M -> ((methods.Positive -> Integer) -> Integer) -> Integer = m => m.op")
        } else {
            source.into()
        };
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations.clone(),
        );
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        assert!(wrapper.guards.is_empty());
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        control.begin(&executed);
        let mut guarded = false;
        let mut tested = false;
        let mut done = false;
        let mut requests = 0;
        for _ in 0..10_000 {
            let stop = control.next_stop();
            let joined = control.program().unwrap();
            for frame in control.frames() {
                if let crate::vm::Frame::Body(frame) = frame {
                    tested |= joined
                        .tests
                        .iter()
                        .flatten()
                        .any(|body| *body == frame.body);
                }
            }
            match stop {
                crate::vm::Stop::Request(crate::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    assert_eq!(
                        joined.tables.borrow().declarations[declaration].label,
                        "op"
                    );
                    guarded|=arguments.iter().any(|value|matches!(value,Value::Function(callback) if !callback.guards.is_empty()));
                    requests += 1;
                    control
                        .answer(crate::embed::Reply::Value(Ok(Value::Int(7))));
                }
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
                _ => panic!("only op replies without invoking callback"),
            }
        }
        assert!(done&&guarded!=known_receiver&&!tested&&requests==1,"original unused callback: done={done} guarded={guarded} tested={tested} requests={requests}");
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        if known_receiver {
            assert!(
                !trace.contexts.iter().any(|context| program
                    .tests
                    .iter()
                    .flatten()
                    .any(|body| *body == context.body)),
                "static proof does not execute the dormant predicate"
            );
            assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="op")));
            assert_eq!(machine.charged(), fuel);
            return;
        }
        if !known_receiver {
            let call = trace
                .calls
                .iter()
                .find(|call| {
                    matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Dispatch { .. },
                            ..
                        }
                    )
                })
                .expect("actual dynamic get call");
            assert!(call.targets.is_empty());
            assert!(!call.results.is_empty()&&call.results.iter().all(|result|matches!(result,CallResult::View(index) if trace.views[*index].supplied==1)),"receiver-only supply completes a partial view, not a raw body return");
            let ready = call.complete;
            let context = call.context;
            let (returned, complete) = trace
                .return_sources(
                    program,
                    &references,
                    context,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(!returned.is_empty());
            assert_eq!(complete,ready,"known get result must preserve unresolved receiver-source readiness");
            let full=trace.calls.iter().find(|call|call.site.0==wrapper.body&&call.targets.iter().any(|target|program.receiver_contexts.get(trace.contexts[*target].body).and_then(Option::as_ref).is_some_and(|context|context.input_contract.is_some()))).expect("known emitted callback is preflighted before full receiver entry");
            assert!(full
                .results
                .iter()
                .any(|result| matches!(result, CallResult::Body(_))));
            assert!(full.targets.iter().any(|target|trace.contexts[*target].arguments.iter().any(|argument|matches!(argument,Some(ArgumentSource::Sources(sources)) if sources.iter().any(|source|matches!(source,ValueSource::View(index) if !trace.views[*index].guards.is_empty()))))),"entered receiver retains the actual transformed callback source");
        }
        let tables = program.tables.borrow();
        let mut selected = None;
        for guard in trace.views.iter().flat_map(|view| &view.guards) {
            if !matches!(
                guard.root,
                GuardRoot::Receiver { .. } | GuardRoot::Dispatched { .. }
            ) {
                continue;
            }
            let predicate = trace
                .guard_predicate(
                    guard.root,
                    &guard.path,
                    &tables,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            let witnesses = trace
                .guard_witnesses(
                    guard.root,
                    program,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            crate::vm::admission::test_contexts(
                program,
                &shapes,
                Trace::guard_entry(guard.root),
                predicate,
                &witnesses,
                crate::vm::admission::TestReach::References,
                Rc::new(RunMeter::new(RunLimits::default())),
                |body, _, _| {
                    selected = program
                        .tests
                        .iter()
                        .position(|test| *test == Some(body));
                    Ok(())
                },
            )
            .unwrap();
        }
        let index=selected.unwrap_or_else(||{let get=tables.definitions.iter().position(|definition|definition.label=="get").and_then(|index|program.definitions[index]);let views=trace.views.iter().take(32).map(|view|(trace.view_body(view,program).unwrap(),view.supplied,view.guards.iter().map(|guard|(match guard.root {GuardRoot::Retained(_)=>"retained",GuardRoot::Entry {..}=>"entry",GuardRoot::Receiver {..}=>"receiver",GuardRoot::Dispatched {..}=>"dispatch"},guard.spot)).collect::<Vec<_>>())).collect::<Vec<_>>();panic!("emitted receiver missing known={known_receiver} get={:?} wrapper={:?} views(body,supplied,guards)={views:?}",get.map(|body|&program.bodies[body].blocks),program.bodies[wrapper.body].blocks)});
        assert!(!trace.contexts.iter().any(|context|program.tests[index]==Some(context.body)),"dormant Function template is reference-validated without executable Test reach");
        drop(tables);
        let mut malformed = program.clone();
        malformed.tests[index] = None;
        let mut trial = InputRoots::collect(
            &values[0],
            &expected,
            &malformed.tables.borrow(),
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        trial
            .closure_parts(
                &malformed,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        trial.callables.truncate(1);
        let result = trial.calls(
            &malformed,
            &shapes,
            &references,
            &machine,
            Rc::new(RunMeter::new(RunLimits::default())),
        );
        let outcome = result.as_ref().map(|trace| {
            (trace.contexts.len(), trace.calls.len(), trace.views.len())
        });
        assert!(matches!(&result,Err(RunError::InvalidInputReference {..})),"original emitted guard mapping must fail before execution; foreign Global reports InvalidReference; actual={outcome:?}");
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn callback_result_growth_preserves_both_early_and_later_invocation_sources(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands(
                "pub echo: Integer -> Integer\npub other: Integer -> Integer",
            )
            .unwrap();
        let source="initial: Integer -> Integer = n => echo n\nprovide_other = _ => { callback: Integer -> Integer = n => other n\ncallback }\nchoose = flag => if flag { initial } else { provide_other () }\nrelay = callback => callback\ninvoke = callback => callback 7\nwrapper = flag => invoke (relay (flag | choose))\n";
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations.clone(),
        );
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        for (flag, label) in [(true, "echo"), (false, "other")] {
            let mut control = Machine::new(None);
            let outcome = control
                .run_with_input(
                    &executed,
                    Prelude::new(&executed.tables.borrow()).bool(flag),
                )
                .unwrap();
            let Outcome::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("original chosen callback")
            };
            assert_eq!(
                control.program().unwrap().tables.borrow().declarations
                    [declaration]
                    .label,
                label
            );
            assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
            assert!(matches!(
                control.reply(
                    &executed,
                    crate::embed::Reply::Value(Ok(Value::Int(7)))
                ),
                Outcome::Done(Ok(Value::Int(7)))
            ));
        }
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let body = |name| {
            tables
                .definitions
                .iter()
                .position(|definition| definition.label == name)
                .and_then(|index| program.definitions[index])
                .unwrap()
        };
        let choose = body("choose");
        let later = body("provide_other");
        let invoke = body("invoke");
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.bool.unwrap(),
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let charged = meter.charges();
        let early=trace.calls.iter().position(|call|call.site.0==wrapper.body&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(body),..} if body==invoke)).unwrap();
        let late=trace.calls.iter().position(|call|call.site.0==choose&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(body),..} if body==later)).unwrap();
        assert!(early<late,"invoke source is queried before the later branch has any completed call fact");
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == choose)
            .unwrap();
        let (sources, complete) = trace
            .return_sources(
                program,
                &references,
                context,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            complete && sources.len() == 2,
            "later result must not freeze the earlier known callback subset"
        );
        assert!(trace.contexts.iter().any(|context|context.body==invoke&&matches!(context.arguments.first(),Some(Some(ArgumentSource::Sources(sources))) if sources.len()==2)),"a later canonical invoke context retains both callbacks");
        for label in ["echo", "other"] {
            assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label==label)));
        }
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            charged,
            trace.calls.len(),
        );
    }

    #[test]
    fn projected_primitive_parameters_do_not_certify_missing_opaque_or_callable_sources(
    ) {
        let (machine,values,shapes)=stored_callback_fixture("probe: Integer -> a -> Vec<a> -> (Integer -> Integer) -> Integer = scalar opaque container callback => scalar\n(probe, 7, \"s\")",crate::decl::Declarations::new());
        let Value::Function(probe) = &values[0] else {
            unreachable!()
        };
        let program = machine.program().unwrap();
        assert_eq!(program.bodies[probe.body].arity, 4);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            probe,
            None,
            Rc::clone(&meter),
        )
        .unwrap();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[probe.body],
            Rc::clone(&meter),
        )
        .unwrap();
        let mut trace = Trace {
            contexts: vec![Context {
                entered_by: None,
                returned_complete: false,
                body: probe.body,
                meanings: Rc::new(meanings),
                origin: None,
                arguments: Vec::new(),
            }],
            calls: Vec::new(),
            views: Vec::new(),
            guard_entries: Vec::new(),
            outputs: Vec::new(),
            mapped_outputs: Vec::new(),
            defaults: Vec::new(),
            shapes: &shapes,
            machine: Some(&machine),
            prepared: None,
            prelude: crate::vm::admission::checked_prelude(
                &program.tables.borrow(),
                &meter,
            )
            .unwrap(),
        };
        for empty in [false, true] {
            trace.contexts[0].arguments.clear();
            if empty {
                for _ in 0..4 {
                    trace.contexts[0]
                        .arguments
                        .push(Some(ArgumentSource::Sources(Vec::new())));
                }
            }
            for (local, expected) in
                [(1, true), (2, false), (3, false), (4, false)]
            {
                let (sources, complete) = trace
                    .sources(
                        program,
                        &references,
                        OperandUse { default: None,
                            context: 0,
                            block: 0,
                            before: 0,
                            operand: crate::mir::Operand::Local(local),
                            fields: Vec::new(),
                        },
                        &Rc::new(RunMeter::new(RunLimits::default())),
                    )
                    .unwrap();
                assert!(sources.is_empty());
                assert_eq!(complete,expected,"missing source is proven callback-free only for original projected Integer; local={local} empty={empty}");
            }
            let (sources, complete) = trace
                .sources(
                    program,
                    &references,
                    OperandUse { default: None,
                        context: 0,
                        block: 0,
                        before: 0,
                        operand: crate::mir::Operand::Local(1),
                        fields: vec![0],
                    },
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(
                sources.is_empty() && !complete,
                "whole scalar proof cannot certify a nonexistent field"
            );
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn recursive_forwarding_canonicalizes_callback_sources_without_merging_distinct_callbacks(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands(
                "pub echo: Integer -> Integer\npub other: Integer -> Integer",
            )
            .unwrap();
        let (machine,values,shapes)=stored_callback_fixture("forward = callback n => if n == 0 { callback n } else { forward callback (n - 1) }\na: Integer -> Integer = x => echo x\nb: Integer -> Integer = x => other x\n(forward a, forward b, 7, \"s\")",declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let function = || ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let input =
            Value::Tuple(Rc::new(vec![values[0].clone(), values[1].clone()]));
        let expected = ir::Type::Tuple(vec![function(), function()]);
        let mut roots = InputRoots::collect(
            &input,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "forward")
            .unwrap();
        let body = program.definitions[definition].unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(2);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits {
            nodes: 10_000,
            edges: 40_000,
            members: 1000,
            work: 200_000,
        }));
        let trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        assert_eq!(
            trace
                .contexts
                .iter()
                .filter(|context| context.body == body)
                .count(),
            2,
            "one stable recursive context per distinct actual callback"
        );
        let labels = trace
            .calls
            .iter()
            .filter_map(|call| {
                if let crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Host(index),
                    ..
                } =
                    program.bodies[call.site.0].blocks[call.site.1].terminator
                {
                    Some(
                        program.tables.borrow().declarations[index]
                            .label
                            .clone(),
                    )
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(
            labels.iter().any(|label| label == "echo")
                && labels.iter().any(|label| label == "other")
        );
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(exact)),
            )
            .unwrap();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                _ => unreachable!(),
            }
            assert!(
                matches!(roots.calls(program,&shapes,&references,&machine,Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn mixed_borrowed_and_constructed_containers_keep_both_callback_routes() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands(
                "pub echo: Integer -> Integer\npub other: Integer -> Integer",
            )
            .unwrap();
        let (machine,values,shapes)=stored_callback_fixture("forward = container flag => { value = if flag { container } else { Just (x => other x) }\napply_value = v => v | { Just f => f 7, Nothing => 0 }\napply_value value }\n(forward (Just (x => echo x)), 7, \"s\")",declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.bool.unwrap(),
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        assert!(trace.contexts.iter().any(|context|context.arguments.iter().any(|argument|matches!(argument,Some(ArgumentSource::Sources(sources)) if sources.iter().any(|source|matches!(source,ValueSource::Aggregate { kind: AggregateKind::Record,..}))&&sources.iter().any(|source|matches!(source,ValueSource::Value(Value::Record(_))))))),"canonical container sources retain both the original borrowed value and created branch");
        let labels = trace
            .calls
            .iter()
            .filter_map(|call| {
                if let crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Host(index),
                    ..
                } =
                    program.bodies[call.site.0].blocks[call.site.1].terminator
                {
                    Some(
                        program.tables.borrow().declarations[index]
                            .label
                            .clone(),
                    )
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert!(
            labels.iter().any(|label| label == "echo")
                && labels.iter().any(|label| label == "other")
        );
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            meter.charges(),
            trace.calls.len(),
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn all_neutral_branched_callees_forward_the_original_function_argument() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands("pub echo: Integer -> Integer")
            .unwrap();
        let (machine,values,shapes)=stored_callback_fixture("choose = left right argument flag => { selected = if flag { left } else { right }\nselected argument }\n(choose (f => f 7) (f => f 8) (x => echo x), 7, \"s\")",declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.bool.unwrap(),
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "choose")
            .unwrap();
        let body = program.definitions[definition].unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let context = trace
            .contexts
            .iter()
            .position(|context| context.body == body)
            .unwrap();
        let Some(ArgumentSource::Sources(argument)) = trace.contexts[context]
            .arguments
            .get(2)
            .and_then(Option::as_ref)
        else {
            panic!("original actual callback argument")
        };
        let [ValueSource::Value(argument)] = argument.as_slice() else {
            panic!("one actual callback")
        };
        let argument = *argument;
        let (block, statement, tuple) = program.bodies[body]
            .blocks
            .iter()
            .enumerate()
            .find_map(|(block, current)| {
                current.statements.iter().enumerate().find_map(
                    |(statement, operation)| {
                        if let crate::mir::Statement::Assign(
                            tuple,
                            crate::mir::Rvalue::Admit { .. },
                        ) = operation
                        {
                            Some((block, statement, *tuple))
                        } else {
                            None
                        }
                    },
                )
            })
            .unwrap();
        let query = || OperandUse { default: None,
            context,
            block,
            before: statement + 1,
            operand: crate::mir::Operand::Local(tuple),
            fields: vec![1],
        };
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let (sources, complete) = trace
            .sources(program, &references, query(), &meter)
            .unwrap();
        assert!(complete);
        assert!(
            matches!(sources.as_slice(),[ValueSource::Value(value)] if core::ptr::eq(*value,argument))
        );
        assert!(
            trace.calls.iter().any(|call| matches!(
                program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Host(_),
                    ..
                }
            )),
            "forwarded callback reaches its real Host call"
        );
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        assert!(
            trace
                .sources(
                    program,
                    &references,
                    query(),
                    &Rc::new(RunMeter::new(exact))
                )
                .unwrap()
                .1
        );
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                _ => unreachable!(),
            }
            assert!(
                matches!(trace.sources(program,&references,query(),&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn retained_guard_predicates_reach_their_original_test_body() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host","pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }").unwrap();
        let (machine,values,shapes)=stored_callback_fixture("use host\nget_op = m => m.op\nguarded = get_op (host.M 7)\n(guarded, 7, \"s\")",declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let scalar = || ir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        };
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Function {
                parameter: Box::new(ir::Type::Function {
                    parameter: Box::new(scalar()),
                    result: Box::new(scalar()),
                }),
                result: Box::new(scalar()),
            }),
            result: Box::new(scalar()),
        };
        let Value::Function(guarded) = &values[0] else {
            panic!("actual guarded method")
        };
        assert!(
            !guarded.guards.is_empty(),
            "original indirect receiver adapter carries actual Guard jobs"
        );
        assert!(program.receiver_contexts[guarded.body]
            .as_ref()
            .is_some_and(|context| context.input_contract.is_some()));
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        for guard in &guarded.guards {
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let mut count = 0;
            crate::vm::admission::guard_test_contexts(
                program,
                &shapes,
                guard,
                crate::vm::admission::TestReach::References,
                Rc::clone(&meter),
                |body, meanings, _direct| {
                    assert!(program
                        .tests
                        .iter()
                        .flatten()
                        .any(|test| *test == body));
                    assert_eq!(
                        meanings.0.len(),
                        program.bodies[body].hidden.len()
                            + shapes[body].as_ref().unwrap().parameters.len()
                    );
                    count += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert!(count > 0);
            let used = meter.charges();
            let exact = RunLimits {
                nodes: used.nodes,
                edges: used.edges,
                members: used.members,
                work: used.work,
            };
            crate::vm::admission::guard_test_contexts(
                program,
                &shapes,
                guard,
                crate::vm::admission::TestReach::References,
                Rc::new(RunMeter::new(exact)),
                |_, _, _| Ok(()),
            )
            .unwrap();
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => limits.nodes -= 1,
                    RunBound::Edges => limits.edges -= 1,
                    RunBound::Work => limits.work -= 1,
                    _ => unreachable!(),
                }
                assert!(
                    matches!(crate::vm::admission::guard_test_contexts(program,&shapes,guard,crate::vm::admission::TestReach::References,Rc::new(RunMeter::new(limits)),|_,_,_|Ok(())),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
            }
        }
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let predicate=trace.calls.iter().find(|call|program.tests.iter().flatten().any(|body|*body==call.site.0)&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Native(index),..} if program.tables.borrow().declarations[index].label=="cmp")).expect("retained actual guard reaches its original pure Test body and native comparison");
        assert!(
            matches!(predicate.shape.parameters(),[ir::Type::Meaning {index:a,..},ir::Type::Meaning {index:b,..}] if *a==integer&&*b==integer)
        );
        assert!(
            matches!(predicate.shape.result(),ir::Type::Meaning {index,..} if Some(*index)==prelude.ordering)
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn higher_order_guard_tests_keep_the_actual_supplied_carrier_as_self() {
        higher_order_guard_carrier(false);
    }

    #[test]
    fn entry_created_guards_validate_terminal_tests_before_attachment() {
        higher_order_guard_carrier(true);
    }

    fn higher_order_guard_carrier(terminal_mapping: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands("pub positive: Integer -> Bool")
            .unwrap();
        let source="type Box { callback: Integer -> Bool }\ntype CheckedBox: Box where self.callback 7\nf: CheckedBox -> U8 = box => 7\nid = x => x\nh2 = g x => g x\nk = box => h2 (id f) box\nwrapper = _ => k (Box (n => positive n))\n";
        let source = if terminal_mapping {
            source.replace("h2 = g x => g x", "h2: (a -> U8) -> a -> U8 = g x => g x")
        } else { source.into() };
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations.clone(),
        );
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        control.begin(&executed);
        let mut calls = 0;
        let mut carrier_seen = false;
        let mut guarded_seen = false;
        let mut done = false;
        for _ in 0..10_000 {
            let stop = control.next_stop();
            if let Some(joined) = control.program() {
                for frame in control.frames() {
                    if let crate::vm::Frame::Body(frame) = frame {
                        carrier_seen |= joined
                            .tests
                            .iter()
                            .flatten()
                            .any(|body| *body == frame.body)
                            && matches!(frame.locals.get(1),Some(Value::Record(record)) if matches!(record.fields.as_slice(),[Value::Function(_)]));
                        guarded_seen|=frame.locals.iter().any(|value|matches!(value,Value::Function(closure) if !closure.guards.is_empty()));
                    }
                }
            }
            match stop {
                crate::vm::Stop::Request(crate::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let joined = control.program().unwrap();
                    assert_eq!(
                        joined.tables.borrow().declarations[declaration].label,
                        "positive"
                    );
                    assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
                    calls += 1;
                    let reply =
                        Prelude::new(&joined.tables.borrow()).bool(true);
                    control.answer(crate::embed::Reply::Value(Ok(reply)));
                }
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
                _ => panic!("only original positive requests are allowed"),
            }
        }
        assert!(done, "finite original stepped qualifier");
        assert_eq!(calls, 1);
        assert!(carrier_seen, "original Test receives actual Box");
        assert!(
            guarded_seen,
            "original Function Enter guards an actual supplied callable"
        );
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let k = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "k")
            .unwrap();
        let k = program.definitions[k].unwrap();
        assert!(program.bodies[k].blocks.iter().flat_map(|block|&block.statements).any(|statement|matches!(statement,crate::mir::Statement::Enter {entry,..} if matches!(tables.entries[*entry].predicate,ir::Predicate::Function {..}))),"original reachable k body performs Function Enter");
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let test = trace.contexts.iter().position(|context|
            program.tests.iter().flatten().any(|body| *body == context.body)
                && context.arguments.first().is_some_and(Option::is_some))
            .expect("actual higher-order Test context retains its supplied self source");
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context: test,
                    block: 0,
                    before: 0,
                    operand: crate::mir::Operand::Local(1),
                    fields: vec![0],
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            complete && !sources.is_empty(),
            "actual Test self field reaches its original callback source"
        );
        assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="positive")),"higher-order Test reaches actual carrier callback");
        // Entry propagation is checked separately from source collection: the
        // factory's retained root has not been invoked by graph construction.
        assert!(trace.contexts.iter().all(|context| context.entered_by.is_none()));
        let Value::Function(root) = roots.callables[0].value else {unreachable!()};
        let root = trace.contexts.iter().position(|context| context.body == root.body).unwrap();
        let activation = Rc::new(RunMeter::new(RunLimits::default()));
        trace.enter(root, EnteredBy::Run, &activation).unwrap();
        loop {
            let mut progress = trace.enter_guard_targets(&activation).unwrap();
            for call in 0..trace.calls.len() {
                progress |= trace.enter_call_targets(call, &activation).unwrap();
            }
            if !progress {break;}
        }
        assert!(matches!(trace.contexts[test].entered_by, Some(EnteredBy::Predicate(_))),
            "the original guard job, rather than mere retention, enters Test self");
        assert!(trace.calls.iter().any(|call| trace.contexts[call.context].entered_by.is_some()
            && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                    if program.tables.borrow().declarations[index].label == "positive")),
            "guard entry reaches the actual supplied callback's Host obligation");
        if terminal_mapping {
            let tables = program.tables.borrow();
            let proof = Rc::new(RunMeter::new(RunLimits::default()));
            let mut dormant = None;
            for (index, view) in trace.views.iter().enumerate() {
                for guard in &view.guards {
                    let GuardRoot::Entry {context, entry} = guard.root else {continue;};
                    assert!(program.bodies[trace.contexts[context].body].blocks.iter()
                        .flat_map(|block| &block.statements).any(|statement|
                            matches!(statement, crate::mir::Statement::Enter {entry: original, ..}
                                if *original == entry)));
                    let mut terminal = &tables.entries[entry].predicate;
                    let mut functions = 0;
                    while let ir::Predicate::Function {result, ..} = terminal {
                        terminal = result;
                        functions += 1;
                    }
                    if functions == 0 {continue;}
                    let witnesses = trace.guard_witnesses(guard.root, program, &proof).unwrap();
                    let mut terminal_tests = Vec::new();
                    crate::vm::admission::test_contexts(program, &shapes, entry,
                        terminal, &witnesses, crate::vm::admission::TestReach::References,
                        Rc::clone(&proof), |body, _, _| {
                            terminal_tests.push(body);
                            Ok(())
                        }).unwrap();
                    let mut parameters = Vec::new();
                    for job in &view.guards {
                        if job.root != guard.root {continue;}
                        let predicate = trace.guard_predicate(job.root, &job.path,
                            &tables, &proof).unwrap();
                        crate::vm::admission::test_contexts(program, &shapes, entry,
                            predicate, &witnesses, crate::vm::admission::TestReach::References,
                            Rc::clone(&proof), |body, _, _| {
                                parameters.push(body);
                                Ok(())
                            }).unwrap();
                    }
                    if let Some(body) = terminal_tests.into_iter()
                        .find(|body| !parameters.contains(body)) {
                        let test = program.tests.iter().position(|candidate|
                            *candidate == Some(body)).unwrap();
                        dormant = Some((index, guard.root, test));
                        break;
                    }
                }
                if dormant.is_some() {break;}
            }
            let (index, root, dormant) = dormant.expect(
                "actual Function Enter retains a terminal result Test outside parameter jobs",
            );
            drop(tables);
            let contexts = trace.contexts.len();
            let mut attached = trace.views[index].copied(&proof).unwrap();
            attached.guards.clear();
            trace.append_guards(&mut attached, root, &[], program, &proof).unwrap();
            assert_eq!(trace.contexts.len(), contexts,
                "attaching Entry guards validates terminal references without running a Test");
            assert!(!attached.guards.is_empty());
            let mut malformed = program.clone();
            malformed.tests[dormant] = None;
            let mut rejected = trace.views[index].copied(&proof).unwrap();
            rejected.guards.clear();
            assert!(matches!(trace.append_guards(&mut rejected, root, &[], &malformed,
                &Rc::new(RunMeter::new(RunLimits::default()))),
                Err(RunError::InvalidInputReference {..})),
                "dormant emitted Entry terminal mapping is checked before guard attachment");
            assert!(rejected.guards.is_empty());
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn partial_views_preserve_consumed_scalar_witnesses() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .module("host", "pub kind: a -> Integer")
            .unwrap();
        let source = "hold: a -> (() -> Integer) -> Integer = value callback => { _ = host.kind value\ncallback () }\napply_one: (a -> (() -> Integer) -> Integer) -> a -> (() -> Integer) -> Integer = fn value => fn value\nwrapper = _ => { left = apply_one hold 7\nright = apply_one hold \"s\"\n(left (_ => 7)) + (right (_ => 7)) }\n";
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations.clone(),
        );
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper ()"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        control.begin(&executed);
        let mut kinds = Vec::new();
        let mut partials = [false; 2];
        let mut done = false;
        for _ in 0..10_000 {
            let stop = control.next_stop();
            let joined = control.program().unwrap();
            for frame in control.frames() {
                let crate::vm::Frame::Body(frame) = frame else {
                    continue;
                };
                for value in &frame.locals {
                    let Value::Function(partial) = value else {
                        continue;
                    };
                    if partial.filled.len() != 1
                        || joined.bodies[partial.body].arity != 2
                    {
                        continue;
                    }
                    let kind = match &partial.filled[0] {
                        Value::Int(7) => 0,
                        Value::Text(value) if value.as_str() == "s" => 1,
                        _ => continue,
                    };
                    let ir::Type::Parameter(parameter) =
                        joined.bodies[partial.body].locals[1].ty
                    else {
                        panic!("consumed generic formal");
                    };
                    assert!(!joined.bodies[partial.body].hidden.contains(&parameter),
                        "ordinary Host argument use does not demand a runtime witness");
                    assert!(partial.meanings.is_empty());
                    partials[kind] = true;
                }
            }
            match stop {
                crate::vm::Stop::Request(crate::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    assert_eq!(
                        joined.tables.borrow().declarations[declaration].label,
                        "kind"
                    );
                    let kind = match arguments.as_slice() {
                        [Value::Int(7)] => 0,
                        [Value::Text(value)] if value.as_str() == "s" => 1,
                        _ => panic!("original consumed scalar input"),
                    };
                    kinds.push(kind);
                    control
                        .answer(crate::embed::Reply::Value(Ok(Value::Int(0))));
                }
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(14))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => (),
                _ => panic!("original consumed witness execution"),
            }
        }
        assert!(done && partials == [true, true]);
        assert_eq!(kinds, [0, 1]);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let fuel = machine.charged();
        let trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let mut projected = [false; 2];
        for call in &trace.calls {
            let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Value(_),
                args,
                dest,
                ..
            } = &program.bodies[call.site.0].blocks[call.site.1].terminator
            else {
                continue;
            };
            if args.len() != 1
                || !matches!(
                    program.bodies[call.site.0].locals[*dest].ty,
                    ir::Type::Function { .. }
                )
            {
                continue;
            }
            assert!(program.bodies[call.site.0]
                .blocks
                .iter()
                .flat_map(|block| &block.statements)
                .all(|statement| !matches!(
                    statement,
                    crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Closure { .. }
                    )
                )));
            let tables = program.tables.borrow();
            let ir::Kind::Call {
                slots, supplies, open, ..
            } =
                &tables.nodes[*program.bodies[call.site.0].blocks[call.site.1]
                    .nodes
                    .last()
                    .unwrap()]
                .kind
            else {
                panic!("original dynamic supply");
            };
            assert_eq!(slots.len(), 2);
            assert_eq!(supplies.len(), 1);
            assert_eq!(supplies[0].spot, 0);
            assert_eq!(
                open.as_slice(),
                &[1],
                "original contiguous-prefix partial supply"
            );
            assert!(call.complete && call.targets.is_empty());
            for result in &call.results {
                let CallResult::View(index) = result else {
                    panic!("underapplication completes as a view");
                };
                let view = &trace.views[*index];
                assert_eq!(view.supplied, 1);
                let body = trace.view_body(view, program).unwrap();
                let ir::Type::Parameter(parameter) =
                    program.bodies[body].locals[1].ty
                else {
                    panic!("consumed generic formal");
                };
                let shape = shapes[body].as_ref().unwrap();
                let slot = program.bodies[body].hidden.iter().position(|hidden| *hidden == parameter)
                    .unwrap_or_else(|| program.bodies[body].hidden.len()
                        + shape.parameters.iter().position(|formal| *formal == parameter)
                            .expect("consumed binder belongs to original shape suffix"));
                match &view.meanings.0[slot] {
                    ir::Type::Meaning { index, arguments }
                        if arguments.is_empty()
                            && *index == prelude.integer.unwrap() =>
                    {
                        projected[0] = true
                    }
                    ir::Type::Meaning { index, arguments }
                        if arguments.is_empty()
                            && *index == prelude.string.unwrap() =>
                    {
                        projected[1] = true
                    }
                    other => panic!("lost consumed witness: {other:?}"),
                }
                assert!(
                    matches!(&program.bodies[body].locals[2].ty, ir::Type::Function {parameter, result}
                    if **parameter == ir::Type::Unit && matches!(**result, ir::Type::Meaning {index, ..} if index == prelude.integer.unwrap()))
                );
            }
        }
        let mut observed = [false; 2];
        for call in &trace.calls {
            if !matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                    if program.tables.borrow().declarations[*index].label == "kind")
            {
                continue;
            }
            match call.shape.parameters() {
                [ir::Type::Meaning {index, arguments}] if arguments.is_empty() && *index == prelude.integer.unwrap() => observed[0] = true,
                [ir::Type::Meaning {index, arguments}] if arguments.is_empty() && *index == prelude.string.unwrap() => observed[1] = true,
                other => panic!("consumed witness must project actual body Host input: {other:?}"),
            }
        }
        assert_eq!(observed, [true, true]);
        assert_eq!(projected, [true, true]);
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            meter.charges(),
            trace.calls.len(),
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn dynamic_partial_completed_result_is_a_view_before_the_host_reply() {
        completed_callable_result_before_host_reply(false);
    }

    #[test]
    fn beyond_body_guards_follow_the_completed_returned_callable() {
        completed_callable_result_before_host_reply(true);
    }

    fn completed_callable_result_before_host_reply(beyond: bool) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host","pub items: () -> Vec<Integer>\npub after: () -> Integer\npub relay: a -> a").unwrap();
        let source="use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\napply_one = fn x y => {\n partial = fn x\n next = host.relay partial\n next y\n}\ngo = xs => apply_one keep 7 xs\n";
        let source = if beyond {
            source.replace("keep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()","keep: Ord a => () -> Sorted<a> -> Integer = _ => { result = xs => host.after ()\nresult }").replace("apply_one keep 7 xs","apply_one keep () xs")
        } else {
            source.into()
        };
        let (machine,values,shapes)=stored_callback_fixture(&alloc::format!("{source}wrapper: Vec<Integer> -> Integer = xs => go xs\n(wrapper, 7, \"s\")"),declarations.clone());
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}go (host.items ())"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        let mut outcome = control.run(&executed);
        let mut order = Vec::new();
        loop {
            match outcome {
                Outcome::Request(crate::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    let label =
                        control.program().unwrap().tables.borrow().declarations
                            [declaration]
                            .label
                            .clone();
                    order.push(label.clone());
                    let value = match label.as_str() {
                        "items" => {
                            assert!(matches!(
                                arguments.as_slice(),
                                [Value::Unit]
                            ));
                            Value::Seq(Rc::new(vec![
                                Value::Int(1),
                                Value::Int(2),
                            ]))
                        }
                        "relay" => {
                            let [Value::Function(partial)] =
                                arguments.as_slice()
                            else {
                                panic!("actual dynamic partial at relay")
                            };
                            assert_eq!(
                                control.program().unwrap().bodies[partial.body]
                                    .arity,
                                if beyond { 1 } else { 2 }
                            );
                            if beyond {
                                assert!(partial.filled.is_empty());
                            } else {
                                assert!(matches!(
                                    partial.filled.as_slice(),
                                    [Value::Int(7)]
                                ));
                            }
                            assert!(partial
                                .guards
                                .iter()
                                .any(|guard| guard.spot
                                    == if beyond { 0 } else { 1 }));
                            arguments[0].clone()
                        }
                        "after" => {
                            assert!(matches!(
                                arguments.as_slice(),
                                [Value::Unit]
                            ));
                            Value::Int(7)
                        }
                        _ => panic!("unexpected original host call"),
                    };
                    outcome = control.reply(
                        &executed,
                        crate::embed::Reply::Value(Ok(value)),
                    );
                }
                Outcome::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    break;
                }
                _ => panic!("only declared source requests"),
            }
        }
        assert_eq!(order, ["items", "relay", "after"]);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let apply = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "apply_one")
            .unwrap();
        let apply = program.definitions[apply].unwrap();
        assert_eq!(program.bodies[apply].arity, 3);
        assert!(!program.bodies[apply]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
                statement,
                crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { .. }
                )
            )));
        let (partial_block, _) = program.bodies[apply]
            .blocks
            .iter()
            .enumerate()
            .find(|(_, block)| {
                block.nodes.last().is_some_and(|node| {
                    source.get(
                        tables.nodes[*node].span.start
                            ..tables.nodes[*node].span.end,
                    ) == Some("fn x")
                })
            })
            .unwrap();
        let block = &program.bodies[apply].blocks[partial_block];
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Value(_),
            args,
            dest,
            ..
        } = &block.terminator
        else {
            panic!("original dynamic fn x")
        };
        assert_eq!(args.len(), 1);
        assert!(matches!(
            program.bodies[apply].locals[*dest].ty,
            ir::Type::Function { .. }
        ));
        let ir::Kind::Call { open, .. } =
            &tables.nodes[*block.nodes.last().unwrap()].kind
        else {
            panic!("original closed supply")
        };
        assert!(open.is_empty());
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: prelude.vec.unwrap(),
                arguments: vec![ir::Type::Meaning {
                    index: prelude.integer.unwrap(),
                    arguments: Vec::new(),
                }],
            }),
            result: Box::new(ir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let call = trace
            .calls
            .iter()
            .find(|call| call.site == (apply, partial_block))
            .expect("actual supplied call context");
        assert_eq!(call.targets.is_empty(), !beyond);
        let partial_view = call
            .results
            .iter()
            .find_map(|result| {
                if let CallResult::View(index) = result {
                    Some(*index)
                } else {
                    None
                }
            })
            .expect(
                "completed underapplication returns a view before relay reply",
            );
        assert!(
            call.results
                .iter()
                .all(|result| matches!(result, CallResult::View(_))),
            "retained code reach must not manufacture an entered body's return"
        );
        let context = call.context;
        assert_eq!(
            trace.views[partial_view].supplied,
            if beyond { 0 } else { 1 }
        );
        assert_eq!(
            trace.views[partial_view].arguments.len(),
            if beyond { 0 } else { 1 }
        );
        assert!(
            trace.views[partial_view]
                .guards
                .iter()
                .any(|guard| guard.spot == if beyond { 0 } else { 1 }),
            "returned or partial callable retains its deferred argument guard"
        );
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Value(callee),
            ..
        } = program.bodies[apply].blocks[partial_block].terminator
        else {
            unreachable!()
        };
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context,
                    block: partial_block,
                    before: program.bodies[apply].blocks[partial_block]
                        .statements
                        .len(),
                    operand: callee,
                    fields: Vec::new(),
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(complete);
        let [ValueSource::View(before)] = sources.as_slice() else {
            panic!("one original guarded callable before supply")
        };
        assert_eq!(
            trace.views[*before].guards.len(),
            trace.views[partial_view].guards.len()
        );
        for (a, b) in trace.views[*before]
            .guards
            .iter()
            .zip(&trace.views[partial_view].guards)
        {
            let mut expected = a
                .copied(&Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
            if beyond {
                expected.spot -= 1;
            }
            assert!(expected.same(b,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap(),"completed callable preserves ordered entry/path and witness owner, rebasing only beyond-body spots");
            let witnesses = trace
                .guard_witnesses(
                    b.root,
                    program,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(witnesses.iter().any(|(_,meaning)|matches!(meaning.as_type(),ir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer&&arguments.is_empty())),"original creator witness remains Integer after scalar supply");
        }
        trace
            .calls
            .iter_mut()
            .find(|call| {
                call.context == context && call.site == (apply, partial_block)
            })
            .unwrap()
            .complete = false;
        let crate::mir::Terminator::Call { dest, target, .. } =
            program.bodies[apply].blocks[partial_block].terminator
        else {
            unreachable!()
        };
        let (known, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context,
                    block: target,
                    before: 0,
                    operand: crate::mir::Operand::Local(dest),
                    fields: Vec::new(),
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(!complete&&known.contains(&ValueSource::View(partial_view)),"known completed alternatives cannot erase an unresolved return or guard-transform obligation");
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn excess_application_exposes_only_the_final_body_result() {
        excess_application_result(false);
    }

    #[test]
    fn filled_outer_and_returned_callables_keep_distinct_remainder_and_guard_offsets(
    ) {
        excess_application_result(true);
    }

    fn excess_application_result(filled: bool) {
        let source = if filled {
            "identity_tail: Integer -> U8 -> U8 = a b => b\npartial_inner: (Integer -> U8 -> U8) -> Integer -> U8 -> U8 = fn x => fn x\npartial_outer: (Integer -> () -> U8 -> U8) -> Integer -> () -> U8 -> U8 = fn x => fn x\nk: Integer -> () -> U8 -> U8 = seed _ => partial_inner identity_tail seed\nouter = partial_outer k 7\nid = x => x\napply2 = g a b => g a b\nwrapper = n => apply2 (id outer) () n\n"
        } else {
            "k: U8 -> U8 -> U8 = x => (y => y)\napply2 = g a b => g a b\nwrapper: U8 -> U8 = n => apply2 k 1 n\n"
        };
        let declarations = crate::decl::Declarations::new();
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{source}(wrapper, 7, \"s\")"),
            declarations.clone(),
        );
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{source}wrapper 7"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        assert!(matches!(
            control.run(&executed),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        if filled {
            let staged_source = source.replace(
                "apply2 = g a b => g a b",
                "apply2 = g a b => { returned = g a\nreturned b }",
            );
            let staged_module = crate::parse::parse(crate::lex::lex(
                &alloc::format!("{staged_source}wrapper 7"),
            ))
            .unwrap();
            let staged_unit = crate::check::check(
                &staged_module,
                &declarations,
                &[],
                crate::check::Options::default(),
            )
            .unwrap();
            let staged = crate::compile::compile(&staged_unit);
            let mut staged_control = Machine::new(None);
            assert!(matches!(
                staged_control.run(&staged),
                Outcome::Done(Ok(Value::Int(7)))
            ));
            let mut stepped = Machine::new(None);
            stepped.begin(&staged);
            let mut outer = false;
            let mut returned = false;
            let mut done = false;
            let mut observed = Vec::new();
            let mut outer_guard = None;
            for _ in 0..10_000 {
                let stop = stepped.next_stop();
                let joined = stepped.program().unwrap();
                let tables = joined.tables.borrow();
                let body = |name| {
                    tables
                        .definitions
                        .iter()
                        .position(|definition| definition.label == name)
                        .and_then(|index| joined.definitions[index])
                        .unwrap()
                };
                let first = body("k");
                let last = body("identity_tail");
                let mut observe = |value: &Value| {
                    if let Value::Function(closure) = value {
                        let layout = (
                            closure.body,
                            joined.bodies[closure.body].arity,
                            closure.filled.len(),
                            closure
                                .guards
                                .iter()
                                .map(|guard| (guard.entry, guard.spot))
                                .collect::<Vec<_>>(),
                        );
                        if observed.len() < 32 && !observed.contains(&layout) {
                            observed.push(layout);
                        }
                        if closure.body == first {
                            assert_eq!(joined.bodies[first].arity, 2);
                            if matches!(
                                closure.filled.as_slice(),
                                [Value::Int(7)]
                            ) {
                                if let Some(guard) = closure
                                    .guards
                                    .iter()
                                    .find(|guard| guard.spot == 2)
                                {
                                    outer = true;
                                    outer_guard = Some(guard.clone());
                                }
                            }
                        }
                        if closure.body == last {
                            assert_eq!(joined.bodies[last].arity, 2);
                            if matches!(
                                closure.filled.as_slice(),
                                [Value::Int(7)]
                            ) {
                                if let (Some(before), Some(after)) =
                                    (&outer_guard, closure.guards.last())
                                {
                                    if after.entry == before.entry
                                        && after.spot == 1
                                        && Rc::ptr_eq(
                                            &after.witnesses,
                                            &before.witnesses,
                                        )
                                    {
                                        returned = true;
                                    }
                                }
                            }
                        }
                    }
                };
                for frame in stepped.frames() {
                    if let crate::vm::Frame::Body(frame) = frame {
                        for value in &frame.locals {
                            observe(value);
                        }
                    }
                }
                if let crate::vm::Stop::After(_, value) = &stop {
                    observe(value);
                }
                match stop {
                    crate::vm::Stop::Done(result) => {
                        assert!(matches!(result, Ok(Value::Int(7))));
                        done = true;
                        break;
                    }
                    crate::vm::Stop::Before(_)
                    | crate::vm::Stop::After(_, _) => {}
                    _ => panic!("original pure offset source"),
                }
            }
            assert!(done&&outer&&returned,"original runtime independently filled layout: done={done} outer={outer} returned={returned} observed(body,arity,filled,guards)={observed:?}");
            assert_eq!(stepped.charged(), staged_control.charged());
        }
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let definition = |name| {
            tables
                .definitions
                .iter()
                .position(|definition| definition.label == name)
                .and_then(|index| program.definitions[index])
                .unwrap()
        };
        let apply = definition("apply2");
        let first = definition("k");
        assert_eq!(program.bodies[first].arity, if filled { 2 } else { 1 });
        if filled {
            let outer = tables
                .definitions
                .iter()
                .position(|definition| definition.label == "outer")
                .unwrap();
            let (global, value) = machine
                .globals()
                .find(|(index, _)| *index == outer)
                .expect("original initialized outer global");
            assert_eq!(global, outer);
            let Value::Function(closure) = value else {
                panic!("original outer value")
            };
            assert_eq!(closure.body, first);
            assert!(matches!(closure.filled.as_slice(), [Value::Int(7)]));
            let lookup = Rc::new(RunMeter::new(RunLimits {
                work: 1,
                ..RunLimits::default()
            }));
            assert!(core::ptr::eq(
                crate::vm::admission::known_global(
                    &machine, program, outer, &lookup
                )
                .unwrap()
                .unwrap(),
                value
            ));
            assert_eq!(lookup.charges().work, 1);
            assert!(matches!(
                crate::vm::admission::known_global(
                    &machine,
                    program,
                    outer,
                    &Rc::new(RunMeter::new(RunLimits {
                        work: 0,
                        ..RunLimits::default()
                    }))
                ),
                Err(RunError::LimitExceeded {
                    bound: RunBound::Work,
                    ..
                })
            ));
            let unset = tables
                .definitions
                .iter()
                .position(|definition| definition.label == "k")
                .unwrap();
            assert!(crate::vm::admission::known_global(&machine,program,unset,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap().is_none(),"a callable definition has no initialized stored global; do not run it");
            let other = program.clone();
            assert!(matches!(crate::vm::admission::known_global(&machine,&other,outer,&Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidReference {..})),"shared tables alone do not establish unchanged physical program provenance");
            let Value::Function(wrapper) = &values[0] else {
                unreachable!()
            };
            let identity = definition("id");
            let (dest, target) = program.bodies[wrapper.body]
                .blocks
                .iter()
                .find_map(|block| {
                    let local =
                        block.statements.iter().find_map(|statement| {
                            if let crate::mir::Statement::Assign(
                                local,
                                crate::mir::Rvalue::Use(
                                    crate::mir::Operand::Global(index),
                                ),
                            ) = statement
                            {
                                (*index == outer).then_some(*local)
                            } else {
                                None
                            }
                        })?;
                    if let crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Body(body),
                        args,
                        dest,
                        target,
                        ..
                    } = &block.terminator
                    {
                        (*body == identity
                            && args
                                .contains(&crate::mir::Operand::Local(local)))
                        .then_some((*dest, *target))
                    } else {
                        None
                    }
                })
                .expect(
                    "original outer Global -> assigned Local -> id Body call",
                );
            let block = &program.bodies[wrapper.body].blocks[target];
            assert!(block.statements.iter().any(|statement|matches!(statement,crate::mir::Statement::Enter {entry,value:crate::mir::Operand::Local(local)} if *local==dest&&matches!(tables.entries[*entry].predicate,ir::Predicate::Function {..}))));
            assert!(
                matches!(&block.terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(body),args,..} if *body==apply&&args.contains(&crate::mir::Operand::Local(dest))),
                "original id result -> Function Enter -> apply2 source chain"
            );
        }
        let block = program.bodies[apply]
            .blocks
            .iter()
            .position(|block| {
                block.nodes.last().is_some_and(|node| {
                    source.get(
                        tables.nodes[*node].span.start
                            ..tables.nodes[*node].span.end,
                    ) == Some("g a b")
                })
            })
            .unwrap();
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Value(_),
            args,
            ..
        } = &program.bodies[apply].blocks[block].terminator
        else {
            panic!("original dynamic excess application")
        };
        assert_eq!(args.len(), 2);
        let scalar = || ir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        };
        let expected = ir::Type::Function {
            parameter: Box::new(scalar()),
            result: Box::new(scalar()),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots
            .calls(program, &shapes, &references, &machine, Rc::clone(&meter))
            .unwrap();
        let charged = meter.charges();
        let candidates = trace
            .calls
            .iter()
            .enumerate()
            .filter_map(|(index, call)| {
                (call.site == (apply, block)).then_some((index, call.context))
            })
            .collect::<Vec<_>>();
        let mut selected = None;
        let mut observed = Vec::new();
        for (index, context) in candidates {
            let (sources, complete) = trace
                .sources(
                    program,
                    &references,
                    OperandUse { default: None,
                        context,
                        block: 0,
                        before: 0,
                        operand: crate::mir::Operand::Local(1),
                        fields: Vec::new(),
                    },
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            for source in sources {
                if let Some(view) = trace
                    .view_state(
                        source,
                        program,
                        &shapes,
                        &Rc::new(RunMeter::new(RunLimits::default())),
                    )
                    .unwrap()
                {
                    let body = trace.view_body(&view, program).unwrap();
                    if observed.len() < 32 {
                        observed.push((
                            context,
                            body,
                            view.supplied,
                            view.guards
                                .iter()
                                .map(|guard| guard.spot)
                                .collect::<Vec<_>>(),
                            complete,
                        ));
                    }
                    if body == first
                        && (!filled
                            || view.supplied == 1
                                && view
                                    .guards
                                    .iter()
                                    .any(|guard| guard.spot == 2))
                    {
                        selected = Some(index);
                    }
                }
            }
        }
        let call=&trace.calls[selected.unwrap_or_else(||panic!("actual dynamic callee missing; context/body/supplied/guards/complete={observed:?}"))];
        assert!(
            call.targets
                .iter()
                .any(|target| trace.contexts[*target].body == first),
            "selected actual callee has no entered target"
        );
        if filled {
            let owner = call
                .targets
                .iter()
                .find_map(|target| {
                    let context = &trace.contexts[*target];
                    if context.body == first {
                        if let Some(ValueSource::View(view)) = context.origin {
                            Some(&trace.views[view])
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .unwrap();
            assert_eq!(
                owner.supplied, 1,
                "actual outer callable is already filled"
            );
            let returned = call
                .targets
                .iter()
                .find_map(|target| {
                    let context = &trace.contexts[*target];
                    if context.body != first {
                        if let Some(ValueSource::View(view)) = context.origin {
                            Some(&trace.views[view])
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                })
                .unwrap();
            assert_eq!(
                returned.supplied, 1,
                "actual returned callable is independently already filled"
            );
            assert!(
                returned.guards.iter().any(|guard| guard.spot == 1),
                "outer spot2 subtracts raw arity2 then adds returned filled1"
            );
        }
        assert!(!call.results.is_empty());
        assert!(call.results.iter().all(|result|matches!(result,CallResult::Body(target) if trace.contexts[*target].body!=first)),"the intermediate callable return is not the completed excess-call result");
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            charged,
            trace.calls.len(),
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn direct_guard_tests_keep_the_actual_filled_carrier_as_self() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands("pub positive: Integer -> Bool")
            .unwrap();
        let (machine,values,shapes)=stored_callback_fixture("type Box { callback: Integer -> Bool }\ntype CheckedBox: Box where self.callback 7\nkeep: CheckedBox -> Integer -> Integer = box n => n\napply = consumer argument => consumer argument\ngo = argument => apply keep argument\n(go (Box (x => positive x)), 7, \"s\")",declarations);
        let Value::Function(guarded) = &values[0] else {
            panic!("ordinary retained partial")
        };
        assert_eq!(guarded.filled.len(), 1);
        assert!(
            matches!(&guarded.filled[0],Value::Record(record) if matches!(record.fields.as_slice(),[Value::Function(_)]))
        );
        assert!(!guarded.guards.is_empty());
        let mut direct = false;
        for guard in &guarded.guards {
            let mut pending = vec![&guard.predicate];
            while let Some(predicate) = pending.pop() {
                match predicate {
                    ir::Predicate::Test { .. } => direct = true,
                    ir::Predicate::All(parts) | ir::Predicate::Any(parts) => {
                        pending.extend(parts)
                    }
                    ir::Predicate::Not(inner) => pending.push(inner),
                    _ => (),
                }
            }
        }
        assert!(direct,"the predicate tests the filled carrier value, not only a future Function template");
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let called=trace.calls.iter().find(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="positive")).expect("original pure Test reaches the callback in its actual filled carrier");
        assert!(
            matches!(called.shape.parameters(),[ir::Type::Meaning {index,..}] if *index==integer)
        );
        assert!(
            matches!(called.shape.result(),ir::Type::Meaning {index,..} if Some(*index)==prelude.bool)
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn borrowed_full_calls_keep_filled_and_new_callback_sources_distinct() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub left_host: Integer -> Integer\npub right_host: Integer -> Integer").unwrap();
        let (machine,values,shapes)=stored_callback_fixture("make = _ => { combine = left right n => { value = left n\nright value }\npartial = combine (x => left_host x)\nn => partial (x => right_host x) n }\n(make (), 7, \"s\")",declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let scalar = || ir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        };
        let expected = ir::Type::Function {
            parameter: Box::new(scalar()),
            result: Box::new(scalar()),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        if let Err(error) = roots.closure_parts(
            program,
            &shapes,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        ) {
            let detail = roots
                .callables
                .iter()
                .map(|root| {
                    let Value::Function(closure) = root.value else {
                        unreachable!()
                    };
                    let shape = shapes[closure.body].as_ref().unwrap();
                    (
                        closure.body,
                        closure.filled.len(),
                        closure.captures.len(),
                        &closure.meanings,
                        root.expected.as_ref().map(|types| &types.0),
                        shape.parameters.as_slice(),
                        &shape.callable.0,
                        &shape.captures.0,
                    )
                })
                .collect::<Vec<_>>();
            panic!("{error:?}; original small fixture contexts={detail:?}");
        }
        let bodies = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                closure.body
            })
            .collect::<Vec<_>>();
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &bodies,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let mut trace = roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let Value::Function(outer) = &values[0] else {
            panic!("original outer")
        };
        let partial = outer
            .captures
            .iter()
            .find_map(|value| match value {
                Value::Function(closure) if closure.filled.len() == 1 => {
                    Some(closure)
                }
                _ => None,
            })
            .expect("original captured partial");
        assert_eq!(program.bodies[partial.body].arity, 3);
        let filled = &partial.filled[0];
        let context = trace
            .contexts
            .iter()
            .position(|context| {
                context.body == partial.body
                    && context.arguments.get(1).is_some_and(Option::is_some)
            })
            .expect("actual full invocation has the new callback source");
        assert!(
            matches!(&trace.contexts[context].arguments[0],Some(ArgumentSource::Sources(sources)) if matches!(sources.as_slice(),[ValueSource::Value(value)] if core::ptr::eq(*value,filled)))
        );
        assert!(
            trace.contexts[context]
                .arguments
                .get(1)
                .is_some_and(Option::is_some),
            "new callback has its own source"
        );
        for label in ["left_host", "right_host"] {
            assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label==label)),"{label}");
        }
        // An absent/replaced source may not fall back to the old filled alias.
        trace.contexts[context].arguments[0] = None;
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse { default: None,
                    context,
                    block: 0,
                    before: 0,
                    operand: crate::mir::Operand::Local(1),
                    fields: Vec::new(),
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(sources.is_empty() && !complete);
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn opaque_parents_keep_concrete_callback_constraints() {
        for generic in [false, true] {
            let source="positive: Integer -> Bool = x => x > 0\nwrong: Integer -> Integer = x => x + 1\nmake: (Integer -> Bool) -> Integer -> Bool = callback => { saved = callback\nn => saved n }\n(make positive, wrong, 7, \"s\")";
            let source = if generic {
                source.replace(
                    "make: (Integer -> Bool) -> Integer -> Bool",
                    "make: (a -> Bool) -> a -> Bool",
                )
            } else {
                source.into()
            };
            let (machine, values, shapes) = stored_callback_fixture(
                &source,
                crate::decl::Declarations::new(),
            );
            let (Value::Function(parent), Value::Function(_)) =
                (&values[0], &values[1])
            else {
                panic!("original callbacks")
            };
            assert_eq!(parent.captures.len(), 1);
            assert!(matches!(&parent.captures[0], Value::Function(_)));
            let mut malformed = parent.as_ref().clone();
            malformed.captures[0] = values[1].clone();
            let malformed = Value::Function(Rc::new(malformed));
            let program = machine.program().unwrap();
            let tables = program.tables.borrow();
            let prelude = Prelude::new(&tables);
            let expected = ir::Type::Parameter(usize::MAX);
            let mut valid = InputRoots::collect(
                &values[0],
                &expected,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let mut invalid = InputRoots::collect(
                &malformed,
                &expected,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            drop(tables);
            assert!(valid.callables.iter().all(|root| root.expected.is_none()));
            let fuel = machine.charged();
            valid
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(matches!(invalid.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidInputReference {..})),"opaque parent still requires its concrete Integer -> Bool capture");
            assert_eq!(machine.charged(), fuel);
        }
    }

    #[test]
    fn opaque_callback_parts_share_the_original_parent_binder() {
        let (machine,values,shapes)=stored_callback_fixture("integer_id: Integer -> Integer = x => x\nstring_id: String -> String = x => x\nmake: (a -> a) -> (a -> a) -> a -> (a * a) = left right => { first_callback = left\nsecond_callback = right\nn => (first_callback n, second_callback n) }\n(make integer_id integer_id, string_id, 7, \"s\")",crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original two-callback capture")
        };
        assert_eq!(parent.captures.len(), 2);
        let parameters = shapes[parent.body]
            .as_ref()
            .unwrap()
            .captures
            .0
            .iter()
            .map(|ty| match ty {
                ir::Type::Function { parameter, result } => {
                    match (&**parameter, &**result) {
                        (ir::Type::Parameter(a), ir::Type::Parameter(b))
                            if a == b =>
                        {
                            *a
                        }
                        _ => panic!("original shared generic capture"),
                    }
                }
                _ => panic!("captured callable"),
            })
            .collect::<Vec<_>>();
        assert_eq!(parameters[0], parameters[1]);
        let mut malformed = parent.as_ref().clone();
        malformed.captures[1] = values[1].clone();
        let malformed = Value::Function(Rc::new(malformed));
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &malformed,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        valid
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "one parent binder cannot mean both Integer and String"
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn opaque_polymorphic_children_keep_fixed_results_and_valid_use_specialization(
    ) {
        let (machine,values,shapes)=stored_callback_fixture("generic = x => x\nwrong = x => 7\nmake: (a -> Bool) -> a -> Bool = callback => { saved = callback\nn => saved n }\n(make generic, wrong, 7, \"s\")",crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original captured polymorphic identity")
        };
        assert_eq!(parent.captures.len(), 1);
        let Value::Function(child) = &parent.captures[0] else {
            panic!("original identity")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let boolean = prelude.bool.unwrap();
        let actual = crate::vm::admission::closure_callable(
            program,
            &shapes,
            child,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(
            matches!(&actual.0[0],ir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(ir::Type::Parameter(a),ir::Type::Parameter(b)) if a==b)),
            "genuine raw child still has its own polymorphic scheme"
        );
        let opaque = ir::Type::Parameter(usize::MAX);
        let concrete = ir::Type::Function {
            parameter: Box::new(ir::Type::Meaning {
                index: boolean,
                arguments: Vec::new(),
            }),
            result: Box::new(ir::Type::Meaning {
                index: boolean,
                arguments: Vec::new(),
            }),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &opaque,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut used = InputRoots::collect(
            &values[0],
            &concrete,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut malformed = parent.as_ref().clone();
        malformed.captures[0] = values[1].clone();
        let malformed = Value::Function(Rc::new(malformed));
        let mut invalid = InputRoots::collect(
            &malformed,
            &opaque,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        used.closure_parts(
            program,
            &shapes,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "unresolved input cannot erase the fixed Bool result"
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn opaque_crossed_parent_and_child_binders_require_finite_consistency() {
        let mut declarations = crate::decl::Declarations::new();
        declarations
            .commands("pub wrap: a -> Vec<a>\npub unwrap: Vec<a> -> a")
            .unwrap();
        let (machine,values,shapes)=stored_callback_fixture("make: (a -> Vec<a>) -> a -> Vec<a> = callback => { saved = callback\nn => saved n }\n(make (x => wrap x), (xs => unwrap xs), 7, \"s\")",declarations);
        let Value::Function(parent) = &values[0] else {
            panic!("original generic carrier")
        };
        assert_eq!(parent.captures.len(), 1);
        let Value::Function(child) = &values[1] else {
            panic!("original generic reverse callback")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let vector = prelude.vec.unwrap();
        let required = &shapes[parent.body].as_ref().unwrap().captures.0[0];
        assert!(
            matches!(required,ir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(ir::Type::Parameter(a),ir::Type::Meaning {index,arguments}) if *index==vector&&matches!(arguments.as_slice(),[ir::Type::Parameter(b)] if a==b)))
        );
        let actual = crate::vm::admission::closure_callable(
            program,
            &shapes,
            child,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(
            matches!(&actual.0[0],ir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(ir::Type::Meaning {index,arguments},ir::Type::Parameter(b)) if *index==vector&&matches!(arguments.as_slice(),[ir::Type::Parameter(a)] if a==b)))
        );
        let mut malformed = parent.as_ref().clone();
        malformed.captures[0] = values[1].clone();
        let malformed = Value::Function(Rc::new(malformed));
        let expected = ir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &malformed,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        valid
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "P = Vec<Q>, Q = Vec<P> has no finite scoped type solution"
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn retained_numeric_callback_preserves_original_sum_specialization() {
        let (machine,values,shapes)=stored_callback_fixture("fixed: () -> [Integer; 2] = _ => [1, 2]\nmake: (() -> [Integer; n + 1]) -> () -> [Integer; n + 1] = callback => { saved = callback\n_ => saved () }\ncallback = make fixed\nchecked = callback ()\n(callback, checked, 7, \"s\")",crate::decl::Declarations::new());
        assert!(
            matches!(&values[1],Value::Seq(values) if matches!(values.as_slice(),[Value::Int(1),Value::Int(2)])),
            "original VM executes the genuine numeric specialization"
        );
        let Value::Function(parent) = &values[0] else {
            panic!("original retained array callback")
        };
        assert_eq!(parent.captures.len(), 1);
        let Value::Function(child) = &parent.captures[0] else {
            panic!("original fixed array callback")
        };
        let program = machine.program().unwrap();
        let required = &shapes[parent.body].as_ref().unwrap().captures.0[0];
        let actual = crate::vm::admission::closure_callable(
            program,
            &shapes,
            child,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(
            matches!(required,ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {length,..} if matches!(&**length,ir::Type::Sum(parts) if parts.iter().any(|ty|matches!(ty,ir::Type::Parameter(_)))&&parts.iter().any(|ty|matches!(ty,ir::Type::Number(n) if n.to_u64()==Some(1))))))
        );
        assert!(
            matches!(&actual.0[0],ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {length,..} if matches!(&**length,ir::Type::Number(n) if n.to_u64()==Some(2))))
        );
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn retained_partial_callback_keeps_its_actual_filled_result_constraint() {
        let (machine,values,shapes)=stored_callback_fixture("positive = left right => right > left\nhold_value = left right => left\npartial_of = callback => callback 7\nwrong = partial_of hold_value\nmake: (a -> Bool) -> a -> Bool = callback => { saved = callback\nn => saved n }\n(make (partial_of positive), wrong, 7, \"s\")",crate::decl::Declarations::new());
        let (Value::Function(parent), Value::Function(child)) =
            (&values[0], &values[1])
        else {
            panic!("genuine carrier and partial")
        };
        let mut retains_integer = false;
        crate::vm::admission::visit_values(
            &values[1],
            Rc::new(RunMeter::new(RunLimits::default())),
            |value| {
                if matches!(value, Value::Int(7)) {
                    retains_integer = true;
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(
            retains_integer,
            "original retained partial application keeps its supplied Integer"
        );
        assert!(
            matches!(child.filled.as_slice(), [Value::Int(7)]),
            "the original dynamic Value-call stores its supplied slot"
        );
        let program = machine.program().unwrap();
        let actual = crate::vm::admission::closure_callable(
            program,
            &shapes,
            child,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let ir::Type::Function { result, .. } = &actual.0[0] else {
            panic!("remaining callable")
        };
        assert!(matches!(&**result,ir::Type::Parameter(_)),"the genuine filled result remains erased until sibling constraints solve it");
        assert!(child.meanings.is_empty());
        let mut malformed = parent.as_ref().clone();
        malformed.captures[0] = values[1].clone();
        let malformed = Value::Function(Rc::new(malformed));
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let opaque = ir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &opaque,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &malformed,
            &opaque,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        valid
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "the actual filled Integer cannot become a Bool result"
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn retained_alias_scopes_preserve_independent_uses_and_creator_images() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let (machine, values, shapes) =
            stored_callback_fixture(ALIAS_SCOPE_SOURCE, declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = ir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        };
        let string = ir::Type::Meaning {
            index: prelude.string.unwrap(),
            arguments: Vec::new(),
        };
        let vector = prelude.vec.unwrap();
        drop(tables);
        let callable =
            |parameter: ir::Type, result: ir::Type| ir::Type::Function {
                parameter: Box::new(parameter),
                result: Box::new(result),
            };
        let mut proof = crate::vm::admission::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        let (
            Value::Function(alias),
            Value::Function(vec_alias),
            Value::Function(first),
            Value::Function(second),
        ) = (&values[0], &values[1], &values[2], &values[3])
        else {
            panic!("original source closures")
        };
        for ty in [&integer, &string] {
            assert!(
                proof
                    .compare(
                        &callable(ty.clone(), ty.clone()),
                        program,
                        &shapes,
                        alias
                    )
                    .unwrap(),
                "one generic own image can have independent actual uses"
            );
            let vector = ir::Type::Meaning {
                index: vector,
                arguments: vec![ty.clone()],
            };
            assert!(
                proof
                    .compare(
                        &callable(vector.clone(), vector),
                        program,
                        &shapes,
                        vec_alias
                    )
                    .unwrap(),
                "structured own images retain their arguments"
            );
        }
        assert!(proof
            .compare(
                &callable(
                    integer.clone(),
                    ir::Type::Tuple(vec![integer.clone(), integer.clone()])
                ),
                program,
                &shapes,
                first
            )
            .unwrap());
        assert!(proof.compare(&callable(string.clone(),ir::Type::Tuple(vec![string.clone(),string.clone()])),program,&shapes,second).unwrap(),"independently created closures do not share a creator solely by numeric spelling");
        assert_eq!(proof.settle().unwrap(), crate::types::LengthState::Settled);
        assert!(
            !proof
                .compare(
                    &callable(
                        integer.clone(),
                        ir::Type::Tuple(vec![string, integer])
                    ),
                    program,
                    &shapes,
                    first
                )
                .unwrap(),
            "the same retained view cannot acquire a different creator image"
        );
    }

    #[test]
    fn solved_retained_parts_keep_nested_callable_constraints() {
        for container in [false, true] {
            let result = if container {
                "((Integer -> Bool) * ())"
            } else {
                "(Integer -> Bool)"
            };
            let wrong = if container { "(wrong, ())" } else { "wrong" };
            let good = if container {
                "(positive, ())"
            } else {
                "positive"
            };
            let source=alloc::format!("positive: Integer -> Bool = x => x > 0\nwrong: Integer -> Integer = x => x + 1\nhold_value = left right => left\npartial_of = callback => callback {wrong}\nbad = partial_of hold_value\nmake: (a -> {result}) -> a -> {result} = callback => {{ saved = callback\nx => saved x }}\n(make (x => {good}), bad, 7, \"s\")");
            let (machine, values, shapes) = stored_callback_fixture(
                &source,
                crate::decl::Declarations::new(),
            );
            let (Value::Function(parent), Value::Function(child)) =
                (&values[0], &values[1])
            else {
                panic!("genuine retained callable parts")
            };
            assert_eq!(child.filled.len(),1,"the original dynamic application stores its callback-bearing part");
            assert!(if container {
                matches!(&child.filled[0],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Function(_),Value::Unit]))
            } else {
                matches!(&child.filled[0], Value::Function(_))
            });
            let mut malformed = parent.as_ref().clone();
            malformed.captures[0] = values[1].clone();
            let malformed = Value::Function(Rc::new(malformed));
            let program = machine.program().unwrap();
            let tables = program.tables.borrow();
            let prelude = Prelude::new(&tables);
            let opaque = ir::Type::Parameter(usize::MAX);
            let mut valid = InputRoots::collect(
                &values[0],
                &opaque,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let mut invalid = InputRoots::collect(
                &malformed,
                &opaque,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            drop(tables);
            let fuel = machine.charged();
            valid
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(matches!(invalid.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidInputReference {..})),"solved expectations constrain actual nested callbacks, container={container}");
            assert_eq!(machine.charged(), fuel);
        }
    }

    #[test]
    fn original_generalized_returned_value_records_actual_use_and_identity() {
        let source="origin = x => x\nalias = origin\nmake = x => { alias_value = alias\ny => (x, alias_value y) }\nshared = make 7\none = shared 8\ntwo = shared \"s\"\n(shared, shared, one, two, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        assert!(
            matches!(&values[2],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Int(8)]))
        );
        assert!(
            matches!(&values[3],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s"))
        );
        let (Value::Function(first), Value::Function(second)) =
            (&values[0], &values[1])
        else {
            panic!("original generalized returned values")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let definition = tables
            .definitions
            .iter()
            .find(|definition| definition.label == "shared")
            .unwrap();
        let shape = shapes[first.body].as_ref().unwrap();
        assert!(
            !Rc::ptr_eq(first, second),
            "original generalized value uses recreate the returned closure"
        );
        assert_eq!(first.body, second.body);
        assert_eq!(definition.parameters.len(), 2);
        assert_eq!(definition.hidden.len(), 1);
        assert!(program.bodies[first.body].hidden.is_empty());
        assert!(first.meanings.is_empty() && second.meanings.is_empty());
        assert_eq!(shape.creator, shape.parameters.len());
    }

    #[test]
    fn original_host_returned_value_records_generalization_and_actual_use() {
        use crate::embed::{Reply, Request};
        let source=ALIAS_SCOPE_SOURCE.replace("(alias, vector_alias, make 7, make \"s\", 7, \"s\")","shared = make 7\none = shared 8\ntwo = shared \"s\"\n(shared, shared, one, two, 7, \"s\")");
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let compiled = crate::compile::admission::compile(
            &unit,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let mut outcome = crate::vm::admission::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let mut calls = 0;
        let values = loop {
            match outcome {
                Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    assert_eq!(
                        compiled.program.tables.borrow().declarations
                            [declaration]
                            .label,
                        "echo"
                    );
                    assert_eq!(arguments.len(), 1);
                    calls += 1;
                    outcome = machine.reply(
                        &compiled.program,
                        Reply::Value(Ok(arguments[0].clone())),
                    );
                }
                Outcome::Done(Ok(Value::Tuple(values))) => break values,
                _ => panic!("original echo source must execute successfully"),
            }
        };
        assert_eq!(calls, 2);
        assert!(
            matches!(&values[2],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Int(8)]))
        );
        assert!(
            matches!(&values[3],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Int(7),Value::Text(text)] if text.as_str()=="s"))
        );
        let (Value::Function(first), Value::Function(second)) =
            (&values[0], &values[1])
        else {
            panic!("actual original generalized values")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let definition = tables
            .definitions
            .iter()
            .find(|definition| definition.label == "shared")
            .unwrap();
        let shape = shapes[first.body].as_ref().unwrap();
        assert!(!Rc::ptr_eq(first,second),"Host-driven generalized uses create distinct actual retained views");
        assert_eq!(first.body, second.body);
        assert_eq!(definition.parameters.len(), 2);
        assert_eq!(definition.hidden.len(), 2);
        assert_eq!(program.bodies[first.body].hidden.len(), 1);
        assert_eq!(shape.creator, 2);
        assert!(
            matches!((first.meanings.as_slice(),second.meanings.as_slice()),([ir::Type::Parameter(a)],[ir::Type::Parameter(b)]) if a!=b)
        );
    }

    #[test]
    fn nested_numeric_callbacks_resolve_delayed_sibling_lengths() {
        let result = "((() -> [Integer; n + m]) * (() -> [Integer; n]))";
        let source=alloc::format!("five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\ntwo: () -> [Integer; 2] = _ => [1, 2]\nhold_value = left right => left\npartial_of = callback => callback (five, two)\nheld = partial_of hold_value\nmake: (a -> {result}) -> a -> {result} = callback => {{ saved = callback\nx => saved x }}\nretained = make held\n(retained, five (), two (), 7, \"s\")");
        let (machine, values, shapes) =
            stored_callback_fixture(&source, crate::decl::Declarations::new());
        assert!(
            matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
        );
        assert!(
            matches!(&values[2],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2)]))
        );
        let Value::Function(parent) = &values[0] else {
            panic!("retained numeric parent")
        };
        let Value::Function(child) = &parent.captures[0] else {
            panic!("original partial")
        };
        assert_eq!(child.filled.len(), 1);
        let program = machine.program().unwrap();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::clone(&meter),
        )
        .unwrap();
        let mut delayed = false;
        crate::vm::admission::visit_closure_parts(
            program,
            &shapes,
            parent,
            &meanings.0,
            Rc::clone(&meter),
            |_, ty| {
                let mut pending = vec![&ty.0[0]];
                while let Some(ty) = pending.pop() {
                    match ty {
                        ir::Type::Sum(parts) => {
                            delayed |= parts.len() == 2
                                && parts.iter().all(|part| {
                                    matches!(part, ir::Type::Parameter(_))
                                });
                            pending.extend(parts);
                        }
                        ir::Type::Function { parameter, result }
                        | ir::Type::Array {
                            element: parameter,
                            length: result,
                        } => pending.extend([&**parameter, &**result]),
                        ir::Type::Tuple(parts) => pending.extend(parts),
                        _ => (),
                    }
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(delayed,"the actual retained projection still has an unresolved n + m relation");
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let opaque = ir::Type::Parameter(usize::MAX);
        let mut roots = InputRoots::collect(
            &values[0],
            &opaque,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        roots
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        let used = meter.charges();
        let snapshot = (
            parent.meanings.clone(),
            child.meanings.clone(),
            parent.captures.as_ptr(),
            child.filled.as_ptr(),
            Rc::strong_count(parent),
            Rc::strong_count(child),
        );
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            work: used.work,
            ..RunLimits::default()
        };
        for bound in [
            None,
            Some(RunBound::Nodes),
            Some(RunBound::Edges),
            Some(RunBound::Work),
        ] {
            for zero in [false, true] {
                if bound.is_none() && zero {
                    continue;
                }
                let mut limits = exact;
                match bound {
                    Some(RunBound::Nodes) => {
                        limits.nodes = if zero { 0 } else { used.nodes - 1 }
                    }
                    Some(RunBound::Edges) => {
                        limits.edges = if zero { 0 } else { used.edges - 1 }
                    }
                    Some(RunBound::Work) => {
                        limits.work = if zero { 0 } else { used.work - 1 }
                    }
                    _ => (),
                }
                let mut trial = InputRoots::collect(
                    &values[0],
                    &opaque,
                    &program.tables.borrow(),
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
                let outcome = trial.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(limits)),
                );
                if let Some(bound) = bound {
                    assert!(
                        matches!(outcome,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                    );
                } else {
                    outcome.unwrap();
                }
                assert_eq!(machine.charged(), fuel);
                assert_eq!((parent.meanings.clone(),child.meanings.clone(),parent.captures.as_ptr(),child.filled.as_ptr(),Rc::strong_count(parent),Rc::strong_count(child)),snapshot,"proof refusal preserves original closure witnesses, buffers and Rc owners");
            }
        }
    }

    #[test]
    fn original_distinct_own_formals_preserve_one_shared_structured_image() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let source="pair = left right => (echo left, echo right)\nsame: a -> a -> (a * a) = pair\nvector_same: Vec<a> -> Vec<a> -> (Vec<a> * Vec<a>) = pair\n(same, vector_same, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = ir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        };
        let string = ir::Type::Meaning {
            index: prelude.string.unwrap(),
            arguments: Vec::new(),
        };
        let vector = prelude.vec.unwrap();
        drop(tables);
        let (Value::Function(same), Value::Function(structured)) =
            (&values[0], &values[1])
        else {
            panic!("original two-formal aliases")
        };
        assert_eq!(program.bodies[same.body].hidden.len(), 2);
        assert!(
            matches!(same.meanings.as_slice(),[ir::Type::Parameter(a),ir::Type::Parameter(b)] if a==b)
        );
        assert!(
            matches!(structured.meanings.as_slice(),[ir::Type::Meaning {index:a,arguments:x},ir::Type::Meaning {index:b,arguments:y}] if *a==vector&&a==b&&matches!((x.as_slice(),y.as_slice()),([ir::Type::Parameter(p)],[ir::Type::Parameter(q)]) if p==q))
        );
        let callable = |left: ir::Type, right: ir::Type| ir::Type::Function {
            parameter: Box::new(left.clone()),
            result: Box::new(ir::Type::Function {
                parameter: Box::new(right.clone()),
                result: Box::new(ir::Type::Tuple(vec![left, right])),
            }),
        };
        let mut proof = crate::vm::admission::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        for ty in [&integer, &string] {
            assert!(proof
                .compare(
                    &callable(ty.clone(), ty.clone()),
                    program,
                    &shapes,
                    same
                )
                .unwrap());
            let vector = ir::Type::Meaning {
                index: vector,
                arguments: vec![ty.clone()],
            };
            assert!(proof
                .compare(
                    &callable(vector.clone(), vector),
                    program,
                    &shapes,
                    structured
                )
                .unwrap());
        }
        assert_eq!(proof.settle().unwrap(), crate::types::LengthState::Settled);
        assert!(!proof.compare(&callable(integer,string),program,&shapes,same).unwrap(),"two original formals mapped to one image cannot diverge in one use");
    }

    #[test]
    fn original_numeric_ambiguity_is_distinct_from_inconsistency_and_later_resolution(
    ) {
        let ambiguous =
            "same: [a; n + m] -> [a; n + m] = xs => xs\nsame [1, 2, 3, 4, 5]";
        let module = crate::parse::parse(crate::lex::lex(ambiguous)).unwrap();
        let errors = match crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        ) {
            Err(errors) => errors,
            Ok(_) => panic!(
                "the original checker accepted an unresolved numeric use"
            ),
        };
        assert!(errors.iter().any(|error|matches!(error,crate::check::Error::Type(crate::infer::Error {reason:crate::infer::Reason::Ambiguous {class},..}) if class=="length")),"{errors:?}");
        let impossible = "need: [Integer; n + 1] -> () = _ => ()\nneed []";
        let module = crate::parse::parse(crate::lex::lex(impossible)).unwrap();
        let errors = match crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        ) {
            Err(errors) => errors,
            Ok(_) => panic!("a nonnegative length plus1 cannot be0"),
        };
        assert!(errors
            .iter()
            .any(|error| matches!(error, crate::check::Error::Type(_))));
        assert!(
            !errors.iter().any(|error| matches!(
                error,
                crate::check::Error::Type(crate::infer::Error {
                    reason: crate::infer::Reason::Ambiguous { .. },
                    ..
                })
            )),
            "inconsistent is not unresolved"
        );
        let (_,values,_)=stored_callback_fixture("same: [a; n + m] -> [a; n] -> [a; n + m] = xs _ => xs\n(same [1, 2, 3, 4, 5] [1, 2], 7, \"s\")",crate::decl::Declarations::new());
        assert!(
            matches!(&values[0],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)])),
            "later sibling n=2 discharges the valid n+m=5 use"
        );
    }

    #[test]
    fn original_creator_arguments_preserve_a_valid_retained_numeric_sum() {
        extern crate std;
        let source = CREATOR_NUMERIC_SOURCE;
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        assert!(
            matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)])),
            "original creator use resolves n=2,m=3 and executes"
        );
        let Value::Function(parent) = &values[0] else {
            panic!("actual returned callback")
        };
        assert!(
            matches!(parent.captures.as_slice(), [Value::Function(_)]),
            "unused source arrays do not become value captures"
        );
        let program = machine.program().unwrap();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::clone(&meter),
        )
        .unwrap();
        std::println!("creator numeric body={} hidden={:?} suffix={:?} creator={} retained={:?} context={:?}",parent.body,program.bodies[parent.body].hidden,shapes[parent.body].as_ref().unwrap().parameters,shapes[parent.body].as_ref().unwrap().creator,parent.meanings,meanings.0);
        crate::vm::admission::visit_closure_parts(
            program,
            &shapes,
            parent,
            &meanings.0,
            Rc::clone(&meter),
            |_, ty| {
                std::println!("original retained callback type={:?}", ty.0);
                Ok(())
            },
        )
        .unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let mut roots = InputRoots::collect(
            &values[0],
            &ir::Type::Parameter(usize::MAX),
            &tables,
            &prelude,
            Rc::clone(&meter),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        roots
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn checked_creator_arguments_keep_the_original_numeric_witnesses() {
        let (_executable, machine, values, shapes) =
            stored_checked_callback_fixture(
                CREATOR_NUMERIC_SOURCE,
                crate::decl::Declarations::new(),
            );
        assert!(
            matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
        );
        let Value::Function(parent) = &values[0] else {
            panic!("checked retained callback")
        };
        assert!(matches!(parent.captures.as_slice(), [Value::Function(_)]));
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let make = tables
            .definitions
            .iter()
            .find(|definition| definition.label == "make")
            .unwrap();
        let ir::Type::Function {
            parameter: left,
            result,
        } = &make.ty
        else {
            panic!("original make signature")
        };
        let ir::Type::Function {
            parameter: right, ..
        } = &**result
        else {
            panic!("original second parameter")
        };
        let (
            ir::Type::Array { length: n, .. },
            ir::Type::Array { length: m, .. },
        ) = (&**left, &**right)
        else {
            panic!("original numeric argument places")
        };
        let (ir::Type::Parameter(n), ir::Type::Parameter(m)) = (&**n, &**m)
        else {
            panic!("original number binder IDs")
        };
        assert_ne!(n, m);
        let body = &program.bodies[parent.body];
        let shape = shapes[parent.body].as_ref().unwrap();
        for (id, expected) in [(*n, 2), (*m, 3)] {
            let position = body
                .hidden
                .iter()
                .chain(&shape.parameters)
                .position(|known| *known == id)
                .expect("original retained number binder");
            assert!(matches!(&parent.meanings[position],ir::Type::Number(value) if value.to_u64()==Some(expected)),"actual creator numeric binding preserves original ID, not vector order");
        }
        drop(tables);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::clone(&meter),
        )
        .unwrap();
        let mut exact = false;
        crate::vm::admission::visit_closure_parts(program,&shapes,parent,&meanings.0,Rc::clone(&meter),|_,ty|{exact=matches!(&ty.0[0],ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {length,..} if matches!(&**length,ir::Type::Number(n) if n.to_u64()==Some(5))));Ok(())}).unwrap();
        assert!(exact);
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let mut roots = InputRoots::collect(
            &values[0],
            &ir::Type::Parameter(usize::MAX),
            &tables,
            &prelude,
            Rc::clone(&meter),
        )
        .unwrap();
        let integer = prelude.integer.unwrap();
        drop(tables);
        let fuel = machine.charged();
        roots
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        assert_eq!(machine.charged(), fuel);
        let expected = ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Array {
                element: Box::new(ir::Type::Meaning {
                    index: integer,
                    arguments: Vec::new(),
                }),
                length: Box::new(ir::Type::Sum(vec![
                    ir::Type::Number(2.into()),
                    ir::Type::Number(3.into()),
                ])),
            }),
        };
        let mut typed = InputRoots::collect(
            &values[0],
            &expected,
            &program.tables.borrow(),
            &prelude,
            Rc::clone(&meter),
        )
        .unwrap();
        typed
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        let mut wrong = parent.as_ref().clone();
        wrong.captures[0] = values[2].clone();
        let wrong = Value::Function(Rc::new(wrong));
        for expected in [ir::Type::Parameter(usize::MAX), expected] {
            let mut invalid = InputRoots::collect(
                &wrong,
                &expected,
                &program.tables.borrow(),
                &prelude,
                Rc::clone(&meter),
            )
            .unwrap();
            assert!(
                matches!(
                    invalid.closure_parts(
                        program,
                        &shapes,
                        &prelude,
                        Rc::clone(&meter)
                    ),
                    Err(RunError::InvalidInputReference { .. })
                ),
                "preserved n2/m3 and actual expected5 cannot accept four"
            );
        }
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn checked_retained_array_validation_uses_its_normalized_numeric_length() {
        let source="make: [Integer; n] -> [Integer; m] -> [Integer; n + m] -> () -> [Integer; n + m] = left right values => { saved = values\n_ => saved }\nretained = make [1, 2] [3, 4, 5] [1, 2, 3, 4, 5]\nactual = retained ()\n(retained, actual, [1, 2, 3, 4], 7, \"s\")";
        let (_executable, machine, values, shapes) =
            stored_checked_callback_fixture(
                source,
                crate::decl::Declarations::new(),
            );
        assert!(
            matches!(&values[1],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
        );
        let Value::Function(parent) = &values[0] else {
            panic!("checked retained array")
        };
        assert!(
            matches!(parent.captures.as_slice(),[Value::Seq(parts)] if parts.len()==5)
        );
        let program = machine.program().unwrap();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::clone(&meter),
        )
        .unwrap();
        let mut normalized = false;
        crate::vm::admission::visit_closure_parts(program,&shapes,parent,&meanings.0,Rc::clone(&meter),|_,ty|{normalized=matches!(&ty.0[0],ir::Type::Array {length,..} if matches!(&**length,ir::Type::Number(n) if n.to_u64()==Some(5)));Ok(())}).unwrap();
        assert!(normalized);
        let mut wrong = parent.as_ref().clone();
        wrong.captures[0] = values[2].clone();
        let wrong = Value::Function(Rc::new(wrong));
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::clone(&meter),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &wrong,
            &expected,
            &tables,
            &prelude,
            Rc::clone(&meter),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        valid
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::clone(&meter)
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "a known numeric length5 does not admit an actual array4"
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn original_parent_array_lengths_share_one_numeric_constraint() {
        let source="make: [Integer; n] -> [Integer; n] -> () -> ([Integer; n] * [Integer; n]) = left right => { saved_left = left\nsaved_right = right\n_ => (saved_left, saved_right) }\nretained = make [1, 2] [3, 4]\nactual = retained ()\n(retained, actual, [5, 6, 7], 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original shared-length parent")
        };
        assert!(
            matches!(parent.captures.as_slice(),[Value::Seq(a),Value::Seq(b)] if a.len()==2&&b.len()==2)
        );
        assert!(
            matches!(&values[1],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Seq(a),Value::Seq(b)] if matches!(a.as_slice(),[Value::Int(1),Value::Int(2)])&&matches!(b.as_slice(),[Value::Int(3),Value::Int(4)])))
        );
        let mut wrong = parent.as_ref().clone();
        wrong.captures[0] = values[2].clone();
        let wrong = Value::Function(Rc::new(wrong));
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &wrong,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        valid
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "one typed n cannot be both an actual length2 and length3"
        );
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn original_parent_arrays_and_callback_join_one_retained_sum_proof() {
        let source="five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nfour: () -> [Integer; 4] = _ => [1, 2, 3, 4]\nmake: [Integer; n] -> [Integer; m] -> (() -> [Integer; n + m]) -> () -> ([Integer; n] * [Integer; m] * [Integer; n + m]) = left right callback => { saved_left = left\nsaved_right = right\nsaved_callback = callback\n_ => (saved_left, saved_right, saved_callback ()) }\nretained = make [1, 2] [3, 4, 5] five\nactual = retained ()\n(retained, actual, four, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original retained parent")
        };
        assert_eq!(parent.captures.len(), 3);
        assert_eq!(
            parent
                .captures
                .iter()
                .filter(|value| matches!(value, Value::Seq(_)))
                .count(),
            2
        );
        let callback = parent
            .captures
            .iter()
            .position(|value| matches!(value, Value::Function(_)))
            .unwrap();
        assert!(
            matches!(&values[1],Value::Tuple(parts) if matches!(parts.as_slice(),[Value::Seq(a),Value::Seq(b),Value::Seq(c)] if a.len()==2&&b.len()==3&&matches!(c.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)])))
        );
        let mut wrong = parent.as_ref().clone();
        wrong.captures[callback] = values[2].clone();
        let wrong = Value::Function(Rc::new(wrong));
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let mut valid = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut invalid = InputRoots::collect(
            &wrong,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        let fuel = machine.charged();
        valid
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            matches!(
                invalid.closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default()))
                ),
                Err(RunError::InvalidInputReference { .. })
            ),
            "actual n2/m3 and callback length4 are inconsistent together"
        );
        assert_eq!(machine.charged(), fuel);
    }

    fn packed_numeric_creator(generic: bool) {
        let element = if generic { "a" } else { "Integer" };
        let choice = alloc::format!("((() -> [{element}; n + m]) | ())");
        let source=alloc::format!("five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nmake: [{element}; n] -> [{element}; m] -> {choice} -> () -> {choice} = left right callback => {{ saved = callback\n_ => saved }}\nleft_values: [Integer; 2] = [1, 2]\nright_values: [Integer; 3] = [3, 4, 5]\nretained = make left_values right_values five\nactual = retained ()\nknown = five ()\n(retained, actual, known, 7, \"s\")");
        let (machine, values, shapes) =
            stored_callback_fixture(&source, crate::decl::Declarations::new());
        assert!(
            matches!(&values[2],Value::Seq(parts) if matches!(parts.as_slice(),[Value::Int(1),Value::Int(2),Value::Int(3),Value::Int(4),Value::Int(5)]))
        );
        let Value::Function(parent) = &values[0] else {
            panic!("original packed-value parent")
        };
        let [Value::Packed(packed)] = parent.captures.as_slice() else {
            panic!("actual packed capture")
        };
        assert!(matches!(packed.value(), Value::Function(_)));
        assert!(
            matches!(packed.source_type(),ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {length,..} if matches!(&**length,ir::Type::Number(n) if n.to_u64()==Some(5))))
        );
        assert!(
            matches!(&values[1],Value::Packed(actual) if Rc::ptr_eq(actual,packed)),
            "original execution returns the retained immutable packed value"
        );
        let program = machine.program().unwrap();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::clone(&meter),
        )
        .unwrap();
        let mut symbolic = false;
        crate::vm::admission::visit_closure_parts(program,&shapes,parent,&meanings.0,Rc::clone(&meter),|_,ty|{symbolic=matches!(&ty.0[0],ir::Type::Packed(parts) if parts.iter().any(|part|matches!(part,ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {length,..} if matches!(&**length,ir::Type::Sum(parts) if parts.len()==2&&parts.iter().all(|part|matches!(part,ir::Type::Parameter(_))))))));Ok(())}).unwrap();
        assert!(
            symbolic,
            "original retained expected choice still contains the erased n+m"
        );
        if generic {
            let capture = &shapes[parent.body].as_ref().unwrap().captures.0[0];
            assert!(
                matches!(capture,ir::Type::Packed(parts) if parts.iter().any(|part|matches!(part,ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {element,..} if matches!(&**element,ir::Type::Parameter(_)))))),
                "original generic expected element a remains erased"
            );
        }
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let collect = || {
            InputRoots::collect(
                &values[0],
                &expected,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap()
        };
        let fuel = machine.charged();
        let original = parent.meanings.clone();
        let owners = (Rc::strong_count(parent), Rc::strong_count(packed));
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        collect()
            .closure_parts(program, &shapes, &prelude, Rc::clone(&meter))
            .unwrap();
        let used = meter.charges();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let amount = match bound {
                RunBound::Nodes => used.nodes as u64,
                RunBound::Edges => used.edges as u64,
                RunBound::Work => used.work,
                _ => unreachable!(),
            };
            for quota in [0, amount - 1, amount] {
                let mut limits = RunLimits::default();
                match bound {
                    RunBound::Nodes => limits.nodes = quota as usize,
                    RunBound::Edges => limits.edges = quota as usize,
                    RunBound::Work => limits.work = quota,
                    _ => unreachable!(),
                }
                let meter = Rc::new(RunMeter::new(limits));
                let result = collect().closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::clone(&meter),
                );
                if quota == amount {
                    assert!(result.is_ok());
                    assert_eq!(meter.exhausted(), None);
                } else {
                    assert!(
                        matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                    );
                    assert_eq!(meter.exhausted(), Some(bound));
                }
                assert_eq!(parent.meanings, original);
                assert_eq!(
                    (Rc::strong_count(parent), Rc::strong_count(packed)),
                    owners
                );
                assert_eq!(machine.charged(), fuel);
            }
        }
        let bad = Value::Packed(Rc::new(
            crate::value::Packed::from_data(
                packed.source_type().clone(),
                packed.target_type().clone(),
                &Value::Int(7),
            )
            .unwrap(),
        ));
        let mut wrong = parent.as_ref().clone();
        wrong.captures[0] = bad;
        let wrong = Value::Function(Rc::new(wrong));
        let mut invalid = InputRoots::collect(
            &wrong,
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        assert!(matches!(invalid.closure_parts(program,&shapes,&prelude,Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidInputReference {..})),"immutable descriptive source does not admit a wrong actual payload");
    }

    #[test]
    fn original_packed_numeric_callback_preserves_its_valid_creator_use() {
        packed_numeric_creator(false);
    }
    #[test]
    fn original_packed_generic_numeric_callback_preserves_its_valid_creator_use(
    ) {
        packed_numeric_creator(true);
    }

    #[test]
    fn original_packed_alternative_respects_its_retained_sibling_values() {
        let source="flip: Integer -> Bool = value => value > 0\nmake: a -> b -> ((a -> b) | (b -> a)) -> () -> (a * b * ((a -> b) | (b -> a))) = left right callback => { saved_left = left\nsaved_right = right\nsaved_callback = callback\n_ => (saved_left, saved_right, saved_callback) }\nleft_value: Bool = True\nright_value: Integer = 7\nretained = make left_value right_value flip\nactual = retained ()\n(retained, actual, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original two-choice creator")
        };
        assert_eq!(parent.captures.len(), 3);
        let packed = parent
            .captures
            .iter()
            .find_map(|value| {
                if let Value::Packed(packed) = value {
                    Some(packed)
                } else {
                    None
                }
            })
            .unwrap();
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let boolean = prelude.bool.unwrap();
        assert!(
            matches!(packed.source_type(),ir::Type::Function {parameter,result} if matches!(&**parameter,ir::Type::Meaning {index,arguments} if *index==integer&&arguments.is_empty())&&matches!(&**result,ir::Type::Meaning {index,arguments} if *index==boolean&&arguments.is_empty()))
        );
        assert!(parent.captures.iter().any(|value| prelude.is_true(value)));
        assert!(parent
            .captures
            .iter()
            .any(|value| matches!(value, Value::Int(7))));
        assert!(
            matches!(&values[1],Value::Tuple(parts) if parts.len()==3&&prelude.is_true(&parts[0])&&matches!(parts[1],Value::Int(7)))
        );
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut open = 0;
        crate::vm::admission::visit_closure_parts(
            program,
            &shapes,
            parent,
            &meanings.0,
            Rc::new(RunMeter::new(RunLimits::default())),
            |_, ty| {
                if matches!(&ty.0[0], ir::Type::Parameter(_)) {
                    open += 1;
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(
            open, 2,
            "both original sibling types remain erased before proof"
        );
        let fuel = machine.charged();
        let expected = ir::Type::Parameter(usize::MAX);
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn packed_replay_checks_later_choices_and_branch_exposed_callbacks() {
        let source="five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nmake: [Integer; n] -> [Integer; m] -> ((() -> [Integer; n + m]) | ()) -> () -> ((() -> [Integer; n + m]) | ()) = left right callback => { saved = callback\n_ => saved }\nleft: [Integer; 2] = [1, 2]\nright: [Integer; 3] = [3, 4, 5]\nretained = make left right five\n(retained, five, [1, 2], [3, 4, 5], 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original numeric packed creator")
        };
        let [packed @ Value::Packed(schema)] = parent.captures.as_slice()
        else {
            panic!("original immutable packed callback")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let array = |length| ir::Type::Array {
            element: Box::new(ir::Type::Meaning {
                index: integer,
                arguments: Vec::new(),
            }),
            length: Box::new(length),
        };
        let callable = |length| ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(array(length)),
        };
        let p = usize::MAX - 1;
        let q = usize::MAX - 2;
        let a = usize::MAX - 3;
        let double = callable(ir::Type::Sum(vec![
            ir::Type::Parameter(p),
            ir::Type::Parameter(p),
        ]));
        let sum = callable(ir::Type::Sum(vec![
            ir::Type::Parameter(p),
            ir::Type::Parameter(q),
        ]));
        assert!(
            matches!(schema.source_type(),ir::Type::Function {result,..} if matches!(&**result,ir::Type::Array {length,..} if matches!(&**length,ir::Type::Number(n) if n.to_u64()==Some(5))))
        );
        // The values and bodies are genuine; only these alternative equations
        // are mechanical, isolating scheduler fairness and late discovery.
        let fuel = machine.charged();
        for sibling in [false, true] {
            let meter = Rc::new(RunMeter::new(RunLimits::default()));
            let mut proof =
                crate::vm::admission::Prototype::new(Rc::clone(&meter))
                    .unwrap();
            proof
                .retain(
                    packed,
                    &ir::Type::Packed(vec![double.clone(), sum.clone()]),
                    &tables,
                )
                .unwrap();
            if sibling {
                proof
                    .retain(&values[2], &array(ir::Type::Parameter(p)), &tables)
                    .unwrap();
                proof
                    .retain(&values[3], &array(ir::Type::Parameter(q)), &tables)
                    .unwrap();
            }
            assert!(proof.validate(program,&shapes,&prelude).unwrap(),"later finite choice must survive the impossible first numeric branch and sibling constraints");
        }
        for (value, valid) in [(&values[1], true), (&values[4], false)] {
            let mut proof = crate::vm::admission::Prototype::new(Rc::new(
                RunMeter::new(RunLimits::default()),
            ))
            .unwrap();
            proof
                .retain(
                    packed,
                    &ir::Type::Packed(vec![
                        ir::Type::Parameter(a),
                        ir::Type::Unit,
                    ]),
                    &tables,
                )
                .unwrap();
            proof
                .retain(value, &ir::Type::Parameter(a), &tables)
                .unwrap();
            assert_eq!(proof.validate(program,&shapes,&prelude).unwrap(),valid,"the branch exposes a concrete callback obligation in the sibling");
        }
        let mut proof = crate::vm::admission::Prototype::new(Rc::new(
            RunMeter::new(RunLimits::default()),
        ))
        .unwrap();
        proof
            .retain(
                packed,
                &ir::Type::Packed(vec![
                    callable(ir::Type::Parameter(p)),
                    callable(ir::Type::Parameter(q)),
                ]),
                &tables,
            )
            .unwrap();
        proof
            .retain(&values[2], &array(ir::Type::Parameter(p)), &tables)
            .unwrap();
        proof
            .retain(&values[3], &array(ir::Type::Parameter(q)), &tables)
            .unwrap();
        assert!(
            !proof.validate(program, &shapes, &prelude).unwrap(),
            "neither alternative may evade the retained length2/3 equations"
        );
        assert_eq!(machine.charged(), fuel);
        let array_type = array(ir::Type::Number(3.into()));
        let array_value = Value::Packed(Rc::new(
            crate::value::Packed::from_data(
                array_type.clone(),
                ir::Type::Packed(vec![array_type, ir::Type::Unit]),
                &values[3],
            )
            .unwrap(),
        ));
        for (value, valid) in [(&values[3], true), (&values[2], false)] {
            let mut proof = crate::vm::admission::Prototype::new(Rc::new(
                RunMeter::new(RunLimits::default()),
            ))
            .unwrap();
            proof
                .retain(
                    &array_value,
                    &ir::Type::Packed(vec![
                        ir::Type::Parameter(a),
                        ir::Type::Unit,
                    ]),
                    &tables,
                )
                .unwrap();
            proof
                .retain(value, &ir::Type::Parameter(a), &tables)
                .unwrap();
            assert_eq!(
                proof.validate(program, &shapes, &prelude).unwrap(),
                valid,
                "a branch-exposed Array retains its actual length obligation"
            );
        }
        let inner_type = ir::Type::Packed(vec![
            schema.source_type().clone(),
            ir::Type::Unit,
        ]);
        let outer = Value::Packed(Rc::new(
            crate::value::Packed::from_data(
                inner_type.clone(),
                ir::Type::Packed(vec![inner_type.clone(), ir::Type::Unit]),
                packed,
            )
            .unwrap(),
        ));
        let bad_inner = Value::Packed(Rc::new(
            crate::value::Packed::from_data(
                schema.source_type().clone(),
                schema.target_type().clone(),
                &Value::Int(7),
            )
            .unwrap(),
        ));
        for (value, valid) in [(packed, true), (&bad_inner, false)] {
            let mut proof = crate::vm::admission::Prototype::new(Rc::new(
                RunMeter::new(RunLimits::default()),
            ))
            .unwrap();
            proof
                .retain(
                    &outer,
                    &ir::Type::Packed(vec![
                        ir::Type::Parameter(a),
                        ir::Type::Unit,
                    ]),
                    &tables,
                )
                .unwrap();
            proof
                .retain(value, &ir::Type::Parameter(a), &tables)
                .unwrap();
            assert_eq!(proof.validate(program,&shapes,&prelude).unwrap(),valid,"a branch-exposed Packed sibling is strictly rechecked with its payload");
        }
    }

    #[test]
    fn original_independent_packed_creators_align_without_shared_payload_identity(
    ) {
        for reverse in [false, true] {
            let (first, second) = if reverse {
                ("second_identity", "first_identity")
            } else {
                ("first_identity", "second_identity")
            };
            let source=alloc::format!("first_identity = value => value\nsecond_identity = value => value\nmake: a -> () -> (a | ()) = value => {{ saved: (a | ()) = value\n_ => saved }}\nretain: (() -> (a | ())) -> (() -> (a | ())) -> () -> ((a | ()) * (a | ())) = first second => {{ saved_first = first\nsaved_second = second\n_ => (saved_first (), saved_second ()) }}\nretained = retain (make {first}) (make {second})\nactual = retained ()\n(retained, actual, 7, \"s\")");
            let (machine, values, shapes) = stored_callback_fixture(
                &source,
                crate::decl::Declarations::new(),
            );
            let Value::Function(parent) = &values[0] else {
                panic!("original independent creator parent")
            };
            let [Value::Function(first), Value::Function(second)] =
                parent.captures.as_slice()
            else {
                panic!("two independently created child values")
            };
            assert!(!Rc::ptr_eq(first, second));
            let ([Value::Packed(a)], [Value::Packed(b)]) =
                (first.captures.as_slice(), second.captures.as_slice())
            else {
                panic!("actual independent packed captures")
            };
            for packed in [a, b] {
                assert!(matches!(packed.source_type(),ir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(ir::Type::Parameter(a),ir::Type::Parameter(b)) if a==b)),"each original independent source remains an abstract repeated-parameter function");
            }
            let (Value::Function(a), Value::Function(b)) =
                (a.value(), b.value())
            else {
                panic!("actual independent callback payloads")
            };
            assert!(!Rc::ptr_eq(a, b));
            assert_ne!(a.body, b.body);
            assert!(matches!(&values[1],Value::Tuple(parts) if parts.len()==2));
            let program = machine.program().unwrap();
            let meanings = crate::vm::admission::closure_context(
                program,
                &shapes,
                parent,
                None,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            let mut binder = None;
            let mut count = 0;
            crate::vm::admission::visit_closure_parts(
                program,
                &shapes,
                parent,
                &meanings.0,
                Rc::new(RunMeter::new(RunLimits::default())),
                |_, ty| {
                    let ir::Type::Function { parameter, result } = &ty.0[0]
                    else {
                        panic!("original parent capture is callable")
                    };
                    assert!(matches!(&**parameter, ir::Type::Unit));
                    let ir::Type::Packed(parts) = &**result else {
                        panic!("original child returns choice")
                    };
                    let [ir::Type::Parameter(id), ir::Type::Unit] =
                        parts.as_slice()
                    else {
                        panic!("original shared abstract capture result")
                    };
                    if let Some(prior) = binder {
                        assert_eq!(prior, *id);
                    } else {
                        binder = Some(*id);
                    }
                    count += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(count, 2);
            let tables = program.tables.borrow();
            let prelude = Prelude::new(&tables);
            let fuel = machine.charged();
            let mut roots = InputRoots::collect(
                &values[0],
                &ir::Type::Parameter(usize::MAX),
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            roots
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert_eq!(machine.charged(), fuel);
        }
    }

    #[test]
    fn original_distinct_packed_creators_preserve_their_shared_caller_image() {
        let source="identity = value => value\nmake: a -> () -> (a | ()) = value => { saved: (a | ()) = value\n_ => saved }\nretain: (() -> (a | ())) -> (() -> (a | ())) -> () -> ((a | ()) * (a | ())) = first second => { saved_first = first\nsaved_second = second\n_ => (saved_first (), saved_second ()) }\ntogether = value => retain (make value) (make value)\nretained = together identity\nactual = retained ()\n(retained, actual, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original shared caller parent")
        };
        let [Value::Function(first), Value::Function(second)] =
            parent.captures.as_slice()
        else {
            panic!("two actually retained child creators")
        };
        assert!(!Rc::ptr_eq(first, second));
        assert_eq!(first.body, second.body);
        let ([Value::Packed(a)], [Value::Packed(b)]) =
            (first.captures.as_slice(), second.captures.as_slice())
        else {
            panic!("original child packed values")
        };
        assert!(crate::value::resource::type_equal(
            a.source_type(),
            b.source_type()
        ));
        assert_eq!(first.meanings, second.meanings);
        assert!(
            matches!(a.source_type(),ir::Type::Function {parameter,result} if matches!((&**parameter,&**result),(ir::Type::Parameter(a),ir::Type::Parameter(b)) if a==b))
        );
        assert!(
            matches!((a.value(),b.value()),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b)),
            "one actual caller value was packed twice"
        );
        assert!(matches!(&values[1],Value::Tuple(parts) if parts.len()==2));
        let program = machine.program().unwrap();
        assert!(program.bodies[parent.body].hidden.is_empty());
        assert!(parent.meanings.is_empty());
        assert_eq!(shapes[parent.body].as_ref().unwrap().creator, 1);
        for child in [first, second] {
            assert_eq!(program.bodies[child.body].hidden.len(), 1);
            assert!(
                matches!(child.meanings.as_slice(),[ir::Type::Function {parameter,result}] if matches!((&**parameter,&**result),(ir::Type::Parameter(a),ir::Type::Parameter(b)) if a==b))
            );
        }
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let fuel = machine.charged();
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn original_numeric_packed_creators_preserve_their_shared_caller_image() {
        let source="twice: [(); n + n] -> [(); n + n] = value => value\nmake: a -> () -> (a | ()) = value => { saved: (a | ()) = value\n_ => saved }\nretain: (() -> (a | ())) -> (() -> (a | ())) -> () -> ((a | ()) * (a | ())) = first second => { saved_first = first\nsaved_second = second\n_ => (saved_first (), saved_second ()) }\ntogether = value => retain (make value) (make value)\nretained = together twice\nactual = retained ()\n(retained, actual, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Function(parent) = &values[0] else {
            panic!("original shared caller parent")
        };
        let [Value::Function(first), Value::Function(second)] =
            parent.captures.as_slice()
        else {
            panic!("two actually retained child creators")
        };
        assert!(!Rc::ptr_eq(first, second));
        assert_eq!(first.body, second.body);
        let ([Value::Packed(a)], [Value::Packed(b)]) =
            (first.captures.as_slice(), second.captures.as_slice())
        else {
            panic!("original child packed values")
        };
        assert!(crate::value::resource::type_equal(
            a.source_type(),
            b.source_type()
        ));
        assert_eq!(first.meanings, second.meanings);
        for packed in [a, b] {
            let ir::Type::Function { parameter, result } = packed.source_type()
            else {
                panic!("original numeric callback source")
            };
            assert!(crate::value::resource::type_equal(parameter, result));
            let ir::Type::Array { element, length } = &**parameter else {
                panic!("original symbolic array parameter: {parameter:?}")
            };
            assert!(matches!(&**element, ir::Type::Unit));
            assert!(matches!(&**length,ir::Type::Sum(parts) if matches!(parts.as_slice(),[ir::Type::Parameter(a),ir::Type::Parameter(b)] if a==b)),"original source retains doubled abstract numeric parameter: {length:?}");
        }
        assert!(
            matches!((a.value(),b.value()),(Value::Function(a),Value::Function(b)) if Rc::ptr_eq(a,b)),
            "one actual caller value was packed twice"
        );
        assert!(matches!(&values[1],Value::Tuple(parts) if parts.len()==2));
        let program = machine.program().unwrap();
        assert!(program.bodies[parent.body].hidden.is_empty());
        assert!(parent.meanings.is_empty());
        assert_eq!(shapes[parent.body].as_ref().unwrap().creator, 1);
        for child in [first, second] {
            assert_eq!(program.bodies[child.body].hidden.len(), 1);
            assert_eq!(child.meanings.len(), 1);
            assert!(crate::value::resource::type_equal(
                &child.meanings[0],
                a.source_type()
            ));
        }
        let meanings = crate::vm::admission::closure_context(
            program,
            &shapes,
            parent,
            None,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut binder = None;
        let mut count = 0;
        crate::vm::admission::visit_closure_parts(
            program,
            &shapes,
            parent,
            &meanings.0,
            Rc::new(RunMeter::new(RunLimits::default())),
            |_, ty| {
                let ir::Type::Function { parameter, result } = &ty.0[0] else {
                    panic!("original parent callable capture")
                };
                assert!(matches!(&**parameter, ir::Type::Unit));
                let ir::Type::Packed(parts) = &**result else {
                    panic!("original child choice")
                };
                let [ir::Type::Parameter(id), ir::Type::Unit] =
                    parts.as_slice()
                else {
                    panic!("original shared requirement")
                };
                if let Some(prior) = binder {
                    assert_eq!(prior, *id);
                } else {
                    binder = Some(*id);
                }
                count += 1;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(count, 2);
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let fuel = machine.charged();
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert_eq!(machine.charged(), fuel);
    }

    #[test]
    fn original_abstract_pack_sources_retain_shared_creator_witness_images() {
        let source="identity = x => x\nmake: a -> () -> ((a | ()) * (a | ())) = value => { first: (a | ()) = value\nsecond: (a | ()) = value\n_ => (first, second) }\nobserve = retained => (retained, retained ())\nobserved = observe (make identity)\nother = make identity\n(observed, other, 7, \"s\")";
        let (machine, values, shapes) =
            stored_callback_fixture(source, crate::decl::Declarations::new());
        let Value::Tuple(observed) = &values[0] else {
            panic!("one original observed instance")
        };
        let (Value::Function(parent), Value::Function(other)) =
            (&observed[0], &values[1])
        else {
            panic!("original generic creators")
        };
        let [Value::Packed(first), Value::Packed(second)] =
            parent.captures.as_slice()
        else {
            panic!("two original packed captures")
        };
        assert!(!Rc::ptr_eq(first, second));
        let Value::Tuple(parts) = &observed[1] else {
            panic!("original returned pair")
        };
        assert_eq!(parts.len(), 2);
        for value in parts.iter() {
            let Value::Packed(actual) = value else {
                panic!("actual packed return")
            };
            assert!(
                matches!(actual.source_type(),ir::Type::Packed(parts) if parts.len()==2&&parts.iter().any(|part|crate::value::resource::type_equal(part,first.source_type()))),
                "original return adds a descriptive outer Packed layer"
            );
        }
        let ir::Type::Function { parameter, result } = first.source_type()
        else {
            panic!("original packed generic function source")
        };
        let (ir::Type::Parameter(q), ir::Type::Parameter(r)) =
            (&**parameter, &**result)
        else {
            panic!("expected genuine residual abstract source")
        };
        assert_eq!(q, r);
        assert!(crate::value::resource::type_equal(
            first.source_type(),
            second.source_type()
        ));
        assert!(parent.meanings.iter().any(|meaning|crate::value::resource::type_equal(meaning,first.source_type())),"original retained witness carries the whole shared abstract function image");
        let program = machine.program().unwrap();
        assert_eq!(parent.body, other.body);
        assert!(
            matches!(other.meanings.as_slice(),[ir::Type::Function {parameter,result}] if matches!((&**parameter,&**result),(ir::Type::Parameter(a),ir::Type::Parameter(b)) if a==b&&a!=q)),
            "independent creator keeps its distinct actual image"
        );
        let mut producers = 0;
        for body in &program.bodies {
            for block in &body.blocks {
                for statement in &block.statements {
                    if let crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Pack {
                            tag: ir::Type::Parameter(id),
                            ..
                        },
                    ) = statement
                    {
                        assert!(body.hidden.contains(id));
                        producers += 1;
                    }
                }
            }
        }
        assert_eq!(producers, 2);
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let expected = ir::Type::Parameter(usize::MAX);
        let fuel = machine.charged();
        for value in [&observed[0], &values[1]] {
            let mut roots = InputRoots::collect(
                value,
                &expected,
                &tables,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
            roots
                .closure_parts(
                    program,
                    &shapes,
                    &prelude,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
        }
        assert_eq!(machine.charged(), fuel);
        // Mechanical alpha-renaming of the second genuine view gives equal
        // raw IDs without claiming the two creator instances share history.
        let mut renamed = other.as_ref().clone();
        renamed.meanings = parent.meanings.clone();
        for capture in &mut renamed.captures {
            let Value::Packed(original) = capture else {
                panic!("original second packed capture")
            };
            *capture = Value::Packed(Rc::new(
                crate::value::Packed::from_data(
                    first.source_type().clone(),
                    first.target_type().clone(),
                    original.value(),
                )
                .unwrap(),
            ));
        }
        let required = |id| ir::Type::Function {
            parameter: Box::new(ir::Type::Unit),
            result: Box::new(ir::Type::Tuple(vec![
                ir::Type::Packed(vec![ir::Type::Parameter(id), ir::Type::Unit]),
                ir::Type::Packed(vec![ir::Type::Parameter(id), ir::Type::Unit]),
            ])),
        };
        for shared in [false, true] {
            let mut proof = crate::vm::admission::Prototype::new(Rc::new(
                RunMeter::new(RunLimits::default()),
            ))
            .unwrap();
            assert!(proof
                .compare(&required(usize::MAX - 1), program, &shapes, parent)
                .unwrap());
            assert!(proof
                .compare(
                    &required(if shared {
                        usize::MAX - 1
                    } else {
                        usize::MAX - 2
                    }),
                    program,
                    &shapes,
                    &renamed
                )
                .unwrap());
            assert!(proof.validate(program,&shapes,&prelude).unwrap(),"independent alpha-equivalent views may align through a shared requirement without claiming shared history");
        }
        for reverse in [false, true] {
            let run = |limits| {
                let meter = Rc::new(RunMeter::new(limits));
                let result = (|| {
                    let mut proof = crate::vm::admission::Prototype::new(
                        Rc::clone(&meter),
                    )?;
                    let left = usize::MAX - 1;
                    let right = usize::MAX - 2;
                    let callback = ir::Type::Function {
                        parameter: Box::new(ir::Type::Parameter(left)),
                        result: Box::new(ir::Type::Parameter(right)),
                    };
                    if reverse {
                        proof.retain(first.value(), &callback, &tables)?;
                    }
                    for (child, id) in if reverse {
                        [(&renamed, right), (parent.as_ref(), left)]
                    } else {
                        [(parent.as_ref(), left), (&renamed, right)]
                    } {
                        assert!(proof.compare(
                            &required(id),
                            program,
                            &shapes,
                            child
                        )?);
                    }
                    if !reverse {
                        proof.retain(first.value(), &callback, &tables)?;
                    }
                    proof.validate(program, &shapes, &prelude)
                })();
                (result, meter.charges(), meter.exhausted())
            };
            let (result, used, exhausted) = run(RunLimits::default());
            assert_eq!(result, Ok(true));
            assert_eq!(exhausted, None);
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let amount = match bound {
                    RunBound::Nodes => used.nodes as u64,
                    RunBound::Edges => used.edges as u64,
                    RunBound::Work => used.work,
                    _ => unreachable!(),
                };
                for quota in [0, amount - 1, amount] {
                    let mut limits = RunLimits::default();
                    match bound {
                        RunBound::Nodes => limits.nodes = quota as usize,
                        RunBound::Edges => limits.edges = quota as usize,
                        RunBound::Work => limits.work = quota,
                        _ => unreachable!(),
                    }
                    let (result, _, exhausted) = run(limits);
                    if quota == amount {
                        assert_eq!(result, Ok(true));
                        assert_eq!(exhausted, None);
                    } else {
                        assert!(
                            matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                        );
                        assert_eq!(exhausted, Some(bound));
                    }
                    assert_eq!(machine.charged(), fuel);
                }
            }
        }
    }

    const CREATOR_NUMERIC_SOURCE:&str="five: () -> [Integer; 5] = _ => [1, 2, 3, 4, 5]\nfour: () -> [Integer; 4] = _ => [1, 2, 3, 4]\nmake: [Integer; n] -> [Integer; m] -> (() -> [Integer; n + m]) -> () -> [Integer; n + m] = left right callback => { saved = callback\n_ => saved () }\nretained = make [1, 2] [3, 4, 5] five\nactual = retained ()\n(retained, actual, four, 7, \"s\")";

    const ALIAS_SCOPE_SOURCE:&str="origin = x => echo x\nalias = origin\nvector_alias: Vec<a> -> Vec<a> = origin\nmake = x => { alias_value = alias\ny => (x, alias_value y) }\n(alias, vector_alias, make 7, make \"s\", 7, \"s\")";

    #[test]
    fn original_alias_images_and_independent_creators_keep_formal_scope_evidence(
    ) {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let (machine, values, shapes) =
            stored_callback_fixture(ALIAS_SCOPE_SOURCE, declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "origin")
            .unwrap();
        let own = &tables.definitions[definition].parameters;
        let (
            Value::Function(alias),
            Value::Function(vector),
            Value::Function(first),
            Value::Function(second),
        ) = (&values[0], &values[1], &values[2], &values[3])
        else {
            panic!("actual stored source callbacks")
        };
        let hidden = &program.bodies[alias.body].hidden;
        let position = hidden
            .iter()
            .position(|id| own.contains(id))
            .expect("original hidden own formal");
        let formal = hidden[position];
        let ir::Type::Parameter(image) = alias.meanings[position] else {
            panic!("original generic alias image: {:?}", alias.meanings)
        };
        assert_ne!(
            formal, image,
            "the genuine alias renames original Q to effective Y"
        );
        assert_eq!(alias.body, vector.body);
        assert!(
            matches!(&vector.meanings[position],ir::Type::Meaning {arguments,..} if matches!(arguments.as_slice(),[ir::Type::Parameter(_)])),
            "a structured original image survives unchanged"
        );
        assert_eq!(first.body, second.body);
        assert!(!Rc::ptr_eq(first, second));
        assert!(first
            .captures
            .iter()
            .any(|value| matches!(value, Value::Int(7))));
        assert!(second.captures.iter().any(
            |value| matches!(value,Value::Text(text) if text.as_str()=="s")
        ));
        assert!(
            matches!((first.meanings.as_slice(),second.meanings.as_slice()),([ir::Type::Parameter(a)],[ir::Type::Parameter(b)]) if a!=b)
        );
    }

    #[test]
    fn checked_alias_images_preserve_the_existing_formal_and_creator_layout() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let (_executable, machine, values, shapes) =
            stored_checked_callback_fixture(ALIAS_SCOPE_SOURCE, declarations);
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "origin")
            .unwrap();
        let own = &tables.definitions[definition].parameters;
        let (
            Value::Function(alias),
            Value::Function(vector),
            Value::Function(first),
            Value::Function(second),
        ) = (&values[0], &values[1], &values[2], &values[3])
        else {
            panic!("checked stored source callbacks")
        };
        let position = program.bodies[alias.body]
            .hidden
            .iter()
            .position(|id| own.contains(id))
            .expect("original hidden own formal");
        let formal = program.bodies[alias.body].hidden[position];
        assert!(
            matches!(alias.meanings[position],ir::Type::Parameter(image) if image!=formal)
        );
        assert_eq!(alias.body, vector.body);
        assert!(
            matches!(&vector.meanings[position],ir::Type::Meaning {arguments,..} if matches!(arguments.as_slice(),[ir::Type::Parameter(_)]))
        );
        assert_eq!(first.body, second.body);
        assert!(!Rc::ptr_eq(first, second));
        for closure in [alias, vector, first, second] {
            let shape = shapes[closure.body].as_ref().unwrap();
            assert_eq!(
                closure.meanings.len(),
                program.bodies[closure.body].hidden.len()
                    + shape.parameters.len()
            );
        }
        let prelude = Prelude::new(&tables);
        assert!(
            matches!(&first.meanings[1],ir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer&&arguments.is_empty())
        );
        assert!(
            matches!(&second.meanings[1],ir::Type::Meaning {index,arguments} if Some(*index)==prelude.string&&arguments.is_empty())
        );
    }

    /// A scalar place of a receiver fixture's `wrapper` callable.
    #[derive(Clone, Copy)]
    enum Scalar {
        Int,
        Bool,
    }

    /// The traced receiver fixture after activation from its `Run` entry.
    struct ReceiverTrace<'a> {
        trace: Trace<'a>,
        program: &'a crate::mir::Program,
        machine: &'a Machine,
        wrapper: usize,
    }
    impl<'a> ReceiverTrace<'a> {
        /// `member:Receiver` for each entered context of a selected adapter.
        fn entered_rows(&self) -> Vec<alloc::string::String> {
            let tables = self.program.tables.borrow();
            let mut rows = Vec::new();
            for context in &self.trace.contexts {
                let Some(adapter) = self.program.receiver_adapters.iter()
                    .find(|adapter| adapter.body == context.body) else {continue};
                if context.entered_by.is_none() {continue;}
                let member = &tables.dispatch[adapter.member];
                let receiver = match &member.rows[adapter.row].receiver {
                    ir::Type::Meaning {index, ..} => tables.meanings[*index].label.clone(),
                    ir::Type::Tuple(_) => "Tuple".into(),
                    ir::Type::Array {..} => "Array".into(),
                    _ => "-".into(),
                };
                let row = alloc::format!("{}:{receiver}", member.label);
                if !rows.contains(&row) {rows.push(row);}
            }
            rows.sort();
            rows
        }
        /// The argument sources of each entered context of `member`'s adapters.
        fn entered_arguments(&self, member: &str) -> Vec<&[Option<ArgumentSource<'a>>]> {
            let tables = self.program.tables.borrow();
            self.trace.contexts.iter().filter(|context| context.entered_by.is_some()
                && self.program.receiver_adapters.iter().any(|adapter| adapter.body == context.body
                    && tables.dispatch[adapter.member].label == member))
                .map(|context| context.arguments.as_slice()).collect()
        }
        fn entered(&self, body: usize) -> bool {
            self.trace.contexts.iter().any(|context| context.body == body && context.entered_by.is_some())
        }
        /// The body of the function in field 0 of the stored global record `label`.
        fn stored_field_callback(&self, label: &str) -> usize {
            let index = self.program.tables.borrow().definitions.iter()
                .position(|definition| definition.label == label).unwrap();
            let (_, Value::Record(record)) = self.machine.globals().find(|(global, _)| *global == index).unwrap()
                else {panic!("stored record")};
            let Value::Function(closure) = &record.fields[0] else {panic!("stored field callback")};
            closure.body
        }
        /// The closure body `wrapper` creates at its `index`th creation.
        fn wrapper_closure(&self, index: usize) -> usize {
            self.program.bodies[self.wrapper].blocks.iter().flat_map(|block| &block.statements)
                .filter_map(|statement| match statement {
                    crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {body, ..}) => Some(*body),
                    _ => None,
                }).nth(index).expect("the original callback closure")
        }
    }

    /// Run `wrapper input` on the ordinary VM, replying `Int 1` to each host
    /// request, and check its result. Then trace the stored `wrapper` from its
    /// `Run` entry: every call of an entered context must be complete, the
    /// graph leaves the machine's fuel and globals unchanged, and the exact,
    /// zero and one-less quotas hold.
    fn receiver_trace(
        module: Option<&str>,
        defs: &str,
        input: i64,
        places: (Scalar, Scalar),
        requests: usize,
        result: impl Fn(&Value, &Prelude) -> bool,
        check: impl for<'a> FnOnce(&mut ReceiverTrace<'a>),
    ) {
        let declarations = || {
            let mut declarations = crate::decl::Declarations::new();
            if let Some(module) = module {
                declarations.module("methods", module).unwrap();
            }
            declarations
        };
        let module_ast = crate::parse::parse(crate::lex::lex(&alloc::format!("{defs}wrapper"))).unwrap();
        let unit = crate::check::check(&module_ast, &declarations(), &[], crate::check::Options::default()).unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        let prelude = Prelude::new(&executed.tables.borrow());
        let value = match places.0 {Scalar::Int => Value::Int(input), Scalar::Bool => prelude.bool(input != 0)};
        let mut outcome = control.run_with_input(&executed, value).unwrap();
        let mut asked = 0;
        while let Outcome::Request(_) = outcome {
            asked += 1;
            outcome = control.reply(&executed, crate::embed::Reply::Value(Ok(Value::Int(1))));
        }
        assert_eq!(asked, requests, "original host requests");
        let Outcome::Done(Ok(done)) = outcome else {panic!("original result")};
        assert!(result(&done, &prelude), "original result {done:?}");

        let (machine, values, shapes) = stored_callback_fixture(&alloc::format!("{defs}(wrapper, 7, \"s\")"), declarations());
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let scalar = |place| ir::Type::Meaning {
            index: match place {Scalar::Int => prelude.integer, Scalar::Bool => prelude.bool}.unwrap(),
            arguments: Vec::new(),
        };
        let expected = ir::Type::Function {parameter: Box::new(scalar(places.0)), result: Box::new(scalar(places.1))};
        let mut roots = InputRoots::collect(&values[0], &expected, &tables, &prelude,
            Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        drop(tables);
        roots.closure_parts(program, &shapes, &prelude, Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let Value::Function(wrapper) = &values[0] else {unreachable!()};
        let references = crate::vm::admission::program_references(program, &shapes, &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut trace = roots.calls(program, &shapes, &references, &machine, Rc::clone(&meter)).unwrap();
        let charged = meter.charges();
        let activation = Rc::new(RunMeter::new(RunLimits::default()));
        let root = trace.contexts.iter().position(|context| context.body == wrapper.body).unwrap();
        trace.enter(root, EnteredBy::Run, &activation).unwrap();
        loop {
            let mut progress = trace.enter_guard_targets(&activation).unwrap();
            for call in 0..trace.calls.len() {
                progress |= trace.enter_call_targets(call, &activation).unwrap();
            }
            if !progress {break;}
        }
        for call in &trace.calls {
            if trace.contexts[call.context].entered_by.is_some() {
                assert!(call.complete, "entered call {:?} stays incomplete", call.site);
            }
        }
        let calls = trace.calls.len();
        check(&mut ReceiverTrace {trace, program, machine: &machine, wrapper: wrapper.body});
        check_graph_quotas(&roots, program, &shapes, &references, &machine, charged, calls);
        assert_eq!(machine.charged(), fuel);
    }

    const RECEIVER_ORD: &str = "type P: Ord { value: Integer }\nimpl P: Ord { cmp = self other => if self.value < other.value { Less } else { Greater } }\ntype Q: Ord { value: Integer }\nimpl Q: Ord { cmp = other self => if self.value < other.value { Less } else { Greater } }\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\nlt: Ordering -> Integer = o => if o == Less { 1 } else { 0 }\n";
    const RECEIVER_SHAPE: &str = "pub type Shape where self.op: Integer -> Integer\npub type M: Shape { pub n: Integer }\npub type N: Shape { pub n: Integer }\nimpl M: Shape { op: Integer -> (self: Self) -> Integer }\nimpl N: Shape { op: Integer -> (self: Self) -> Integer }";
    const RECEIVER_OPM: &str = "type M { n: Integer }\nimpl M { op = self delta => self.n + delta }\n";
    const RECEIVER_OPL: &str = "type M { n: Integer }\nimpl M { op = delta self => self.n + delta }\n";

    fn constructed(sources: &[Option<ArgumentSource<'_>>], index: usize) -> bool {
        matches!(sources.get(index), Some(Some(ArgumentSource::Sources(sources)))
            if !sources.is_empty() && sources.iter().all(|source| matches!(source,
                ValueSource::Aggregate {kind: AggregateKind::Record, ..})))
    }
    fn opened_records<'v>(sources: &[Option<ArgumentSource<'v>>], index: usize) -> Vec<&'v crate::value::Record> {
        let Some(Some(ArgumentSource::Sources(sources))) = sources.get(index) else {return Vec::new()};
        sources.iter().map(|source| match source {
            ValueSource::Value(Value::Record(record)) => &**record,
            _ => panic!("an opened record operand, never its package"),
        }).collect()
    }

    #[test]
    fn comparison_constructed_receivers_enter_the_rotated_row() {
        receiver_trace(None, &alloc::format!("{RECEIVER_ORD}wrapper: Integer -> Integer = k => lt (compare (Q 1) (Q 2))\n"),
            1, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(1), |traced| {
                assert_eq!(traced.entered_rows(), ["cmp:Q"]);
                let entered = traced.entered_arguments("cmp");
                assert_eq!(entered.len(), 1);
                assert!(constructed(entered[0], 0) && constructed(entered[0], 1),
                    "both constructed operands reach the self-last row");
            });
    }

    #[test]
    fn comparison_choice_keeps_each_paired_argument_source() {
        for flag in [1, 0] {
            receiver_trace(None, &alloc::format!("{RECEIVER_ORD}a = Q 1\nb = Q 2\nc = Q 0\nwrapper: Bool -> Integer = flag => {{ r = if flag {{ b }} else {{ c }}\nlt (compare a r) }}\n"),
                flag, (Scalar::Bool, Scalar::Int), 0, |value, _| *value == Value::Int(flag), |traced| {
                    assert_eq!(traced.entered_rows(), ["cmp:Q"]);
                    let entered = traced.entered_arguments("cmp");
                    assert_eq!(entered.len(), 1);
                    let fields = |records: Vec<&crate::value::Record>| {
                        let mut fields = records.iter().map(|record| match record.fields.as_slice() {
                            [Value::Int(n)] => *n, _ => unreachable!()}).collect::<Vec<_>>();
                        fields.sort_unstable();
                        fields
                    };
                    assert_eq!(fields(opened_records(entered[0], 0)), [1]);
                    assert_eq!(fields(opened_records(entered[0], 1)), [0, 2],
                        "each chosen paired operand stays a source of the one row");
                });
        }
    }

    #[test]
    fn comparison_correlation_keeps_packed_payload_pairs() {
        // Written eq over scalar fields: each opened payload, not its package,
        // reaches `other.n`.
        receiver_trace(None, "type M: Eq { n: Integer }\nimpl M: Eq { eq = self other => self.n == other.n }\neqp: Eq -> Eq -> Bool = a b => a == b\nleft: Eq = M 1\nright: Eq = M 2\nwrapper: Integer -> Bool = k => eqp left right\n",
            1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(false), |traced| {
                assert_eq!(traced.entered_rows(), ["eq:M"]);
                let entered = traced.entered_arguments("eq");
                assert_eq!(entered.len(), 1);
                let numbers = |index| opened_records(entered[0], index).iter().map(|record|
                    record.fields[0].clone()).collect::<Vec<_>>();
                assert_eq!(numbers(0), [Value::Int(1)]);
                assert_eq!(numbers(1), [Value::Int(2)]);
            });
        // A function field of the paired payload is reached through the pair.
        receiver_trace(None, "type M: Eq { f: Integer -> Integer }\nimpl M: Eq { eq = self other => (self.f 1) == (other.f 1) }\nleft: Eq = M (x => x)\nwrapper: Integer -> Bool = k => left == left\n",
            1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(true), |traced| {
                assert_eq!(traced.entered_rows(), ["eq:M"]);
                let entered = traced.entered_arguments("eq");
                assert_eq!(entered.len(), 1);
                assert_eq!(opened_records(entered[0], 0).len(), 1);
                assert_eq!(opened_records(entered[0], 1).len(), 1);
                let identity = traced.trace.contexts.iter().any(|context| context.entered_by.is_some()
                    && context.origin.is_some() && traced.program.bodies[context.body].arity == 1
                    && !traced.program.receiver_adapters.iter().any(|adapter| adapter.body == context.body));
                assert!(identity, "the payload's callback is entered from the written row");
            });
    }

    #[test]
    fn packed_comparison_tag_mismatch_does_not_enter_the_row() {
        receiver_trace(None, "type M: Eq { f: Integer -> Integer }\nimpl M: Eq { eq = self other => (self.f 1) == (other.f 1) }\ntype N: Eq { g: Integer -> Integer }\nimpl N: Eq { eq = self other => (self.g 2) == (other.g 2) }\neqp: Eq -> Eq -> Bool = a b => a == b\nleft: Eq = M (x => x)\nright: Eq = N (x => x)\nwrapper: Integer -> Bool = k => eqp left right\n",
            1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(false), |traced| {
                assert!(traced.entered_rows().is_empty(), "the receiver's row is never entered");
                let eqp = traced_body(traced.program, "eqp");
                let applied = traced.trace.calls.iter().find(|call| call.site.0 == eqp && matches!(
                    traced.program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Value(_), ..})).unwrap();
                assert!(applied.complete && applied.targets.is_empty() && applied.results.is_empty(),
                    "an intrinsic tag mismatch answers false without a row");
            });
    }

    #[test]
    fn dispatch_opens_a_pack_constructed_at_the_call() {
        receiver_trace(Some(RECEIVER_SHAPE), "use methods\ncall: methods.Shape -> Integer = s => s.op 13\nwrapper: Bool -> Integer = flag => call (methods.M 7)\n",
            1, (Scalar::Bool, Scalar::Int), 1, |value, _| *value == Value::Int(1), |traced| {
                assert_eq!(traced.entered_rows(), ["op:M"]);
                let entered = traced.entered_arguments("op");
                assert_eq!(entered.len(), 1);
                assert!(entered[0].iter().any(|argument| matches!(argument, Some(ArgumentSource::Sources(sources))
                    if matches!(sources.as_slice(), [ValueSource::Aggregate {kind: AggregateKind::Record, ..}]))),
                    "the adapter receives the pack's constructed payload");
            });
        // A primitive payload selects by the pack's source type alone.
        receiver_trace(None, "sh: Show -> String = x => x.show\nwrapper: Integer -> Integer = k => { s = sh k\n7 }\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
                assert_eq!(traced.entered_rows(), ["show:Integer"]);
                let entered = traced.entered_arguments("show");
                assert!(!matches!(entered[0].first(), Some(Some(ArgumentSource::Sources(sources))) if !sources.is_empty()),
                    "the opened scalar payload, which has no source, replaces its package");
            });
    }

    impl ReceiverTrace<'_> {
        /// Entered calls to the native or host declaration `label`, each
        /// with its completeness.
        fn entered_operations(&self, label: &str) -> Vec<bool> {
            let tables = self.program.tables.borrow();
            self.trace.calls.iter().filter(|call| self.trace.contexts[call.context].entered_by.is_some()
                && matches!(self.program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index) | crate::mir::Callee::Host(index), ..}
                        if tables.declarations[index].label == label))
                .map(|call| call.complete).collect()
        }
    }

    const NATIVE_HOST: &str = "pub echo: Integer -> Integer";

    #[test]
    fn arithmetic_over_call_result_completes() {
        receiver_trace(None, "inc: Integer -> Integer = x => x + 1\nwrapper: Integer -> Integer = k => (inc k) + 1\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
                assert_eq!(traced.entered_operations("add"), [true, true],
                    "the outer add reads the body's complete native return");
            });
    }

    #[test]
    fn host_result_arithmetic_feeds_next_host_call() {
        receiver_trace(Some(NATIVE_HOST), "use methods\nwrapper: Integer -> Integer = k => methods.echo ((methods.echo k) + 2)\n",
            5, (Scalar::Int, Scalar::Int), 2, |value, _| *value == Value::Int(1), |traced| {
                assert_eq!(traced.entered_operations("echo"), [true, true]);
                assert_eq!(traced.entered_operations("add"), [true],
                    "the add reads the complete host reply and feeds the next request");
            });
    }

    #[test]
    fn sum_over_map_output_completes() {
        receiver_trace(None, &alloc::format!("{RECEIVER_OPM}call = r d => r.op d\nms = [M 1, M 2]\nwrapper: Integer -> Integer = k => ms | map (r => call r k) | sum\n"),
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(13), |traced| {
                assert_eq!(traced.entered_operations("sum"), [true],
                    "sum reads each mapped element's complete callback return");
                assert_eq!(traced.entered_rows(), ["op:M"]);
            });
    }

    #[test]
    fn native_eq_of_callback_results_completes() {
        receiver_trace(None, "type M: Eq { f: Integer -> Integer }\nimpl M: Eq { eq = self other => (self.f 1) == (other.f 1) }\nleft = M (x => x)\nright = M (x => x + 1)\nwrapper: Integer -> Bool = k => left == right\n",
            1, (Scalar::Int, Scalar::Bool), 0, |value, prelude| *value == prelude.bool(false), |traced| {
                let natives = traced.entered_operations("eq");
                assert!(!natives.is_empty() && natives.iter().all(|complete| *complete),
                    "native eq over both field callback returns is complete");
            });
    }

    #[test]
    fn dispatch_field_row_projects_the_actual_receiver_field() {
        receiver_trace(None, "type R { n: Integer }\nget = r => r.n\nwrapper: Integer -> Integer = k => get (R 4)\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(4), |traced| {
                assert!(traced.entered_rows().is_empty());
                let get = traced_body(traced.program, "get");
                let field = traced.trace.calls.iter().find(|call| call.site.0 == get).unwrap();
                assert!(field.complete && field.targets.is_empty() && field.results.is_empty(),
                    "a scalar field is the call's value itself");
            });
        receiver_trace(None, "type F { op: Integer -> Integer }\ncall = x d => x.op d\nwrapper: Integer -> Integer = k => call (F (x => x)) k\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(5), |traced| {
                let callback = traced.wrapper_closure(0);
                let call = traced_body(traced.program, "call");
                let field = traced.trace.calls.iter().find(|call_| call_.site.0 == call && matches!(
                    traced.program.bodies[call_.site.0].blocks[call_.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Dispatch {..}, ..})).unwrap();
                assert!(matches!(field.results.as_slice(), [CallResult::View(_)]),
                    "the function field is the receiver-only call's value");
                assert!(traced.trace.contexts.iter().any(|context| context.body == callback
                    && matches!(context.entered_by, Some(EnteredBy::Call(_)))),
                    "the actual field callback is entered");
            });
    }

    #[test]
    fn dispatch_mixed_field_and_written_rows_keep_each_selected_row() {
        for flag in [1, 0] {
            receiver_trace(None, &alloc::format!("type F {{ op: Integer -> Integer }}\n{RECEIVER_OPL}call = x d => x.op d\nf = F (x => x)\nm = M 4\nwrapper: Bool -> Integer = flag => if flag {{ call f 1 }} else {{ call m 2 }}\n"),
                flag, (Scalar::Bool, Scalar::Int), 0, |value, _| *value == Value::Int(if flag == 1 {1} else {6}), |traced| {
                    assert_eq!(traced.entered_rows(), ["op:M"], "the written row enters only its own receiver");
                    let entered = traced.entered_arguments("op");
                    assert_eq!(entered.len(), 1);
                    assert!(matches!(opened_records(entered[0], 0).as_slice(), [record] if record.fields[0] == Value::Int(4)));
                    let callback = traced.stored_field_callback("f");
                    assert!(traced.entered(callback), "the field row enters the stored field callback");
                });
        }
    }

    #[test]
    fn dispatch_scalar_receiver_selects_by_concrete_context_meaning() {
        for (defs, input, places, expected) in [
            ("same = a b => a == b\nwrapper: Integer -> Bool = k => same 4 k\n", 4, (Scalar::Int, Scalar::Bool), None),
            ("same = a b => a == b\nwrapper: Integer -> Bool = k => same k 3\n", 3, (Scalar::Int, Scalar::Bool), None),
            ("sh = x => x.show\nwrapper: Integer -> Integer = n => { s = sh n\n7 }\n", 5, (Scalar::Int, Scalar::Int), Some(7)),
        ] {
            receiver_trace(None, defs, input, places, 0, |value, prelude| match expected {
                Some(n) => *value == Value::Int(n),
                None => *value == prelude.bool(true),
            }, |traced| {
                let rows = traced.entered_rows();
                assert!(rows == ["eq:Integer"] || rows == ["show:Integer"], "{rows:?}");
            });
        }
    }

    #[test]
    fn meaning_witness_dispatch_selects_the_context_literal_row() {
        receiver_trace(None, &alloc::format!("{RECEIVER_OPM}call = r => r.op 1\nwrapper: Integer -> Integer = k => call (M 4)\n"),
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(5), |traced| {
                assert_eq!(traced.entered_rows(), ["op:M"]);
            });
        receiver_trace(None, "lit = x => x + 1\nwrapper: Integer -> Integer = k => lit k\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(6), |traced| {
                assert_eq!(traced.entered_rows(), ["add:Integer"]);
                let lit = traced_body(traced.program, "lit");
                let literal = traced.trace.calls.iter().find(|call| call.site.0 == lit && matches!(
                    traced.program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {callee: crate::mir::Callee::Dispatch {witness: crate::mir::Witness::Meaning(_), ..}, ..}))
                    .expect("generic literal");
                assert!(literal.complete && literal.targets.is_empty());
            });
    }

    #[test]
    fn dispatch_tuple_receiver_selects_the_derived_row() {
        for (argument, row, kind) in [("(k, 1)", "show:Tuple", AggregateKind::Tuple), ("[k, 1]", "show:Array", AggregateKind::Array)] {
            receiver_trace(None, &alloc::format!("sh = x => x.show\nwrapper: Integer -> Integer = k => {{ s = sh {argument}\n7 }}\n"),
                5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(7), |traced| {
                    assert_eq!(traced.entered_rows(), [row]);
                    let entered = traced.entered_arguments("show");
                    assert!(matches!(entered[0].first(), Some(Some(ArgumentSource::Sources(sources)))
                        if matches!(sources.as_slice(), [ValueSource::Aggregate {kind: actual, ..}] if *actual == kind)));
                });
        }
    }

    #[test]
    fn constructed_receiver_with_input_scalar_field_completes() {
        for defs in [
            alloc::format!("{RECEIVER_OPM}call = r d => r.op d\nwrapper: Integer -> Integer = k => call (M k) k\n"),
            alloc::format!("{RECEIVER_OPM}mk = k => M k\ncall = r => r.op 1\nwrapper: Integer -> Integer = k => call (mk k)\n"),
        ] {
            let expected = if defs.contains("mk") {6} else {10};
            receiver_trace(None, &defs, 5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(expected), |traced| {
                assert_eq!(traced.entered_rows(), ["op:M"]);
                let entered = traced.entered_arguments("op");
                assert!(constructed(entered[0], 0), "the receiver built over the root input");
            });
        }
    }

    /// Run `wrapper input` on the ordinary VM, answering every host request
    /// with `reply`, then trace the stored `wrapper` from its `Run` entry as
    /// `receiver_trace` does, without requiring completeness. Returns the
    /// VM's request count and outcome, and the graph's refusal or its
    /// incomplete entered calls, each named by its native or host label,
    /// else by its callee kind.
    fn receiver_graph(
        module: Option<&str>,
        defs: &str,
        input: i64,
        places: (Scalar, Scalar),
        reply: &Value,
    ) -> (
        usize,
        Outcome<Result<Value, crate::vm::Fault>>,
        Result<Vec<alloc::string::String>, RunError>,
    ) {
        let declarations = || {
            let mut declarations = crate::decl::Declarations::new();
            if let Some(module) = module {
                declarations.module("methods", module).unwrap();
            }
            declarations
        };
        let module_ast = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{defs}wrapper"
        )))
        .unwrap();
        let unit = crate::check::check(
            &module_ast,
            &declarations(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let executed = crate::compile::compile(&unit);
        let mut control = Machine::new(None);
        let prelude = Prelude::new(&executed.tables.borrow());
        let value = match places.0 {
            Scalar::Int => Value::Int(input),
            Scalar::Bool => prelude.bool(input != 0),
        };
        let mut outcome = control.run_with_input(&executed, value).unwrap();
        let mut asked = 0;
        while let Outcome::Request(_) = outcome {
            asked += 1;
            outcome = control.reply(
                &executed,
                crate::embed::Reply::Value(Ok(reply.clone())),
            );
        }
        let (machine, values, shapes) = stored_callback_fixture(
            &alloc::format!("{defs}(wrapper, 7, \"s\")"),
            declarations(),
        );
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let scalar = |place| ir::Type::Meaning {
            index: match place {
                Scalar::Int => prelude.integer,
                Scalar::Bool => prelude.bool,
            }
            .unwrap(),
            arguments: Vec::new(),
        };
        let expected = ir::Type::Function {
            parameter: Box::new(scalar(places.0)),
            result: Box::new(scalar(places.1)),
        };
        let mut roots = InputRoots::collect(
            &values[0],
            &expected,
            &tables,
            &prelude,
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        drop(tables);
        roots
            .closure_parts(
                program,
                &shapes,
                &prelude,
                Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        let references = crate::vm::admission::program_references(
            program,
            &shapes,
            &[wrapper.body],
            Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        roots.callables.truncate(1);
        let fuel = machine.charged();
        let traced = (|| {
            let mut trace = roots.calls(
                program,
                &shapes,
                &references,
                &machine,
                Rc::new(RunMeter::new(RunLimits::default())),
            )?;
            let activation = Rc::new(RunMeter::new(RunLimits::default()));
            let root = trace
                .contexts
                .iter()
                .position(|context| context.body == wrapper.body)
                .unwrap();
            trace.enter(root, EnteredBy::Run, &activation)?;
            loop {
                let mut progress = trace.enter_guard_targets(&activation)?;
                for call in 0..trace.calls.len() {
                    progress |= trace.enter_call_targets(call, &activation)?;
                }
                if !progress {
                    break;
                }
            }
            let tables = program.tables.borrow();
            Ok(trace
                .calls
                .iter()
                .filter(|call| {
                    trace.contexts[call.context].entered_by.is_some()
                        && !call.complete
                })
                .map(|call| {
                    match &program.bodies[call.site.0].blocks[call.site.1]
                        .terminator
                    {
                        crate::mir::Terminator::Call {
                            callee:
                                crate::mir::Callee::Native(index)
                                | crate::mir::Callee::Host(index),
                            ..
                        } => tables.declarations[*index].label.clone(),
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Derived { kind, .. },
                            ..
                        } => alloc::format!("derived {kind:?}"),
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Dispatch { .. },
                            ..
                        } => "dispatch".into(),
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Value(_),
                            ..
                        } => "value".into(),
                        _ => "body".into(),
                    }
                })
                .collect())
        })();
        assert_eq!(machine.charged(), fuel);
        (asked, outcome, traced)
    }

    const ECHO_HOST: &str = "pub echo: Integer -> Integer";

    #[test]
    fn member_walks_into_written_rows_stay_incomplete() {
        // Each walk reaches a written row whose body asks the host: the VM
        // runs it (one request), so the graph, which does not enter it, must
        // leave the walking call incomplete rather than certify it.
        let k_eq = "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => (methods.echo self.n) == other.n }\n";
        let k_show = "type K: Show { n: Integer }\nimpl K: Show { show = self => { x = methods.echo 1\n\"k\" } }\ntype W: Show { inner: K }\n";
        let int = (Scalar::Int, Scalar::Int);
        let bool = (Scalar::Int, Scalar::Bool);
        for (defs, places, walk) in [
            ("type C: Len { n: Integer }\nimpl C: Len { len: Self -> Natural = self => { x = methods.echo 1\n2 } }\nwrapper: Integer -> Integer = k => len (C k)\n".into(), int, "len"),
            (alloc::format!("{k_show}wrapper: Integer -> Integer = k => {{ s = show (W (K k))\n1 }}\n"), int, "show"),
            (alloc::format!("{k_show}sh = x => x.show\nwrapper: Integer -> Integer = k => {{ s = sh (W (K k))\n1 }}\n"), int, "derived Show"),
            (alloc::format!("{k_eq}type W: Eq {{ inner: K }}\nwrapper: Integer -> Bool = k => (W (K k)) == (W (K 1))\n"), bool, "derived Eq"),
            (alloc::format!("{k_eq}type W: Eq {{ inner: K }}\nsame = a b => a == b\nwrapper: Integer -> Bool = k => same (W (K k)) (W (K 1))\n"), bool, "derived Eq"),
            ("type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (methods.echo self.n) < other.n { Less } else { Greater } }\ntype W: Ord { inner: K }\nwrapper: Integer -> Bool = k => (W (K k)) < (W (K 1))\n".into(), bool, "derived Cmp"),
            ("type V: Add & Zero { n: Integer }\nimpl V: Add { add = self other => V ((methods.echo self.n) + other.n) }\nimpl V: Zero { zero = V 0 }\nwrapper: Integer -> Integer = k => { xs: Vec<V> = [V k, V 1]\n(xs | sum).n }\n".into(), int, "sum"),
            (alloc::format!("{k_eq}wrapper: Integer -> Integer = k => {{ xs: Vec<K> = [K k, K 1]\nc = xs | count\n1 }}\n"), int, "count"),
        ] {
            let defs = alloc::format!("use methods\n{defs}");
            let (asked, outcome, traced) = receiver_graph(Some(ECHO_HOST), &defs, 5, places, &Value::Int(1));
            assert_eq!(asked, 1, "{defs}: the VM runs the written row");
            assert!(matches!(outcome, Outcome::Done(Ok(_))), "{defs}: {outcome:?}");
            let incomplete = traced.unwrap();
            assert!(incomplete.iter().any(|call| call == walk), "{defs}: {incomplete:?}");
        }
        // Negative controls: walks that meet no written row stay complete.
        for (defs, places) in [
            ("type W: Eq { n: Integer }\nwrapper: Integer -> Bool = k => (W k) == (W 1)\n", bool),
            ("wrapper: Integer -> Integer = k => { xs: Vec<Integer> = [k]\nlen xs }\n", int),
            ("type P: Show { n: Integer }\nwrapper: Integer -> Integer = k => { s = show (P k)\n1 }\n", int),
        ] {
            let (asked, outcome, traced) = receiver_graph(None, defs, 5, places, &Value::Int(1));
            assert_eq!(asked, 0);
            assert!(matches!(outcome, Outcome::Done(Ok(_))), "{defs}: {outcome:?}");
            assert_eq!(traced.unwrap(), Vec::<alloc::string::String>::new(), "{defs}");
        }
    }

    #[test]
    fn fold_scalar_accumulator_completes() {
        for (step, expected) in [("acc + x", 8), ("x + acc", 8), ("x + 1", 3)] {
            receiver_trace(None, &alloc::format!("wrapper: Integer -> Integer = k => [1, 2] | fold k (acc x => {step})\n"),
                5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(expected), |traced| {
                    assert_eq!(traced.entered_operations("fold"), [true]);
                    assert!(traced.entered_operations("add").iter().all(|complete| *complete),
                        "the step reads a scalar accumulator without a source");
                });
        }
    }

    #[test]
    fn fold_identity_callable_accumulator_completes() {
        // `acc item => acc` returns the threaded accumulator: the Fold result
        // is its least fixpoint, the initial callback, never unknown.
        receiver_trace(None, "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => acc\nwrapper: Integer -> Integer = k => { f = [1, 2] | fold (x => x + k) step\nf 1 }\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(6), |traced| {
                assert_eq!(traced.entered_operations("fold"), [true]);
                let initial = traced.wrapper_closure(0);
                assert!(traced.trace.contexts.iter().any(|context| context.body == initial
                    && matches!(context.entered_by, Some(EnteredBy::Call(_)))),
                    "the applied Fold result enters the initial callback");
            });
        // A step that returns either the accumulator or a new closure: both
        // reach the application.
        receiver_trace(None, "step: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => if item > 1 { acc } else { x => x + item }\nwrapper: Integer -> Integer = k => { f = [1, 2] | fold (x => x + k) step\nf 1 }\n",
            5, (Scalar::Int, Scalar::Int), 0, |value, _| *value == Value::Int(2), |traced| {
                let step = traced_body(traced.program, "step");
                let returned = created_closure(traced.program, step);
                assert!(traced.trace.contexts.iter().any(|context| context.body == returned
                    && matches!(context.entered_by, Some(EnteredBy::Call(_)))),
                    "the step's own closure is entered by the application");
            });
    }

    #[test]
    fn projected_scalar_of_host_result_completes() {
        let reply = Value::Tuple(Rc::new(vec![Value::Int(2), Value::Int(3)]));
        let (asked, outcome, traced) = receiver_graph(Some("pub pair: Integer -> Integer * Integer"),
            "use methods\nwrapper: Integer -> Integer = k => methods.pair k | { (a, b) => a + b }\n",
            5, (Scalar::Int, Scalar::Int), &reply);
        assert_eq!(asked, 1);
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(5))));
        assert_eq!(
            traced.unwrap(),
            Vec::<alloc::string::String>::new(),
            "each scalar part of the complete host reply needs no source"
        );
    }

    #[test]
    fn host_declared_receiverless_row_is_incomplete_not_refused() {
        // A generic literal at a host meaning selects the host's declared
        // `literal` row by its witness alone; the VM hands it to the host.
        let (asked, _, traced) = receiver_graph(
            Some("pub type H: Add & Literal { pub n: Integer }\nimpl H: Add { add: Self -> (self: Self) -> Self }\nimpl H: Literal { literal: Form -> Self }"),
            "use methods\nlit: Add a, Literal a => a -> a = x => x + 1\nwrapper: Integer -> Integer = k => { h = lit (methods.H k)\n1 }\n",
            5, (Scalar::Int, Scalar::Int), &Value::Int(1));
        assert_eq!(asked, 1, "the VM asks the host for the literal");
        let incomplete =
            traced.expect("an unmodeled host row is incomplete, not a refusal");
        assert!(
            incomplete.iter().any(|call| call == "dispatch"),
            "{incomplete:?}"
        );
    }

    #[test]
    fn walked_comparison_written_criterion_matches_installed_natives() {
        // `walked_comparison` counts a declared row as written outside the
        // prelude; the VM counts it written when no native implements it.
        // Both agree when every prelude row is a checked native and no host
        // row is.
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("methods", "pub type H: Ord { pub n: Integer }\nimpl H: Ord { cmp: Self -> (self: Self) -> Ordering }").unwrap();
        let module = crate::parse::parse(crate::lex::lex("use methods\ntype K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\nh: methods.H -> methods.H -> Ordering = a b => compare a b\n(compare 1 2, compare (K 1) (K 2), h)")).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let program = crate::compile::compile(&unit);
        let program = &program;
        // Dispatch rows are lowered as the run reaches their member.
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(program), Outcome::Done(Ok(_))));
        let tables = program.tables.borrow();
        let mut seen = (false, false);
        for member in tables
            .dispatch
            .iter()
            .filter(|member| member.label == "cmp")
        {
            for row in &member.rows {
                let ir::Implementation::Declared(declaration) = row.target
                else {
                    continue;
                };
                let prelude = Some(tables.declarations[declaration].namespace)
                    == tables.prelude_namespace;
                let native = crate::vm::admission::native_callback(
                    program,
                    declaration,
                    Rc::new(RunMeter::new(RunLimits::default())),
                )
                .is_ok();
                assert_eq!(
                    prelude, native,
                    "{}",
                    tables.declarations[declaration].label
                );
                if prelude {
                    seen.0 = true
                } else {
                    seen.1 = true
                }
            }
        }
        assert_eq!(
            seen,
            (true, true),
            "both a prelude and a host cmp row are checked"
        );
    }

    #[test]
    fn unmodeled_graph_residuals_stay_incomplete() {
        let k = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\n";
        let sorted = |key: &str, extra: &str| {
            alloc::format!("{k}{extra}key = {key}\nwrapper: Integer -> Integer = v => {{ xs: Vec<Integer> = [v, 1]\nxs | sort --by key | sum }}\n")
        };
        for (module, defs, residual) in [
            // A written row under sequence elements, array elements, a
            // multi-constructor field, a recursive position, or a host row.
            (None, sorted("x => { items: Vec<K> = [K x]\nW items }", "type W: Ord { items: Vec<K> }\n"), "sort"),
            (None, sorted("x => W [K x]", "type W: Ord { items: [K; 1] }\n"), "sort"),
            (None, sorted("x => A (K x)", "type W: Ord { A(k: K), B(k: K) }\n"), "sort"),
            (None, sorted("x => Cons (K x) Nil", "type L: Ord { Nil, Cons(k: K, rest: L) }\n"), "sort"),
            // A `Self.x` written row selected by its witness alone.
            (None, "type U: Add & Literal { n: Integer }\nimpl U: Add { add = self other => U (self.n + other.n) }\nimpl U: Literal { literal = f => U 1 }\nlit: Add a, Literal a => a -> a = x => x + 1\nwrapper: Integer -> Integer = k => (lit (U k)).n\n".into(), "dispatch"),
            // A scalar projected under a switch on a non-primitive result:
            // the switch needs the scrutinee's constructor sources.
            (None, "wrapper: Integer -> Integer = k => { xs: Vec<Integer> = [k, 2]\nxs | first | { Just x => x + 1, Nothing => 0 } }\n".into(), "add"),
            // Elements of a native's non-primitive result.
            (None, "wrapper: Integer -> Integer = k => { xs: Vec<Integer> = [k, 2]\nxs | enumerate | map ((i, x) => x + 1) | sum }\n".into(), "map"),
        ] {
            let (asked, outcome, traced) = receiver_graph(module, &defs, 5, (Scalar::Int, Scalar::Int), &Value::Int(1));
            assert_eq!(asked, 0);
            assert!(matches!(outcome, Outcome::Done(Ok(_))), "{defs}: {outcome:?}");
            let incomplete = traced.expect("a residual is incomplete, never a refusal");
            assert!(incomplete.iter().any(|call| call == residual), "{defs}: {incomplete:?}");
        }
        // A host-declared comparison row: the VM hands it to the host.
        let (asked, _, traced) = receiver_graph(Some("pub type H: Ord { pub n: Integer }\nimpl H: Ord { cmp: Self -> (self: Self) -> Ordering }"),
            &alloc::format!("use methods\n{}", sorted("x => methods.H x", "")), 5, (Scalar::Int, Scalar::Int), &Value::Int(1));
        assert_eq!(asked, 1);
        assert!(traced.unwrap().iter().any(|call| call == "sort"));
    }

    #[test]
    fn checked_run_of_sort_fold_and_native_call_results_matches_the_machine() {
        let text = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\ntype W: Ord { inner: K }\ninc: Integer -> Integer = x => x + 1\nstep: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => acc\nkey: Integer -> W = x => W (K x)\nxs: Vec<Integer> = [3, 1, 2]\nf: Integer -> Integer = xs | fold (x => x + 10) step\nsorted: Vec<Integer> = xs | sort --by key\n(sorted | { [a, b, c] => a * 100 + b * 10 + c, _ => 0 }) + (f (inc 1)) + ((inc 2) + 1)";
        let mut source = crate::admission::producer::CheckedSession::new(
            crate::decl::Declarations::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let Outcome::Done(report) = source.line(text) else {
            panic!("original source publication")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let code = report.executable().unwrap();
        let fuel = Some(1_000_000);
        let mut control = Machine::new(fuel);
        let expected = control.run(&code.0.program);
        assert_eq!(expected, Outcome::Done(Ok(Value::Int(123 + 12 + 4))));
        let interface = crate::admission::Interface::check(
            &crate::decl::Declarations::new(),
            &[],
            Limits::default(),
        )
        .unwrap();
        let profile = Rc::new(
            crate::admission::profile::Profile::<(), crate::embed::Reply>::new(
                interface,
                Vec::new(),
                crate::admission::ProfileLimits::default(),
            )
            .unwrap(),
        );
        let mut owner =
            super::super::runtime::CheckedMachine::new(profile, fuel);
        let outcome = owner
            .run(code, RunLimits::default())
            .expect("the checked graph certifies the run");
        // Fuel parity is checked inside the runtime module; its machine is
        // private to it.
        assert_eq!(outcome, expected);
    }
}
