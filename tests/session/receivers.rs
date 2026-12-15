//! Member owners, receiver adapters and bound callable lifetimes.

use super::*;

const OWNER_MEMBERS: &str="impl W<a> { probe: () -> Integer = _ => { x: a = csv.get ()\n1 }, call: Self -> Integer = self => Self.probe () }";
fn owner_declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("csv", "pub get: () -> a").unwrap();
    declarations
}
fn owner_answer(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    reply: Value,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(program)
    else {
        panic!("owner get request")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "get"
    );
    assert_eq!(arguments, [Value::Unit]);
    machine.reply(program, Reply::Value(Ok(reply)))
}

#[test]
fn owner_member_survives_accepted_lines_clone_withdraw_and_redefinition() {
    let mut session = Session::new(owner_declarations());
    let mut machine = Machine::new(Some(100_000));
    for source in ["use csv", "type W<T> { value: T }", OWNER_MEMBERS] {
        run_recovery_line(&mut session, &mut machine, source);
    }
    let report = ok(&mut session, "x: W<Integer> = W 1");
    assert!(report.accepted.is_some());
    assert!(matches!(
        machine.run(&check::program(report.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Unit))
    ));
    let mut cloned = session.clone();
    let report = ok(&mut session, "x.call");
    let call = report.accepted.unwrap();
    let program = check::program(report.unit.as_ref().unwrap());
    assert!(matches!(
        owner_answer(&mut machine, &program, Value::text("wrong")),
        Outcome::Done(Err(fipe::vm::Fault {
            reason: fipe::value::Reason::Host(_),
            ..
        }))
    ));
    machine.withdraw(&session.withdraw(call).unwrap());
    run_recovery_line(&mut session, &mut machine, "x: W<String> = W \"new\"");
    let report = ok(&mut session, "x.call");
    let program = check::program(report.unit.as_ref().unwrap());
    assert!(matches!(
        owner_answer(&mut machine, &program, Value::text("right")),
        Outcome::Done(Ok(Value::Int(1)))
    ));
    let report = done(cloned.query("v: W<Integer> = W 1\nv.call"));
    assert_eq!(report.diagnostics, []);
    let program = check::program(report.unit.as_ref().unwrap());
    let mut clone_machine = Machine::new(Some(100_000));
    assert!(matches!(
        owner_answer(&mut clone_machine, &program, Value::text("wrong")),
        Outcome::Done(Err(fipe::vm::Fault {
            reason: fipe::value::Reason::Host(_),
            ..
        }))
    ));
}

#[test]
fn owner_member_import_uses_the_same_file_scheme_and_owner() {
    let mut session = Session::new(owner_declarations());
    let file="use csv\npub type W<T> { pub value: T }\nimpl W<a> { pub probe: () -> Integer = _ => { x: a = csv.get ()\n1 }, pub call: Self -> Integer = self => Self.probe () }";
    assert!(
        matches!(session.line("use foreign\nx: foreign.W<Integer> = foreign.W 1\nx.call"),Outcome::Request(Request::File{stem})if stem=="foreign")
    );
    let report = done(session.reply(Reply::File(Some(file.into()))));
    assert_eq!(report.diagnostics, []);
    let program = check::program(report.unit.as_ref().unwrap());
    for wrong in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        let result = owner_answer(
            &mut machine,
            &program,
            if wrong {
                Value::text("wrong")
            } else {
                Value::Int(7)
            },
        );
        if wrong {
            assert!(
                matches!(
                    result,
                    Outcome::Done(Err(fipe::vm::Fault {
                        reason: fipe::value::Reason::Host(_),
                        ..
                    }))
                ),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(result, Outcome::Done(Ok(Value::Int(1)))),
                "{result:?}"
            );
        }
    }
}

#[test]
fn receiver_adapter_old_alias_survives_repeated_withdrawal_and_row_reuse() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub load: () -> ((Integer -> Integer -> Integer) * ())",
        )
        .unwrap();
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(Some(100_000));
    run_recovery_line(&mut session, &mut machine, "use host");
    run_recovery_line(&mut session, &mut machine, "type M { n: Integer }");
    let report = ok(
        &mut session,
        "impl M { op = a b self => self.n + a * 10 + b }\n(M 2).op",
    );
    let mut implementation = report.accepted.unwrap();
    let Outcome::Done(Ok(old @ Value::Function(_))) =
        machine.run(&check::program(report.unit.as_ref().unwrap()))
    else {
        panic!("old partial")
    };
    for extra in [100, 200] {
        machine.withdraw(&session.withdraw(implementation).unwrap());
        let report = ok(&mut session, &format!("impl M {{ op = a b self => self.n + a * 10 + b + {extra} }}\n(f, ignored) = host.load ()\n((M 2).op 3 4, f 3 4)"));
        implementation = report.accepted.unwrap();
        let program = check::program(report.unit.as_ref().unwrap());
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("load")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "load"
        );
        assert_eq!(arguments, [Value::Unit]);
        let Outcome::Done(Ok(Value::Tuple(values))) = machine.reply(
            &program,
            fipe::embed::Reply::Value(Ok(Value::Tuple(std::rc::Rc::new(
                vec![old.clone(), Value::Unit],
            )))),
        ) else {
            panic!("new and old results")
        };
        assert_eq!(values.as_slice(), [Value::Int(36 + extra), Value::Int(36)]);
    }
}

#[test]
fn bound_member_witnesses_follow_later_session_calls_and_withdrawal() {
    let mut declarations = Declarations::new();
    declarations.module("host", "pub get: () -> a").unwrap();
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(Some(100_000));
    let setup=ok(&mut session,"use host\ntype W<T> { value: T }\nimpl W<a> { op: Self -> a = self => host.get () }\nget = w => w.op");
    let program = check::program(setup.unit.as_ref().unwrap());
    assert!(matches!(machine.run(&program), Outcome::Done(Ok(_))));
    let mut fork = session.clone();
    let cloned = ok(&mut fork, "get (W 1)");
    let fork_program = check::program(cloned.unit.as_ref().unwrap());
    assert!(!std::rc::Rc::ptr_eq(&program.tables, &fork_program.tables));
    let mut fork_machine = Machine::new(Some(100_000));
    assert!(matches!(
        fork_machine.run(&fork_program),
        Outcome::Request(Request::Call { .. })
    ));
    assert!(matches!(
        fork_machine.reply(&fork_program, Reply::Value(Ok(Value::Int(9)))),
        Outcome::Done(Ok(Value::Int(9)))
    ));
    for (source, value) in [
        ("get (W 1)", Value::Int(7)),
        ("get (W \"x\")", Value::text("ok")),
        ("get (W 2)", Value::Int(8)),
    ] {
        let report = ok(&mut session, source);
        let program = check::program(report.unit.as_ref().unwrap());
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("expected get")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments, [Value::Unit]);
        assert!(
            matches!(machine.reply(&program,Reply::Value(Ok(value.clone()))),Outcome::Done(Ok(actual)) if actual==value)
        );
        let withdrawn = session.withdraw(report.accepted.unwrap()).unwrap();
        machine.withdraw(&withdrawn);
    }
}

#[test]
fn receiver_adapter_stored_callable_resolves_weak_session_result_on_later_call()
{
    for reply in [Value::Int(7), Value::text("wrong")] {
        let mut declarations = Declarations::new();
        declarations.module("host", "pub type M { pub n: Integer }\npub save: a -> ()\nimpl M { op: Integer -> Integer -> (self: Self) -> a }").unwrap();
        let mut session = Session::new(declarations);
        let mut machine = Machine::new(Some(100_000));
        run_recovery_line(
            &mut session,
            &mut machine,
            "use host\npartial = m => m.op",
        );
        // No result annotation here: the stored method really precedes its
        // later Integer constraint and keeps a Session witness, not Integer.
        let stored =
            ok(&mut session, "[f] = [partial (host.M 7)]\nhost.save f");
        assert!(
            !stored.typed.as_ref().unwrap().session_variables.is_empty(),
            "pattern binding must actually weaken the stored result"
        );
        let program = check::program(stored.unit.as_ref().unwrap());
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("save")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "save"
        );
        let [Value::Function(function)] = arguments.as_slice() else {
            panic!("stored callable")
        };
        assert_eq!(function.filled.len(), 1);
        let original_receiver = function.filled[0].clone();
        let mut pending =
            vec![function.meanings.last().expect("full callable witness")];
        let mut weak = Vec::new();
        while let Some(ty) = pending.pop() {
            match ty {
                fipe::hir::Type::Session(slot) => weak.push(*slot),
                fipe::hir::Type::Function { parameter, result } => {
                    pending.push(parameter);
                    pending.push(result);
                }
                _ => (),
            }
        }
        assert_eq!(
            weak.len(),
            1,
            "must observe actual unresolved stored result"
        );
        let slot = weak[0];
        assert!(program.tables.borrow().session_meanings[slot].is_none());
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(Value::Unit))),
            Outcome::Done(Ok(Value::Unit))
        ));

        let later = ok(&mut session, "x: Integer = f 3 4\nx");
        let program = check::program(later.unit.as_ref().unwrap());
        let tables = program.tables.borrow();
        let Some(fipe::hir::Type::Meaning { index, arguments }) =
            &tables.session_meanings[slot]
        else {
            panic!("settled result")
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
            panic!("op")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "op"
        );
        assert_eq!(
            arguments,
            [Value::Int(3), Value::Int(4), original_receiver]
        );
        let outcome = machine.reply(&program, Reply::Value(Ok(reply.clone())));
        if reply == Value::Int(7) {
            assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(7)))));
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(ref message), .. })) if message.contains("Integer")),
                "{outcome:?}"
            );
        }
    }
}

#[test]
fn receiver_locator_keeps_live_bound_reads_and_discards_removed_rows_before_reuse(
) {
    let mut session = Session::new(Declarations::new());
    let mut machine = Machine::new(Some(100_000));
    run_recovery_line(&mut session, &mut machine, "type M { n: Integer }");
    run_recovery_line(
        &mut session,
        &mut machine,
        "impl M { op = a b self => self.n + a * 10 + b }",
    );
    run_recovery_line(
        &mut session,
        &mut machine,
        "make = x => (_ => x.op 3 4)\nlater = make (M 2)",
    );
    let Value::Function(saved) =
        run_recovery_line(&mut session, &mut machine, "later")
    else {
        panic!("actual retained generic callable")
    };
    let joined = machine.program().expect("joined saved body");
    assert!(joined.bodies[saved.body].blocks.iter().any(|block| matches!(
        &block.terminator,
        fipe::mir::Terminator::Call { callee: fipe::mir::Callee::Dispatch { witness: fipe::mir::Witness::Value(receiver), .. }, args, .. }
            if args.as_slice() == [*receiver]
    )), "saved callable must perform a new receiver-only bound read on invocation");
    let tail = ok(&mut session,
        "type Gone { n: Integer }\nimpl Gone { op = a b self => self.n + a * 10 + b + 1000 }\nmake (Gone 1)");
    let mut token = tail.accepted.unwrap();
    let program = check::program(tail.unit.as_ref().unwrap());
    assert!(matches!(
        machine.run(&program),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    for extra in [100, 200] {
        let (live, removed) = {
            let joined = machine.program().unwrap();
            let tables = joined.tables.borrow();
            let meaning = |label: &str| {
                tables
                    .meanings
                    .iter()
                    .position(|meaning| meaning.label == label)
                    .unwrap()
            };
            let m = meaning("M");
            let gone = meaning("Gone");
            let matching = |index| {
                joined.receiver_adapters.iter().filter(|adapter| matches!(
                &tables.dispatch[adapter.member].rows[adapter.row].receiver,
                fipe::hir::Type::Meaning { index: actual, .. } if *actual == index
            )).cloned().collect::<Vec<_>>()
            };
            (matching(m), matching(gone))
        };
        assert!(
            !live.is_empty() && !removed.is_empty(),
            "both live and withdrawn creation locators are real"
        );
        let withdrawn = session.withdraw(token).expect("latest tail");
        machine.withdraw(&withdrawn);
        let joined = machine.program().unwrap();
        assert!(
            live.iter()
                .all(|adapter| joined.receiver_adapters.contains(adapter)),
            "live prefix creation locators must survive for the retained body"
        );
        assert!(
            removed.iter().all(|adapter| !joined
                .receiver_adapters
                .iter()
                .any(|current| current.member == adapter.member
                    && current.row == adapter.row)),
            "removed locators must disappear before row indices can be reused"
        );
        let report = ok(&mut session, &format!(
            "type Gone {{ n: Integer }}\nimpl Gone {{ op = a b self => self.n + a * 10 + b + {extra} }}\n(later (), (make (Gone 1)) ())"));
        token = report.accepted.unwrap();
        let program = check::program(report.unit.as_ref().unwrap());
        assert!(removed.iter().any(|old| program.receiver_adapters.iter().any(|new| old.member == new.member && old.row == new.row)), "the replacement must actually reuse a removed locator's row position");
        assert_eq!(
            machine.run(&program),
            Outcome::Done(Ok(Value::Tuple(std::rc::Rc::new(vec![
                Value::Int(36),
                Value::Int(35 + extra)
            ]))))
        );
    }
}
