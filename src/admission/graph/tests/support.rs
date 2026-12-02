use super::super::*;
use crate::{
    admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};
use alloc::boxed::Box;

pub(super) type Shapes = Vec<Option<Rc<crate::compile::admission::BodyShape>>>;

type GraphLabels = Result<Vec<alloc::string::String>, RunError>;

pub(super) fn traced_body(program: &crate::mir::Program, label: &str) -> usize {
    let definition = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == label)
        .unwrap();
    program.definitions[definition].unwrap()
}

pub(super) fn stored_callback_fixture(
    source: &str,
    declarations: &crate::decl::Declarations,
) -> (Machine, Rc<Vec<Value>>, Shapes) {
    let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
    let unit = crate::check::check(
        &module,
        declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let mut machine = Machine::new(None);
    let mut shapes = Vec::new();
    let outcome = crate::vm::retained::evaluate_prepared(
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

pub(super) fn stored_checked_callback_fixture(
    source: &str,
    declarations: crate::decl::Declarations,
) -> (Executable, Machine, Rc<Vec<Value>>, Shapes) {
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
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &code.program,
        |machine, program, mapping| {
            crate::vm::retained::install_meter(machine, Rc::clone(&meter));
            crate::vm::retained::install_shapes(
                machine,
                program,
                mapping,
                &code.shapes,
                &meter,
            )?;
            shapes.resize_with(program.bodies.len(), || None);
            for (original, physical) in mapping.iter().enumerate() {
                if let Some(physical) = physical {
                    shapes[*physical] = Some(Rc::clone(&code.shapes[original]));
                }
            }
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let values = match outcome {
        Outcome::Done(Ok(Value::Tuple(values))) => values,
        Outcome::Done(Err(fault)) => {
            panic!("checked original source factory reason={:?}", fault.reason)
        }
        Outcome::Done(Ok(_)) => {
            panic!("checked factory returned another value kind")
        }
        Outcome::Request(_) => {
            panic!("checked factory unexpectedly suspended")
        }
    };
    (executable, machine, values, shapes)
}

pub(super) fn check_graph_quotas<'a>(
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
        .map(|(index, value)| (index, core::ptr::from_ref::<Value>(value)))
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
            &Rc::new(RunMeter::new(limits)),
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
                .map(|(index, value)| (
                    index,
                    core::ptr::from_ref::<Value>(value)
                ))
                .collect::<Vec<_>>(),
            globals
        );
        assert_eq!(Rc::strong_count(root), strong);
    }
}

pub(super) fn admit_capture_projection(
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

/// A scalar place of a receiver fixture's `wrapper` callable.
#[derive(Clone, Copy)]
pub(super) enum Scalar {
    Int,
    Bool,
}

/// The traced receiver fixture after activation from its `Run` entry.
pub(super) struct ReceiverTrace<'a> {
    pub(super) trace: Trace<'a>,
    pub(super) program: &'a crate::mir::Program,
    machine: &'a Machine,
    wrapper: usize,
}

impl<'a> ReceiverTrace<'a> {
    /// `member:Receiver` for each entered context of a selected adapter.
    pub(super) fn entered_rows(&self) -> Vec<alloc::string::String> {
        let tables = self.program.tables.borrow();
        let mut rows = Vec::new();
        for context in &self.trace.contexts {
            let Some(adapter) = self
                .program
                .receiver_adapters
                .iter()
                .find(|adapter| adapter.body == context.body)
            else {
                continue;
            };
            if context.entered_by.is_none() {
                continue;
            }
            let member = &tables.dispatch[adapter.member];
            let receiver = match &member.rows[adapter.row].receiver {
                hir::Type::Meaning { index, .. } => {
                    tables.meanings[*index].label.clone()
                }
                hir::Type::Tuple(_) => "Tuple".into(),
                hir::Type::Array { .. } => "Array".into(),
                _ => "-".into(),
            };
            let row = alloc::format!("{}:{receiver}", member.label);
            if !rows.contains(&row) {
                rows.push(row);
            }
        }
        rows.sort();
        rows
    }
    /// The argument sources of each entered context of `member`'s adapters.
    pub(super) fn entered_arguments(
        &self,
        member: &str,
    ) -> Vec<&[Option<ArgumentSource<'a>>]> {
        let tables = self.program.tables.borrow();
        self.trace
            .contexts
            .iter()
            .filter(|context| {
                context.entered_by.is_some()
                    && self.program.receiver_adapters.iter().any(|adapter| {
                        adapter.body == context.body
                            && tables.dispatch[adapter.member].label == member
                    })
            })
            .map(|context| context.arguments.as_slice())
            .collect()
    }
    pub(super) fn entered(&self, body: usize) -> bool {
        self.trace
            .contexts
            .iter()
            .any(|context| context.body == body && context.entered_by.is_some())
    }
    /// The body of the function in field 0 of the stored global record `label`.
    pub(super) fn stored_field_callback(&self, label: &str) -> usize {
        let index = self
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == label)
            .unwrap();
        let (_, Value::Record(record)) = self
            .machine
            .globals()
            .find(|(global, _)| *global == index)
            .unwrap()
        else {
            panic!("stored record")
        };
        let Value::Function(closure) = &record.fields[0] else {
            panic!("stored field callback")
        };
        closure.body
    }
    /// The closure body `wrapper` creates at its `index`th creation.
    pub(super) fn wrapper_closure(&self, index: usize) -> usize {
        self.program.bodies[self.wrapper]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .filter_map(|statement| match statement {
                crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { body, .. },
                ) => Some(*body),
                _ => None,
            })
            .nth(index)
            .expect("the original callback closure")
    }
}

/// Run `wrapper input` on the ordinary VM, replying `Int 1` to each host
/// request, and check its result. Then trace the stored `wrapper` from its
/// `Run` entry: every call of an entered context must be complete, the
/// graph leaves the machine's fuel and globals unchanged, and the exact,
/// zero and one-less quotas hold.
pub(super) fn receiver_trace(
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
    let module_ast =
        crate::parse::parse(crate::lex::lex(&alloc::format!("{defs}wrapper")))
            .unwrap();
    let unit = crate::check::check(
        &module_ast,
        &declarations(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let executed = crate::check::program(&unit);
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
        outcome = control
            .reply(&executed, crate::embed::Reply::Value(Ok(Value::Int(1))));
    }
    assert_eq!(asked, requests, "original host requests");
    let Outcome::Done(Ok(done)) = outcome else {
        panic!("original result")
    };
    assert!(result(&done, &prelude), "original result {done:?}");

    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{defs}(wrapper, 7, \"s\")"),
        &declarations(),
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let scalar = |place| hir::Type::Meaning {
        index: match place {
            Scalar::Int => prelude.integer,
            Scalar::Bool => prelude.bool,
        }
        .unwrap(),
        arguments: Vec::new(),
    };
    let expected = hir::Type::Function {
        parameter: Box::new(scalar(places.0)),
        result: Box::new(scalar(places.1)),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    let references = crate::admission::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let charged = meter.charges();
    let activation = Rc::new(RunMeter::new(RunLimits::default()));
    let root = trace
        .contexts
        .iter()
        .position(|context| context.body == wrapper.body)
        .unwrap();
    trace.enter(root, EnteredBy::Run, &activation).unwrap();
    loop {
        let mut progress = trace.enter_guard_targets(&activation).unwrap();
        for call in 0..trace.calls.len() {
            progress |= trace.enter_call_targets(call, &activation).unwrap();
        }
        if !progress {
            break;
        }
    }
    for call in &trace.calls {
        if trace.contexts[call.context].entered_by.is_some() {
            assert!(
                call.complete,
                "entered call {:?} stays incomplete",
                call.site
            );
        }
    }
    let calls = trace.calls.len();
    check(&mut ReceiverTrace {
        trace,
        program,
        machine: &machine,
        wrapper: wrapper.body,
    });
    check_graph_quotas(
        &roots,
        program,
        &shapes,
        &references,
        &machine,
        charged,
        calls,
    );
    assert_eq!(machine.charged(), fuel);
}

pub(super) const RECEIVER_OPM: &str =
    "type M { n: Integer }\nimpl M { op = self delta => self.n + delta }\n";

impl ReceiverTrace<'_> {
    /// Entered calls to the native or host declaration `label`, each
    /// with its completeness.
    pub(super) fn entered_operations(&self, label: &str) -> Vec<bool> {
        let tables = self.program.tables.borrow();
        self.trace.calls.iter().filter(|call| self.trace.contexts[call.context].entered_by.is_some()
            && matches!(self.program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index) | crate::mir::Callee::Host(index), ..}
                    if tables.declarations[index].label == label))
            .map(|call| call.complete).collect()
    }
}

/// Run `wrapper input` on the ordinary VM, answering every host request
/// with `reply`, then trace the stored `wrapper` from its `Run` entry as
/// `receiver_trace` does, without requiring completeness. Returns the
/// VM's request count and outcome, and the graph's refusal or its
/// incomplete entered calls, each named by its native or host label,
/// else by its callee kind.
pub(super) fn receiver_graph(
    module: Option<&str>,
    defs: &str,
    input: i64,
    places: (Scalar, Scalar),
    reply: &Value,
) -> (usize, Outcome<Result<Value, crate::vm::Fault>>, GraphLabels) {
    let declarations = || {
        let mut declarations = crate::decl::Declarations::new();
        if let Some(module) = module {
            declarations.module("methods", module).unwrap();
        }
        declarations
    };
    let module_ast =
        crate::parse::parse(crate::lex::lex(&alloc::format!("{defs}wrapper")))
            .unwrap();
    let unit = crate::check::check(
        &module_ast,
        &declarations(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let executed = crate::check::program(&unit);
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
        outcome = control
            .reply(&executed, crate::embed::Reply::Value(Ok(reply.clone())));
    }
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{defs}(wrapper, 7, \"s\")"),
        &declarations(),
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let scalar = |place| hir::Type::Meaning {
        index: match place {
            Scalar::Int => prelude.integer,
            Scalar::Bool => prelude.bool,
        }
        .unwrap(),
        arguments: Vec::new(),
    };
    let expected = hir::Type::Function {
        parameter: Box::new(scalar(places.0)),
        result: Box::new(scalar(places.1)),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    let references = crate::admission::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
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
            &Rc::new(RunMeter::new(RunLimits::default())),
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
