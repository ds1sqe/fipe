use super::*;
use crate::{
    admission::{Limits, ProducerLimits, RunLimits},
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::Machine,
};
use alloc::vec::Vec;

#[test]
fn accepted_dynamic_definition_preserves_consumed_generic_witnesses() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub kind: a -> Integer")
        .unwrap();
    let code = crate::admission::producer::Executable::check_source(
        "use host\ntype W<T> { value: T }\nimpl W<a> { op: b -> Self -> Integer = value self => host.kind value }\nget = receiver => receiver.op 7\nget (W \"receiver\")",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    assert!(
        code.0
            .program
            .bodies
            .iter()
            .any(|body| body.blocks.iter().any(|block| matches!(
                block.terminator,
                crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Dispatch {
                        witness: crate::mir::Witness::Value(_),
                        ..
                    },
                    ..
                }
            ))),
        "the original inferred caller performs value dispatch"
    );
    let mut ordinary = Machine::new(None);
    let expected = ordinary.run(&code.0.program);
    assert!(
        matches!(expected, Outcome::Request(Request::Call {ref arguments, ..})
        if arguments.as_slice() == [Value::Int(7)])
    );
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared =
        prepare_program(&machine, &code, &[], None, true, &setup).unwrap();
    // Cache installation primitive only; selected source/profile proof is
    // independently exercised by the runtime binding controls.
    let selected = prepared
        .program()
        .tables
        .borrow()
        .declarations
        .iter()
        .enumerate()
        .filter_map(|(index, declaration)| {
            (Some(declaration.namespace)
                == prepared.program().tables.borrow().prelude_namespace)
                .then_some(index)
        })
        .collect::<Vec<_>>();
    let ready = prepared.finish(&selected, &setup).unwrap();
    let charges = setup.charges();
    let (program, _owners, _lease) = ready.install(&mut machine);
    assert!(machine.admission_meter.is_none());
    assert_eq!(run_installed(&mut machine), expected);
    assert_eq!(machine.charged(), ordinary.charged());
    let (parameters, result, witnesses) = pending_shape(&machine).unwrap();
    let integer = machine.prelude().integer.unwrap();
    let is_integer = |ty: &Type| {
        matches!(ty, Type::Meaning {index, arguments}
        if *index == integer && arguments.is_empty())
    };
    assert!(matches!(parameters, [parameter] if is_integer(parameter)));
    assert!(is_integer(result));
    assert!(
        witnesses.iter().any(is_integer),
        "the consumed method parameter remains concrete at its actual Host use"
    );
    assert_eq!(setup.charges(), charges);
    let expected =
        ordinary.reply(&code.0.program, Reply::Value(Ok(Value::Int(9))));
    assert_eq!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(9)))),
        expected
    );
    assert!(matches!(expected, Outcome::Done(Ok(Value::Int(9)))));
    assert_eq!(machine.charged(), ordinary.charged());
}

#[test]
fn accepted_sort_keeps_nested_generic_key_and_written_row_shapes() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub compare: a -> a -> Ordering")
        .unwrap();
    let code = crate::admission::producer::Executable::check_source(
        "use host\ntype Key<T: Ord>: Ord { value: T }\nimpl Key<a>: Ord { cmp = self other => host.compare self.value other.value }\ntype Outer<T: Ord>: Ord { key: Key<T> }\n[2, 1] | sort --by (n => Outer (Key n))",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let finish = |machine: &mut Machine,
                  program: &crate::mir::Program,
                  mut outcome: Outcome<Result<Value, crate::vm::Fault>>,
                  checked: bool| {
        let mut calls = 0;
        loop {
            match outcome {
                Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    assert_eq!(
                        program.tables.borrow().declarations[declaration].label,
                        "compare"
                    );
                    let [Value::Int(left), Value::Int(right)] =
                        arguments.as_slice()
                    else {
                        panic!("original written row compares actual Integer fields");
                    };
                    if checked {
                        let (parameters, result, witnesses) =
                            pending_shape(machine).unwrap();
                        let prelude = machine.prelude();
                        assert!(parameters.len() == 2 && parameters.iter().all(|ty|
                            matches!(ty, Type::Meaning {index, arguments}
                                if Some(*index) == prelude.integer && arguments.is_empty())),
                            "actual parameters={parameters:?}, result={result:?}, witnesses={witnesses:?}");
                        assert!(
                            matches!(result, Type::Meaning {index, arguments}
                            if Some(*index) == prelude.ordering && arguments.is_empty())
                        );
                        assert!(witnesses.iter().any(|ty| matches!(ty,
                            Type::Meaning {index, arguments} if Some(*index) == prelude.integer && arguments.is_empty())),
                            "Sort key and derived outer-field projection preserve the written row's generic witness");
                    }
                    calls += 1;
                    assert!(calls <= 4);
                    let answer =
                        crate::value::Prelude::new(&program.tables.borrow())
                            .ordering(left.cmp(right));
                    outcome = machine.reply(program, Reply::Value(Ok(answer)));
                }
                Outcome::Done(result) => {
                    assert_ne!(calls, 0);
                    break (result, machine.charged(), calls);
                }
                Outcome::Request(_) => {
                    panic!("only the declared original comparison is requested")
                }
            }
        }
    };
    let mut ordinary = Machine::new(None);
    let outcome = ordinary.run(&code.0.program);
    let expected = finish(&mut ordinary, &code.0.program, outcome, false);
    assert!(matches!(&expected.0, Ok(Value::Seq(values))
        if values.as_slice() == [Value::Int(1), Value::Int(2)]));
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared =
        prepare_program(&machine, &code, &[], None, true, &setup).unwrap();
    let selected = prepared
        .program()
        .tables
        .borrow()
        .declarations
        .iter()
        .enumerate()
        .filter_map(|(index, declaration)| {
            (Some(declaration.namespace)
                == prepared.program().tables.borrow().prelude_namespace)
                .then_some(index)
        })
        .collect::<Vec<_>>();
    let ready = prepared.finish(&selected, &setup).unwrap();
    let charges = setup.charges();
    let (program, _owners, _lease) = ready.install(&mut machine);
    assert!(machine.admission_meter.is_none());
    let outcome = run_installed(&mut machine);
    let actual = finish(&mut machine, &program, outcome, true);
    assert_eq!(actual, expected);
    assert_eq!(setup.charges(), charges);
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn accepted_excess_application_specializes_the_returned_callable_own_parameter()
{
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub kind: a -> Integer")
        .unwrap();
    let code = crate::admission::producer::Executable::check_source(
        "use host\ngeneric: b -> Integer = value => host.kind value\nfactory: a -> (b -> Integer) = saved => generic\napply2 = fn x y => fn x y\napply2 factory \"prefix\" 7",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let definition = |name: &str| {
        code.0
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == name)
            .unwrap()
    };
    let factory = definition("factory");
    let generic = definition("generic");
    let drive = |machine: &mut Machine, checked: bool| {
        let mut factory_seen = false;
        let mut returned_seen = false;
        let mut excess_seen = false;
        let mut requests = 0;
        for _ in 0..10_000 {
            let stop = machine.next_stop();
            let program = machine.program().unwrap();
            let factory = program.definitions[factory].unwrap();
            let generic = program.definitions[generic].unwrap();
            assert_ne!(factory, generic);
            assert_eq!(program.bodies[factory].arity, 1);
            assert_eq!(program.bodies[generic].arity, 1);
            let integer = machine.prelude().integer.unwrap();
            let is_integer = |ty: &Type| {
                matches!(ty, Type::Meaning {index, arguments}
                if *index == integer && arguments.is_empty())
            };
            for frame in &machine.frames {
                match frame {
                    super::super::Frame::Body(frame)
                        if frame.body == factory =>
                    {
                        factory_seen = true;
                    }
                    super::super::Frame::Body(frame)
                        if frame.body == generic =>
                    {
                        returned_seen = true;
                        assert_eq!(frame.locals[1], Value::Int(7));
                        let Type::Parameter(parameter) =
                            program.bodies[generic].locals[1].ty
                        else {
                            panic!("returned generic has an actual own formal parameter");
                        };
                        assert!(!program.bodies[generic].hidden.contains(&parameter),
                            "the witness under test is checked suffix, not a captured creator prefix");
                        if checked {
                            let shape = machine.admission_shapes[generic]
                                .as_ref()
                                .unwrap();
                            let suffix = shape
                                .parameters
                                .iter()
                                .position(|id| *id == parameter)
                                .unwrap();
                            let witness = frame.meanings.get(program.bodies[generic].hidden.len() + suffix)
                                .expect("returned callable retains its own checked projection");
                            assert!(
                                is_integer(witness),
                                "returned own parameter={witness:?}"
                            );
                        }
                    }
                    super::super::Frame::Native(frame) => {
                        if matches!(&frame.pending, super::super::pending::Pending::Apply {rest: Some(rest), ..}
                            if rest.as_slice() == [Value::Int(7)])
                        {
                            excess_seen = true;
                            if checked {
                                let shape = frame
                                    .result
                                    .as_ref()
                                    .expect("actual excess continuation shape");
                                assert!(
                                    matches!(shape.parameters(), [parameter] if is_integer(parameter))
                                );
                                assert!(is_integer(shape.result()));
                                assert!(shape.instantiation.is_none(),
                                    "factory instantiation must not retarget the independent returned callable");
                            }
                        }
                    }
                    super::super::Frame::Body(_) => (),
                }
            }
            match stop {
                super::super::Stop::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) => {
                    assert_eq!(
                        program.tables.borrow().declarations[declaration].label,
                        "kind"
                    );
                    assert_eq!(arguments, [Value::Int(7)]);
                    requests += 1;
                    if checked {
                        let (parameters, result, witnesses) =
                            pending_shape(machine).unwrap();
                        assert!(
                            matches!(parameters, [parameter] if is_integer(parameter))
                        );
                        assert!(is_integer(result));
                        assert!(witnesses.iter().any(is_integer));
                    }
                    machine.answer(Reply::Value(Ok(Value::Int(9))));
                }
                super::super::Stop::Done(result) => {
                    assert!(factory_seen && returned_seen && excess_seen);
                    assert_eq!(requests, 1);
                    assert!(matches!(result, Ok(Value::Int(9))));
                    return (result, machine.charged());
                }
                super::super::Stop::Before(_)
                | super::super::Stop::After(_, _) => (),
                super::super::Stop::Request(_) => {
                    panic!("only original kind is requested")
                }
            }
        }
        panic!("finite original excess execution");
    };
    let mut ordinary = Machine::new(None);
    ordinary.begin(&code.0.program);
    let expected = drive(&mut ordinary, false);
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared =
        prepare_program(&machine, &code, &[], None, true, &setup).unwrap();
    let selected = prepared
        .program()
        .tables
        .borrow()
        .declarations
        .iter()
        .enumerate()
        .filter_map(|(index, declaration)| {
            (Some(declaration.namespace)
                == prepared.program().tables.borrow().prelude_namespace)
                .then_some(index)
        })
        .collect::<Vec<_>>();
    let ready = prepared.finish(&selected, &setup).unwrap();
    let charges = setup.charges();
    let (_program, _owners, _lease) = ready.install(&mut machine);
    assert!(machine.admission_meter.is_none());
    // Same post-install step mode as original begin, without joining twice.
    machine.stepping = true;
    assert_eq!(drive(&mut machine, true), expected);
    assert_eq!(setup.charges(), charges);
}

fn finish_echoes(
    machine: &mut Machine,
    program: &crate::mir::Program,
    mut outcome: Outcome<Result<Value, crate::vm::Fault>>,
    checked: bool,
) -> (Result<Value, crate::vm::Fault>, Vec<u64>) {
    let mut charged = Vec::new();
    loop {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                assert_eq!(
                    program.tables.borrow().declarations[declaration].label,
                    "echo"
                );
                assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
                if checked {
                    let (parameters, result, _) = pending_shape(machine)
                        .expect(
                            "accepted checked request retains invocation shape",
                        );
                    let prelude =
                        crate::value::Prelude::new(&program.tables.borrow());
                    assert!(
                        matches!(parameters, [Type::Meaning {index, arguments}]
                        if *index == prelude.integer.unwrap() && arguments.is_empty())
                    );
                    assert!(matches!(result, Type::Meaning {index, arguments}
                        if *index == prelude.integer.unwrap() && arguments.is_empty()));
                }
                charged.push(machine.charged());
                outcome = machine
                    .reply(program, Reply::Value(Ok(arguments[0].clone())));
            }
            Outcome::Done(result) => {
                charged.push(machine.charged());
                return (result, charged);
            }
            Outcome::Request(_) => panic!("only actual echo requests"),
        }
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn exact_program_proof_budget_preserves_repeated_execution_fuel_and_owed_shapes(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub echo: a -> a").unwrap();
    let mut source = crate::admission::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let text = "use host\ntype Inputs { items: [Maybe<Integer>; 512] }\ninputs: Inputs = Inputs\ncallback: Maybe<Integer> -> Integer = _ => host.echo 7\ninputs.items | map callback";
    let report = match source.line(text) {
        Outcome::Done(report) => {
            report.expect("original repeated callback preparation")
        }
        Outcome::Request(Request::File { stem }) => {
            panic!("unexpected source file: {stem}")
        }
        Outcome::Request(Request::Call { declaration, .. }) => {
            panic!("unexpected compile Host call: {declaration}")
        }
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.into_executable().unwrap();
    let machine = Machine::new(None);
    let measure = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared =
        prepare_program(&machine, &code, &[], None, true, &measure).unwrap();
    let mut selected = Vec::new();
    // This fixture uses only canonical intrinsics; runtime selection is a
    // separate graph gate, not this cache/installation primitive control.
    for body in &prepared.program().bodies {
        for block in &body.blocks {
            for statement in &block.statements {
                if let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Native { op, .. },
                ) = statement
                {
                    if !selected.contains(op) {
                        selected.push(*op);
                    }
                }
            }
            if let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Native(op),
                ..
            } = &block.terminator
            {
                if !selected.contains(op) {
                    selected.push(*op);
                }
            }
        }
    }
    drop(prepared.finish(&selected, &measure).unwrap());
    let used = measure.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    let mut ordinary = Machine::new(None);
    let outcome = ordinary.run(&code.0.program);
    let expected =
        finish_echoes(&mut ordinary, &code.0.program, outcome, false);
    assert_eq!(expected.1.len(), 513);
    assert!(
        matches!(&expected.0, Ok(Value::Seq(values)) if values.len() == 512
        && values.iter().all(|value| matches!(value, Value::Int(7))))
    );
    let total = ordinary.charged();
    for budget in [None, Some(total), Some(total - 1)] {
        let mut ordinary = Machine::new(budget);
        let outcome = ordinary.run(&code.0.program);
        let expected =
            finish_echoes(&mut ordinary, &code.0.program, outcome, false);
        let mut checked = Machine::new(budget);
        let proof = Rc::new(RunMeter::new(exact));
        let ready = prepare_program(&checked, &code, &[], None, true, &proof)
            .unwrap()
            .finish(&selected, &proof)
            .unwrap();
        assert_eq!(proof.charges(), used);
        let planned_main = ready.prepared.program().main;
        let planned_count = ready.prepared.program().bodies.len();
        let (program, owners, lease) = ready.install(&mut checked);
        assert!(checked.admission_meter.is_none());
        assert!(!checked.admission_shapes.is_empty());
        assert!(Rc::ptr_eq(checked.program.as_ref().unwrap(), &program));
        assert_eq!(program.main, planned_main);
        assert_eq!(program.bodies.len(), planned_count);
        assert_eq!(owners.len(), planned_count);
        assert!(Rc::ptr_eq(&lease.0, &code.0));
        let outcome = checked.advance(&program);
        let actual = finish_echoes(&mut checked, &program, outcome, true);
        assert_eq!(actual, expected);
        assert_eq!(checked.charged(), ordinary.charged());
        assert_eq!(
            proof.charges(),
            used,
            "accepted repeated work does not spend event proof quota"
        );
    }
}
