use super::*;
use crate::vm::retained::{install_meter, visit_environment};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        Limits, ProducerLimits, RunError, RunLimits,
    },
    embed::Outcome,
    value::{Reason, Value},
    vm::{Frame, Machine},
};

fn executable() -> Executable {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub inspect: () -> Integer").unwrap();
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) =
        session.line("with marker 7 { inspect () }")
    else {
        panic!("source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}

#[test]
fn accepted_execution_retains_actual_environment_origin_without_a_proof_meter()
{
    let code = executable();
    let mut ordinary = Machine::new(None);
    let expected = ordinary.run(&code.0.program);
    assert!(matches!(expected, Outcome::Request(_)));
    assert!(ordinary
        .environment
        .iter()
        .all(|entry| entry.origin.is_none()));
    let mut machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let ready = prepare_program(&machine, &code, &[], None, true, &setup)
        .unwrap()
        .finish(&[], &setup)
        .unwrap();
    let prepared_charges = setup.charges();
    let (program, _owners, _lease) = ready.install(&mut machine);
    assert!(machine.admission_meter.is_none());
    assert!(!machine.admission_shapes.is_empty());
    assert_eq!(run_installed(&mut machine), expected);
    assert!(machine
        .environment
        .iter()
        .all(|entry| entry.origin.is_some()));
    let before = machine.charged();
    assert_eq!(before, ordinary.charged());
    let mut count = 0;
    visit_environment(&machine, &program,
        &Rc::new(RunMeter::new(RunLimits::default())), |_, value, expected| {
            assert_eq!(value, &Value::Int(7));
            assert!(matches!(&expected.0[0], Type::Meaning {index, arguments}
                if arguments.is_empty() && program.tables.borrow().meanings[*index].label == "Integer"));
            count += 1;
            Ok(())
        }).unwrap();
    assert_eq!(count, 1);
    assert_eq!(machine.charged(), before);
    assert_eq!(setup.charges(), prepared_charges);
    let expected = ordinary.reply(
        &code.0.program,
        crate::embed::Reply::Value(Ok(Value::Int(9))),
    );
    assert_eq!(
        machine.reply(&program, crate::embed::Reply::Value(Ok(Value::Int(9)))),
        expected
    );
    assert!(matches!(expected, Outcome::Done(Ok(Value::Int(9)))));
    assert_eq!(machine.charged(), ordinary.charged());
    assert!(machine.environment.is_empty());
}

#[test]
fn actual_push_reserves_entry_before_growth_with_independent_quota() {
    let code = executable();
    let trial = |limits| {
        let mut machine = Machine::new(None);
        machine.begin(&code.0.program);
        let program = machine.joined();
        machine.enter_next(&program).unwrap();
        loop {
            let Frame::Body(frame) = machine.frames.last().unwrap() else {
                panic!("original main")
            };
            let block = &program.bodies[frame.body].blocks[frame.block];
            if matches!(
                block.statements.get(frame.statement),
                Some(crate::mir::Statement::Push { .. })
            ) {
                break;
            }
            assert!(matches!(
                machine.step(&program),
                Ok(super::super::Flow::Continue)
            ));
        }
        let meter = Rc::new(RunMeter::new(limits));
        install_meter(&mut machine, Rc::clone(&meter));
        let capacity = machine.environment.capacity();
        let fuel = machine.charged();
        let result = machine.step(&program);
        if let Err(fault) = &result {
            assert!(matches!(fault.reason, Reason::Budget));
            assert!(machine.environment.is_empty());
            assert_eq!(machine.environment.capacity(), capacity);
        } else {
            assert_eq!(machine.environment.len(), 1);
            assert_eq!(machine.environment[0].value, Value::Int(7));
            assert!(machine.environment[0].origin.is_some());
        }
        assert_eq!(
            machine.charged(),
            fuel,
            "proof quota does not consume original fuel"
        );
        (result.is_ok(), meter.charges(), meter.exhausted())
    };
    let (ok, charges, _) = trial(RunLimits::default());
    assert!(ok);
    let exact = RunLimits {
        nodes: charges.nodes,
        edges: charges.edges,
        members: charges.members,
        work: charges.work,
    };
    assert!(trial(exact).0);
    for (limits, bound) in [
        (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
        (
            RunLimits {
                nodes: exact.nodes - 1,
                ..exact
            },
            RunBound::Nodes,
        ),
        (RunLimits { edges: 0, ..exact }, RunBound::Edges),
        (
            RunLimits {
                edges: exact.edges - 1,
                ..exact
            },
            RunBound::Edges,
        ),
        (RunLimits { work: 0, ..exact }, RunBound::Work),
        (
            RunLimits {
                work: exact.work - 1,
                ..exact
            },
            RunBound::Work,
        ),
    ] {
        let (ok, _, exhausted) = trial(limits);
        assert!(!ok);
        assert_eq!(exhausted, Some(bound));
    }
}

#[test]
fn missing_or_mismatched_environment_origin_is_never_projected() {
    // Mechanical metadata validation, including the installed valid baseline.
    // Genuine production provenance is exercised in producer suspension tests.
    let code = executable();
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&code.0.program), Outcome::Request(_)));
    let program = machine.joined();
    let body = match &machine.frames[0] {
        Frame::Body(frame) => frame.body,
        Frame::Native(_) => panic!("original owner"),
    };
    let node = program.bodies[body]
        .blocks
        .iter()
        .find_map(|block| {
            block.statements.iter().zip(&block.nodes).find_map(
                |(statement, node)| {
                    matches!(statement, crate::mir::Statement::Push { .. })
                        .then_some(*node)
                },
            )
        })
        .unwrap();
    let valid = Some((0, body, node));
    let not_with = program
        .tables
        .borrow()
        .nodes
        .iter()
        .position(|node| !matches!(node.kind, crate::ir::Kind::With { .. }))
        .unwrap();
    machine.environment[0].origin = valid;
    visit_environment(&machine,&program,&Rc::new(RunMeter::new(RunLimits::default())),|_,value,ty| {
        assert_eq!(value,&Value::Int(7));
        assert!(matches!(&ty.0[0],Type::Meaning {index,arguments} if arguments.is_empty() && program.tables.borrow().meanings[*index].label=="Integer"));
        Ok(())
    }).unwrap();
    // Mechanical negative metadata controls; none is admitted or executed.
    for origin in [
        None,
        Some((usize::MAX, body, node)),
        Some((0, usize::MAX, node)),
        Some((0, body, usize::MAX)),
        Some((0, body, not_with)),
    ] {
        machine.environment[0].origin = origin;
        assert!(matches!(
            visit_environment(
                &machine,
                &program,
                &Rc::new(RunMeter::new(RunLimits::default())),
                |_, _, _| panic!("invalid root must not escape")
            ),
            Err(RunError::InvalidReference { .. })
        ));
    }
    machine.environment[0].origin = valid;
    machine.environment[0].key = usize::MAX;
    assert!(matches!(
        visit_environment(
            &machine,
            &program,
            &Rc::new(RunMeter::new(RunLimits::default())),
            |_, _, _| panic!("wrong key must not escape")
        ),
        Err(RunError::InvalidReference { .. })
    ));
}
