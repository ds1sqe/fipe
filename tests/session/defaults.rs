//! Default bindings and witnesses across retries, clones and withdrawal.

use super::*;

#[test]
fn a_default_names_an_earlier_line() {
    let mut session = Session::new(host());
    ok(&mut session, "k = 5");
    ok(&mut session, "f = (m = k) => m");
    assert_eq!(query(&mut session, "x = f"), "Integer");
    ok(
        &mut session,
        "type R { a: Integer = k, b: Integer = (a + k) }",
    );
    assert_eq!(query(&mut session, "r = R"), "R");
    ok(&mut session, "id = v => v");
    ok(&mut session, "g = (n = (id 1)) => n");
    assert_eq!(query(&mut session, "y = g"), "Integer");
}

#[test]
fn host_default_late_writes_survive_failed_line_then_healthy_retry_and_clone() {
    let mut declarations = Declarations::new();
    declarations.module("probe", "pub type Box { pub n: Integer }\npub type A { pub n: Integer }\nimpl A { f: () -> (Integer * Integer) = _ => (entry 7, entry 8), g = x => Box x }\npub entry: (seed: Integer) -> (n: Integer = (A.g seed).n) -> Integer").expect("late default header");
    let mut session = Session::new(declarations);
    let imported = ok(&mut session, "use probe");
    let import_program =
        check::program(imported.unit.as_ref().expect("import Unit"));
    let mut control = session.clone();
    let before: Vec<_> = session.lines().map(String::from).collect();
    let rejected = done(session.line("bad: Bool = probe.A.f ()"));
    assert!(!rejected.diagnostics.is_empty());
    assert!(rejected.accepted.is_none());
    assert!(rejected.unit.is_none());
    assert_eq!(
        session.lines().map(String::from).collect::<Vec<_>>(),
        before
    );
    for candidate in [&mut session, &mut control] {
        let mut machine = Machine::new(Some(100_000));
        assert!(matches!(
            machine.run(&import_program),
            Outcome::Done(Ok(Value::Unit))
        ));
        let healthy = ok(candidate, "probe.A.f ()");
        assert!(healthy.accepted.is_some());
        let program =
            check::program(healthy.unit.as_ref().expect("healthy Unit"));
        let mut outcome = machine.run(&program);
        for value in [7, 8] {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("entry after rollback: {outcome:?}")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "entry"
            );
            assert_eq!(arguments, vec![Value::Int(value), Value::Int(value)]);
            outcome =
                machine.reply(&program, Reply::Value(Ok(Value::Int(value))));
        }
        assert!(
            matches!(outcome, Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice() == [Value::Int(7), Value::Int(8)])
        );
    }
}

#[test]
fn default_replay_witnesses_survive_session_clone_and_withdrawal() {
    let mut declarations = Declarations::new();
    declarations.module("host", "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, pub result: T = w.op }\npub after: Integer -> Integer\n").unwrap();
    let mut session = Session::new(declarations);
    let setup = ok(&mut session, "use host\nmake = w => host.R { w: w }");
    let setup_program = check::program(setup.unit.as_ref().unwrap());
    for mut branch in [session.clone(), session] {
        let mut machine = Machine::new(Some(100_000));
        assert!(matches!(machine.run(&setup_program), Outcome::Done(Ok(_))));
        for valid in [true, false, true] {
            let report =
                ok(&mut branch, "r = make (host.W 1)\nhost.after r.result");
            let program = check::program(report.unit.as_ref().unwrap());
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = machine.run(&program)
            else {
                panic!("get request")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "get"
            );
            assert_eq!(arguments, [Value::Unit]);
            let result = machine.reply(
                &program,
                Reply::Value(Ok(if valid {
                    Value::Int(7)
                } else {
                    Value::text("wrong")
                })),
            );
            if valid {
                let Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    ..
                }) = result
                else {
                    panic!("after request: {result:?}")
                };
                assert_eq!(
                    program.tables.borrow().declarations[declaration].label,
                    "after"
                );
                assert_eq!(arguments, [Value::Int(7)]);
                assert_eq!(
                    machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                    Outcome::Done(Ok(Value::Int(7)))
                );
            } else {
                assert!(
                    matches!(result, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(ref message), .. })) if message.contains("Integer")),
                    "wrong reply before after: {result:?}"
                );
            }
            let removed = branch.withdraw(report.accepted.unwrap()).unwrap();
            machine.withdraw(&removed);
        }
    }
}

fn assert_unfixed_default_callable(
    function: &fipe::value::Closure,
    calls: &[(fipe::hir::Type, Vec<fipe::hir::Type>)],
    result_template: &fipe::hir::Type,
    stored_program: &fipe::mir::Program,
) -> (usize, std::collections::BTreeSet<usize>) {
    use fipe::hir::Type as IrType;
    let mut pending: Vec<_> = function.meanings.iter().collect();
    for (destination, meanings) in calls {
        pending.push(destination);
        pending.extend(meanings);
    }
    let mut weak = std::collections::BTreeSet::new();
    while let Some(ty) = pending.pop() {
        match ty {
            IrType::Session(slot) => {
                weak.insert(*slot);
            }
            IrType::Meaning { arguments, .. }
            | IrType::Tuple(arguments)
            | IrType::Packed(arguments)
            | IrType::All(arguments)
            | IrType::Sum(arguments) => pending.extend(arguments),
            IrType::Function { parameter, result } => {
                pending.push(parameter);
                pending.push(result);
            }
            IrType::Array { element, length } => {
                pending.push(element);
                pending.push(length);
            }
            IrType::Not(inner) => pending.push(inner),
            _ => (),
        }
    }
    assert_eq!(weak.len(), 1, "must observe one unresolved witness in the actual callable carrier, not merely an unused table slot");
    let slot = *weak.first().unwrap();
    assert_eq!(slot, 0);
    assert_eq!(result_template, &IrType::Session(slot));
    assert!(stored_program.tables.borrow().session_meanings[slot].is_none());
    (slot, weak)
}

fn exercise_default_session_fix(
    branch: &mut Session,
    machine: &mut Machine,
    original_function: &fipe::value::Closure,
    captured_meanings: &[fipe::hir::Type],
    calls: &[(fipe::hir::Type, Vec<fipe::hir::Type>)],
    slot: usize,
    healthy: bool,
) {
    use fipe::hir::Type as IrType;
    let later = ok(branch, "x: Integer = f ()\nhost.after x");
    let program = check::program(later.unit.as_ref().unwrap());
    let tables = program.tables.borrow();
    let Some(IrType::Meaning { index, arguments }) =
        &tables.session_meanings[slot]
    else {
        panic!("later legitimate result constraint fixes the captured Session slot")
    };
    assert_eq!(tables.meanings[*index].label, "Integer");
    assert!(arguments.is_empty());
    drop(tables);
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("get from the retained default callable")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "get"
    );
    assert_eq!(arguments, [Value::Unit]);
    let joined = machine
        .program()
        .expect("the saved callable's joined body survives fixing");
    let body = &joined.bodies[original_function.body];
    let current_calls: Vec<_> = body
        .blocks
        .iter()
        .filter_map(|block| match &block.terminator {
            fipe::mir::Terminator::Call {
                dest: 0, meanings, ..
            } => Some((body.locals[0].ty.clone(), meanings.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(current_calls.as_slice(), calls, "later fixing resolves the shared Session slot rather than rewriting the saved executable carrier");
    let result = machine.reply(
        &program,
        Reply::Value(Ok(if healthy {
            Value::Int(7)
        } else {
            Value::text("wrong")
        })),
    );
    if healthy {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = result
        else {
            panic!("after healthy reply: {result:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "after"
        );
        assert_eq!(arguments, [Value::Int(7)]);
        assert_eq!(
            machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
            Outcome::Done(Ok(Value::Int(7)))
        );
    } else {
        assert!(
            matches!(result, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(ref message), .. })) if message.contains("Integer")),
            "wrong reply refused before after: {result:?}"
        );
    }
    let removed = branch.withdraw(later.accepted.unwrap()).unwrap();
    machine.withdraw(&removed);
    let query = done(branch.query("f"));
    assert!(query.diagnostics.is_empty());
    assert!(
        query
            .unit
            .as_ref()
            .expect("the retained callable remains usable")
            .tables()
            .session_meanings[slot]
            .is_none(),
        "withdrawing the fixing line restores the unresolved witness"
    );
    assert_eq!(original_function.meanings.as_slice(), captured_meanings, "stored callable retains its original weak witness rather than being eagerly rewritten");
}

#[test]
fn default_callable_keeps_unfixed_session_witness_until_later_fix() {
    let mut declarations = Declarations::new();
    declarations.module("host", "pub type W<T> { pub value: T }\npub open: W<Integer> -> W<a>\npub get: () -> a\npub save: a -> ()\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, pub later: () -> T = (_ => w.op) }\npub after: Integer -> Integer\n").unwrap();
    let mut session = Session::new(declarations);
    let setup = ok(&mut session, "use host\nmake = w => host.R { w: w }");
    let setup_program = check::program(setup.unit.as_ref().unwrap());
    for mut branch in [session.clone(), session] {
        let mut machine = Machine::new(Some(100_000));
        assert!(matches!(machine.run(&setup_program), Outcome::Done(Ok(_))));
        let opened = ok(&mut branch, "[w] = [host.open (host.W 1)]");
        assert!(
            !opened.typed.as_ref().unwrap().session_variables.is_empty(),
            "the opened receiver really has an unresolved Session argument"
        );
        let open_program = check::program(opened.unit.as_ref().unwrap());
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&open_program)
        else {
            panic!("open")
        };
        assert_eq!(
            open_program.tables.borrow().declarations[declaration].label,
            "open"
        );
        let [original_receiver] = arguments.as_slice() else {
            panic!("one genuine checked receiver")
        };
        let original_receiver = original_receiver.clone();
        assert!(matches!(&original_receiver, Value::Record(_)));
        assert!(matches!(
            machine.reply(&open_program, Reply::Value(Ok(original_receiver))),
            Outcome::Done(Ok(_))
        ));

        let stored = ok(&mut branch, "[f] = [(make w).later]\nhost.save f");
        let stored_program = check::program(stored.unit.as_ref().unwrap());
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&stored_program)
        else {
            panic!("save default-produced callable")
        };
        assert_eq!(
            stored_program.tables.borrow().declarations[declaration].label,
            "save"
        );
        let [Value::Function(function)] = arguments.as_slice() else {
            panic!("actual default-produced function")
        };
        let original_function = std::rc::Rc::clone(function);
        let captured_meanings = original_function.meanings.clone();
        let joined = machine
            .program()
            .expect("authoritative saved callable body");
        let body = &joined.bodies[function.body];
        let result_template = body.locals[0].ty.clone();
        let calls: Vec<_> = body
            .blocks
            .iter()
            .filter_map(|block| match &block.terminator {
                fipe::mir::Terminator::Call {
                    dest: 0, meanings, ..
                } => Some((body.locals[0].ty.clone(), meanings.clone())),
                _ => None,
            })
            .collect();
        assert!(
            !calls.is_empty(),
            "the saved callable actually calls into its result destination"
        );
        let (slot, _weak) = assert_unfixed_default_callable(
            function,
            &calls,
            &result_template,
            &stored_program,
        );
        assert_eq!(
            machine.reply(&stored_program, Reply::Value(Ok(Value::Unit))),
            Outcome::Done(Ok(Value::Unit))
        );

        for healthy in [true, false, true] {
            exercise_default_session_fix(
                &mut branch,
                &mut machine,
                &original_function,
                &captured_meanings,
                &calls,
                slot,
                healthy,
            );
        }
    }
}

#[test]
fn prior_line_defaults_keep_binding_sites_across_shadow_clone_and_withdrawal() {
    // Session withdrawal retains only the latest undo, so independently
    // exercise evaluation under shadowing and withdrawal of that shadow.
    for evaluate_shadowed in [true, false] {
        let (mut session, mut machine) = recovery_session();
        run_recovery_line(
            &mut session,
            &mut machine,
            "type R { a: Integer = keep, b: Integer = (a + keep) }",
        );
        let shadow = ok(&mut session, "keep = 99");
        let token = shadow.accepted.unwrap();
        assert_eq!(
            machine.run(&check::program(shadow.unit.as_ref().unwrap())),
            Outcome::Done(Ok(Value::Unit))
        );
        if evaluate_shadowed {
            assert_eq!(
                run_recovery_line(&mut session, &mut machine, "(R).b"),
                Value::Int(14),
                "same-spelled shadow cannot change an older captured site"
            );
            continue;
        }
        let mut cloned = session.clone();
        for branch in [&mut session, &mut cloned] {
            let before = branch.source().to_owned();
            let report = done(branch.query("(R).b"));
            assert_eq!(report.diagnostics, []);
            assert!(
                report.unit.is_some(),
                "old declaration aliases remain available"
            );
            assert_eq!(branch.source(), before, "query cannot publish aliases");
        }
        assert!(cloned.withdraw(token).is_some());
        assert!(done(cloned.query("(R).b")).unit.is_some());
        let withdrawn = session.withdraw(token).unwrap();
        machine.withdraw(&withdrawn);
        assert_eq!(
            run_recovery_line(&mut session, &mut machine, "keep"),
            Value::Int(7)
        );
        assert_eq!(
            run_recovery_line(&mut session, &mut machine, "(R).b"),
            Value::Int(14)
        );
    }
}
