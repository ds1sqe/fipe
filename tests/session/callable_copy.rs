//! Copy costs and depth limits for expanded receiver adapters.

use super::*;

fn expanded_callable_setup(depth: usize) -> (Session, Machine) {
    let mut declarations = Declarations::new();
    declarations.module("host", "pub type M<T> { pub n: Integer }\npub grow: M<a> -> M<Vec<a>>\npub save: a -> ()\nimpl M<a> { op: Integer -> Integer -> (self: Self) -> Integer }").unwrap();
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(None);
    run_recovery_line(&mut session, &mut machine, "use host\nget = m => m.op\napply_one = fn x => fn x\ntype Small: Integer where self < 10\nx0: host.M<()> = host.M 7");
    for index in 0..depth {
        let report = ok(
            &mut session,
            &format!("x{} = host.grow x{index}", index + 1),
        );
        let program = check::program(report.unit.as_ref().unwrap());
        assert!(!program.tables.borrow().has_resources);
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("grow")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "grow"
        );
        let [value @ Value::Record(_)] = arguments.as_slice() else {
            panic!("lawful M payload")
        };
        // Phantom arguments change only through the checked grow signature;
        // the Host returns the actual ordinary record it just received.
        let value = value.clone();
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(value))),
            Outcome::Done(Ok(Value::Unit))
        ));
    }
    (session, machine)
}

fn expanded_callable_capture(
    session: &mut Session,
    machine: &mut Machine,
    text: &str,
    depth: usize,
    filled: usize,
    guarded: bool,
) -> (fipe::mir::Program, u64) {
    let report = ok(session, text);
    let program = check::program(report.unit.as_ref().unwrap());
    assert!(!program.tables.borrow().has_resources);
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("save actual callable")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "save"
    );
    let [Value::Function(function)] = arguments.as_slice() else {
        panic!("actual callable")
    };
    assert_eq!(function.filled.len(), filled);
    assert_eq!(!function.guards.is_empty(), guarded);
    let joined = machine.program().expect("joined runtime program");
    let tables = joined.tables.borrow();
    assert!(!tables.has_resources);
    let context = joined.receiver_contexts[function.body].as_ref().unwrap();
    let slot = context.protocol_result.as_ref().unwrap().meaning;
    if filled == 2 {
        let definition = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "apply_one")
            .unwrap();
        let body = &joined.bodies[joined.definitions[definition].unwrap()];
        assert_eq!(body.arity, 2);
        assert!(
            matches!(body.locals[0].ty, fipe::hir::Type::Parameter(_)),
            "generic result stays variable in helper body"
        );
        assert!(body.blocks.iter().any(|block| matches!(&block.terminator, fipe::mir::Terminator::Call { callee: fipe::mir::Callee::Value(_), args, .. } if args.len() == 1)));
        assert!(!body.blocks.iter().flat_map(|block| &block.statements).any(
            |statement| matches!(
                statement,
                fipe::mir::Statement::Assign(
                    _,
                    fipe::mir::Rvalue::Closure { .. }
                )
            )
        ));
    }

    let mut nodes = vec![(&function.meanings[slot], 0)];
    let mut deepest = 0;
    while let Some((ty, count)) = nodes.pop() {
        match ty {
            fipe::hir::Type::Meaning { index, arguments } => {
                let count =
                    count + usize::from(tables.meanings[*index].label == "Vec");
                deepest = deepest.max(count);
                nodes.extend(arguments.iter().map(|ty| (ty, count)));
            }
            fipe::hir::Type::Function { parameter, result } => {
                nodes.push((parameter, count));
                nodes.push((result, count));
            }
            _ => (),
        }
    }
    assert!(
        deepest >= depth,
        "actual copied C must contain expanded checked type"
    );
    drop(tables);
    let charged = machine.charged();
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Unit))),
        Outcome::Done(Ok(Value::Unit))
    ));
    (program, charged)
}

fn expanded_callable_open_alias(session: &mut Session, machine: &mut Machine) {
    let report = ok(session, "open = f 3\nhost.save (f, open)");
    let program = check::program(report.unit.as_ref().unwrap());
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("open alias")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "save"
    );
    let [Value::Tuple(pair)] = arguments.as_slice() else {
        panic!("alias pair")
    };
    let [Value::Function(original), Value::Function(open)] = pair.as_slice()
    else {
        panic!("functions")
    };
    assert_eq!(
        original.filled.len(),
        1,
        "original receiver-bound alias remains unchanged"
    );
    assert_eq!(
        open.body, original.body,
        "positive prefix enters the actual raw adapter"
    );
    assert!(!std::rc::Rc::ptr_eq(open, original));
    assert_eq!(open.filled.len(), 2);
    assert_eq!(open.filled[0], original.filled[0]);
    assert_eq!(open.filled[1], Value::Int(3));
    assert_eq!(open.captures, original.captures);
    assert_eq!(
        open.meanings, original.meanings,
        "partial keeps the full callable context before final projection"
    );
    let joined = machine.program().unwrap();
    assert_eq!(joined.bodies[open.body].arity, 3);
    assert!(joined.bodies[open.body].binding.is_none());
    let context = joined.receiver_contexts[open.body]
        .as_ref()
        .expect("actual receiver adapter context");
    let callable = context
        .protocol_result
        .as_ref()
        .expect("full caller callable")
        .meaning;
    assert_eq!(open.meanings[callable], original.meanings[callable]);
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Unit))),
        Outcome::Done(Ok(Value::Unit))
    ));
    let report = ok(session, "open 4");
    let program = check::program(report.unit.as_ref().unwrap());
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("invoke open alias")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "op"
    );
    assert!(matches!(
        arguments.as_slice(),
        [Value::Int(3), Value::Int(4), Value::Record(_)]
    ));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

fn expanded_callable_budget_then_retry(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    budget: u64,
    label: &str,
) {
    use fipe::value::Reason;
    machine.set_budget(Some(budget));
    let outcome = machine.run(program);
    assert!(
        matches!(
            outcome,
            Outcome::Done(Err(fipe::vm::Fault {
                reason: Reason::Budget,
                ..
            }))
        ),
        "must fail before {label}: {outcome:?}"
    );
    machine.set_budget(None);
    let Outcome::Request(Request::Call { declaration, .. }) =
        machine.run(program)
    else {
        panic!("healthy retry")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        label
    );
    let reply = if label == "op" {
        Value::Int(7)
    } else {
        Value::Unit
    };
    assert!(matches!(
        machine.reply(program, Reply::Value(Ok(reply))),
        Outcome::Done(Ok(_))
    ));
}

fn expanded_callable_depth_boundary(
    session: &Session,
    depth: usize,
) -> Session {
    let mut boundary = session.clone();
    for index in depth..fipe::parse::MAX_NESTING {
        let text = format!("x{} = host.grow x{index}", index + 1);
        let report = done(boundary.line(&text));
        if index + 1 == fipe::parse::MAX_NESTING {
            assert!(report.unit.is_none());
            assert!(matches!(
                report.diagnostics.as_slice(),
                [Diagnostic::Type(fipe::infer::Error {
                    reason: fipe::infer::Reason::TypeDepth,
                    ..
                })]
            ));
        } else {
            assert_eq!(report.diagnostics, [], "boundary setup: {text}");
            assert!(report.unit.is_some());
        }
    }
    boundary
}

fn expanded_callable_factory(session: &mut Session, machine: &mut Machine) {
    let report = ok(session, "factory: () -> Small -> Integer -> Integer = _ => f\nhost.save factory");
    let program = check::program(report.unit.as_ref().unwrap());
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("outer factory")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "save"
    );
    let [Value::Function(factory)] = arguments.as_slice() else {
        panic!("actual outer factory")
    };
    let joined = machine.program().expect("joined factory program");
    let arity = joined.bodies[factory.body].arity;
    assert_eq!(arity, 1);
    assert!(factory.guards.iter().any(|guard| guard.spot >= arity));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Unit))),
        Outcome::Done(Ok(Value::Unit))
    ));
}

#[test]
fn receiver_adapter_expanded_callable_copy_is_budgeted_at_each_transition() {
    const DEPTH: usize = fipe::parse::MAX_NESTING - 4;

    let (mut shallow, mut sm) = expanded_callable_setup(0);
    // Three original protocol arrows plus nominal M leave this many
    // nested Vec arguments inside the checked language depth boundary.
    let (mut deep, mut dm) = expanded_callable_setup(DEPTH);
    let _boundary = expanded_callable_depth_boundary(&deep, DEPTH);
    let creation = format!("f = get x{DEPTH}\nhost.save f");
    // Setup runs are unbounded and finish before each isolated measured run.
    for (small, large, filled, guarded) in [
        ("f = get x0\nhost.save f", creation.as_str(), 1, false),
        (
            "g = apply_one f 3\nhost.save g",
            "g = apply_one f 3\nhost.save g",
            2,
            false,
        ),
        (
            "guarded: Small -> Integer -> Integer = f\nhost.save guarded",
            "guarded: Small -> Integer -> Integer = f\nhost.save guarded",
            1,
            true,
        ),
    ] {
        let (_, low) = expanded_callable_capture(
            &mut shallow,
            &mut sm,
            small,
            0,
            filled,
            guarded,
        );
        let (program, high) = expanded_callable_capture(
            &mut deep, &mut dm, large, DEPTH, filled, guarded,
        );
        assert!(
            high > low + DEPTH as u64,
            "deep C transition must be charged: {low}/{high}"
        );
        expanded_callable_budget_then_retry(&mut dm, &program, low, "save");
        if filled == 1 && !guarded {
            expanded_callable_open_alias(&mut shallow, &mut sm);
            expanded_callable_open_alias(&mut deep, &mut dm);
        }
    }
    // Observe the actual outer closure before calling it: its guard is
    // beyond its one raw formal, so the later transfer cannot be confused
    // with merely entering the returned function at the call site.
    for (session, machine) in [(&mut shallow, &mut sm), (&mut deep, &mut dm)] {
        expanded_callable_factory(session, machine);
    }
    let (_, low) = expanded_callable_capture(
        &mut shallow,
        &mut sm,
        "transferred = factory ()\nhost.save transferred",
        0,
        1,
        true,
    );
    let (program, high) = expanded_callable_capture(
        &mut deep,
        &mut dm,
        "transferred = factory ()\nhost.save transferred",
        DEPTH,
        1,
        true,
    );
    assert!(
        high > low + DEPTH as u64,
        "beyond-guard transfer must charge C: {low}/{high}"
    );
    expanded_callable_budget_then_retry(&mut dm, &program, low, "save");

    let mut costs = Vec::new();
    let mut deep_program = None;
    for (session, machine) in [(&mut shallow, &mut sm), (&mut deep, &mut dm)] {
        let report = ok(session, "transferred 3 4");
        let program = check::program(report.unit.as_ref().unwrap());
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("full invocation")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "op"
        );
        assert!(matches!(
            arguments.as_slice(),
            [Value::Int(3), Value::Int(4), Value::Record(_)]
        ));
        costs.push(machine.charged());
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        deep_program = Some(program);
    }
    assert!(costs[1] > costs[0] + DEPTH as u64);
    expanded_callable_budget_then_retry(
        &mut dm,
        &deep_program.unwrap(),
        costs[0],
        "op",
    );
}
