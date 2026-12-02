use super::*;
use crate::vm::retained::evaluate_prepared;
use crate::{
    admission::{RunError, RunLimits},
    mir::{Operand, Rvalue, Statement, Terminator},
};
use alloc::{vec, vec::Vec};

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn genuine_reachable_cfg_references_are_bounded_and_never_execute() {
    let module=crate::parse::parse(crate::lex::lex("type Pair<T> { left: T, right: T }\nidentity = x => x\nmake = x => { y => (x,y) }\nf: Integer -> Integer = { 0 => 7, x => x + 1 }\nr = Pair 1 2\na = [r.left, f 0]\n((make 7) \"s\", identity a)")).unwrap();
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
        crate::capture::requirements,
    )
    .unwrap();
    let shapes = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect::<Vec<_>>();
    let roots = [compiled.program.main];
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let sites =
        program_references(&compiled.program, &shapes, &roots, &meter).unwrap();
    assert!(sites.contains(&(compiled.program.main, 0)));
    assert!(
        sites.iter().any(|(body, _)| *body != compiled.program.main),
        "actual emitted closure/direct-call bodies contribute references"
    );
    assert!(
        sites.iter().any(|(_, block)| *block != 0),
        "original pattern CFG successors contribute references"
    );
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    assert_eq!(
        program_references(
            &compiled.program,
            &shapes,
            &roots,
            &Rc::new(RunMeter::new(exact))
        )
        .unwrap(),
        sites
    );
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        for zero in [false, true] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => {
                    limits.nodes = if zero { 0 } else { limits.nodes - 1 }
                }
                RunBound::Edges => {
                    limits.edges = if zero { 0 } else { limits.edges - 1 }
                }
                RunBound::Work => {
                    limits.work = if zero { 0 } else { limits.work - 1 }
                }
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(program_references(&compiled.program,&shapes,&roots,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
    }
    // Mechanical metadata corruptions are distinct from the genuine source
    // above and cannot construct an Executable or an admission permit.
    for case in 0..4 {
        let mut program = compiled.program.clone();
        let main = program.main;
        match case {
            0 => {
                program.bodies[main].blocks[0].terminator =
                    Terminator::Goto(usize::MAX);
            }
            1 => {
                program.bodies[main].blocks[0].statements.insert(
                    0,
                    Statement::Assign(
                        usize::MAX,
                        Rvalue::Use(Operand::Const(0)),
                    ),
                );
                let node = program.bodies[main].node;
                program.bodies[main].blocks[0].nodes.insert(0, node);
            }
            2 => {
                program.bodies[main].blocks[0]
                    .statements
                    .insert(0, Statement::Line(Operand::Hidden(usize::MAX)));
                let node = program.bodies[main].node;
                program.bodies[main].blocks[0].nodes.insert(0, node);
            }
            3 => program.bodies[main].blocks[0].nodes[0] = usize::MAX,
            _ => unreachable!(),
        }
        assert!(matches!(
            program_references(
                &program,
                &shapes,
                &[main],
                &Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidReference { .. })
        ));
        crate::compile::admission::drain_program(&mut program);
    }
    assert_eq!(
        program_references(
            &compiled.program,
            &shapes,
            &roots,
            &Rc::new(RunMeter::new(RunLimits::default()))
        )
        .unwrap(),
        sites,
        "refused scratch scans leave authentic source intact"
    );
}
#[test]
fn actual_function_constant_adds_its_physical_body_to_reference_work() {
    let module = crate::parse::parse(crate::lex::lex(
        "make = x => { y => (x,y) }\nmake 7",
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
        crate::capture::requirements,
    )
    .unwrap();
    let mut machine = crate::vm::Machine::new(None);
    let mut shapes = Vec::new();
    let outcome = evaluate_prepared(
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
    let crate::embed::Outcome::Done(Ok(function)) = outcome else {
        panic!("genuine closure value")
    };
    let crate::value::Value::Function(closure) = &function else {
        panic!("returned closure")
    };
    assert!(matches!(
        closure.captures.as_slice(),
        [crate::value::Value::Int(7)]
    ));
    let mut program = machine.program().unwrap().clone();
    let main = program.main;
    let body = closure.body;
    let constant = program.constants.len();
    program.constants.push(function.clone());
    // Mechanical constant installation isolates the edge; the original
    // compiler does not emit Function constants. This is not a producer.
    let node = program.bodies[main].node;
    program.bodies[main].blocks[0] = crate::mir::Block {
        statements: vec![Statement::Line(Operand::Const(constant))],
        terminator: Terminator::Return,
        nodes: vec![node, node],
    };
    let visited = program_references(
        &program,
        &shapes,
        &[main],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    assert!(visited.contains(&(body, 0)));
    assert!(matches!(
        closure.captures.as_slice(),
        [crate::value::Value::Int(7)]
    ));
    crate::compile::admission::drain_program(&mut program);
}
// A program of declarations only has no node, so its main is exempt
// from the node lookup; a forged statement there has no node to fault
// at and is refused.
#[test]
fn an_exempt_main_holds_only_what_cannot_fault() {
    let module =
        crate::parse::parse(crate::lex::lex("type X { n: Integer }")).unwrap();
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
        crate::capture::requirements,
    )
    .unwrap();
    assert!(compiled.program.tables.borrow().nodes.is_empty());
    let shapes = compiled
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect::<Vec<_>>();
    let main = compiled.program.main;
    let scan = |program: &crate::mir::Program| {
        program_references(
            program,
            &shapes,
            &[main],
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
    };
    assert!(scan(&compiled.program).is_ok());
    let block = &compiled.program.bodies[main].blocks[0];
    let unit_constant = block
        .statements
        .iter()
        .find_map(|statement| match statement {
            Statement::Assign(_, Rvalue::Use(operand)) => Some(*operand),
            _ => None,
        })
        .expect("the unit body copies its constant");
    let mut program = compiled.program.clone();
    program.bodies[main].blocks[0]
        .statements
        .insert(0, Statement::Line(unit_constant));
    program.bodies[main].blocks[0].nodes.insert(0, 0);
    assert!(matches!(
        scan(&program),
        Err(RunError::InvalidReference { .. })
    ));
    crate::compile::admission::drain_program(&mut program);
}
