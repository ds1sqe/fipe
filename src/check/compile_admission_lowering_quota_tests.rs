use crate::{
    compile::admission::compile,
    embed::Outcome,
    hir,
    meter::{RunBound, RunLimits, RunMeter},
    vm::Machine,
};
use alloc::{boxed::Box, rc::Rc};
use core::fmt::Write as _;
#[test]
fn guarded_fallbacks_and_overlapping_bindings_keep_original_order() {
    for (source, expected) in [
            ("f: Integer -> Integer = { x if x == 1 => x + 10, x if x == 2 => x + 20, x => x + 30 }\n(f 1, f 2, f 3)", "(11, 22, 33)"),
            ("((a, b), (c, d)) = ((1, 2), (3, 4))\n(a, b, c, d)", "(1, 2, 3, 4)"),
            ("f: (Maybe<Integer> * Maybe<Integer>) -> Integer = { (Just x, Just y) if x == y => x, (Just x, _) => x + 10, (_, Just y) => y + 20, _ => 0 }\n(f (Just 2, Just 2), f (Just 3, Nothing), f (Nothing, Just 4), f (Nothing, Nothing))", "(2, 13, 24, 0)"),
        ] {
            let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
            let unit = crate::check::check(&module, &crate::decl::Declarations::new(), &[], crate::check::Options::default()).unwrap();
            let ordinary = crate::check::program(&unit);
            let checked = compile(&unit, Rc::new(RunMeter::new(RunLimits::default())), crate::capture::requirements).unwrap();
            let mut fuel = None;
            for program in [&ordinary, &checked.program] {
                let mut machine = Machine::new(None);
                let Outcome::Done(Ok(value)) = machine.run(program) else { panic!("original guarded/fallback source") };
                assert_eq!(crate::value::structural::show(&value, &program.tables.borrow()), expected);
                if let Some(fuel) = fuel { assert_eq!(machine.charged(), fuel); }
                fuel = Some(machine.charged());
            }
        }
}
#[test]
fn long_original_arm_list_uses_bounded_decision_work_instead_of_rust_recursion()
{
    let mut source = alloc::string::String::from("f: Integer -> Integer = { ");
    for n in 0..512 {
        let _ = write!(source, "{n} => {n}, ");
    }
    source.push_str("_ => 999 }\nf 511");
    let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
    let unit = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let mut machine = Machine::new(None);
    let Outcome::Done(Ok(crate::value::Value::Int(511))) =
        machine.run(&compiled.program)
    else {
        panic!("last original arm must execute")
    };
    let limited = Rc::new(RunMeter::new(RunLimits {
        work: 50_000,
        ..RunLimits::default()
    }));
    assert!(matches!(
        compile(&unit, Rc::clone(&limited), crate::capture::requirements),
        Err(RunBound::Work)
    ));
    assert_eq!(limited.exhausted(), Some(RunBound::Work));
}

#[test]
fn deep_mir_cleanup_drains_one_subtree_without_recursive_drop() {
    let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
    let unit = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let mut compiled = compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    // Cleanup stress only; this modified MIR is never published or run.
    let mut ty = hir::Type::Unit;
    for _ in 0..20_000 {
        ty = hir::Type::Not(Box::new(ty));
    }
    compiled.program.bodies[0].locals[0].ty = ty;
    crate::mir::shape::drain_bodies(&mut compiled.program.bodies);
    assert!(compiled
        .program
        .bodies
        .iter()
        .flat_map(|body| &body.locals)
        .all(|local| matches!(local.ty, hir::Type::Unit)));
}

#[test]
fn original_patterns_outcomes_and_literals_keep_output_fuel_and_exact_quotas() {
    let sources = alloc::vec![
            alloc::string::String::from("f: (Integer * String) -> Integer = { (n, _) => n }\nf (7, \"x\")"),
            alloc::string::String::from("type Point { x: Integer, y: Integer }\nf: Point -> Integer = { Point { x, .. } => x }\nf (Point 1 2)"),
            alloc::string::String::from("f: Vec<Integer> -> Integer = { [x, y] => x + y, [] => 0, _ => 1 }\n(f [1, 2], f [], f [1, 2, 3])"),
            alloc::string::String::from("type Even: Integer where self % 2 == 0\nf: Integer -> Integer = { Even n => n, _ => 0 }\n(f 4, f 3)"),
            alloc::string::String::from("r: Result<Integer,String> = Ok 7\nr |: (n => n + 1) |: (n => n * 2)"),
            alloc::format!("\"{}\"", "text".repeat(512)),
            alloc::format!("b\"{}\"", "bytes".repeat(256)),
            "9".repeat(512),
            alloc::string::String::from("123456789.123456789e-7"),
        ];
    let declarations = crate::decl::Declarations::new();
    let known = ["7", "1", "(3, 0, 1)", "(4, 0)", "Ok 16"];
    for (index, source) in sources.into_iter().enumerate() {
        let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let legacy = crate::check::program(&unit);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let compiled =
            compile(&unit, Rc::clone(&meter), crate::capture::requirements)
                .unwrap();
        let mut ordinary = Machine::new(None);
        let Outcome::Done(Ok(expected)) = ordinary.run(&legacy) else {
            panic!("original pure source must finish")
        };
        let mut checked = Machine::new(None);
        let Outcome::Done(Ok(actual)) = checked.run(&compiled.program) else {
            panic!("same compiled pure source must finish")
        };
        let actual = crate::value::structural::show(
            &actual,
            &compiled.program.tables.borrow(),
        );
        assert_eq!(
            actual,
            crate::value::structural::show(&expected, &legacy.tables.borrow())
        );
        if let Some(expected) = known.get(index) {
            assert_eq!(actual, *expected);
        }
        assert_eq!(ordinary.charged(), checked.charged());
        let exact = meter.charges();
        let limits = RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: exact.members,
            work: exact.work,
        };
        assert!(compile(
            &unit,
            Rc::new(RunMeter::new(limits)),
            crate::capture::requirements
        )
        .is_ok());
        for (limits, bound) in [
            (
                RunLimits {
                    nodes: 0,
                    ..RunLimits::default()
                },
                RunBound::Nodes,
            ),
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..RunLimits::default()
                },
                RunBound::Nodes,
            ),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..RunLimits::default()
                },
                RunBound::Edges,
            ),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..RunLimits::default()
                },
                RunBound::Work,
            ),
        ] {
            assert!(
                matches!(compile(&unit, Rc::new(RunMeter::new(limits)), crate::capture::requirements), Err(actual) if actual == bound)
            );
        }
    }
}
