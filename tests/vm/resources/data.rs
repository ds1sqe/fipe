//! Data restrictions on resource aliases and typed function captures.
use super::*;

#[test]
fn resource_cannot_hide_in_opaque_data() {
    let program = program(
        "pub type resource Table\npub open: Table\npub data: Packet",
        "use csv\nx=csv.open\ncsv.data",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(alias.clone()))),
        Outcome::Request(_)
    ));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::seq(vec![alias])))),
        Outcome::Done(Err(_))
    ));
}
#[test]
fn resource_typed_functions_may_capture_aliases_but_data_cannot() {
    for (declaration, valid) in [
        ("pub result: () -> ((() -> Integer) * ())", true),
        ("pub result: () -> Packet", false),
    ] {
        let program = program(
            &format!("pub type resource Table\npub open: Table\n{declaration}"),
            "use csv\nx=csv.open\ncsv.result ()",
        );
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let alias = ResourceDomain::new().issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"entry"[..]),
        );
        assert!(matches!(
            machine.reply(&program, Reply::Value(Ok(alias.clone()))),
            Outcome::Request(_)
        ));
        let closure = Value::Function(Rc::new(fipe::value::Closure {
            body: 0,
            captures: vec![alias],
            meanings: vec![],
            filled: vec![],
            guards: vec![],
        }));
        let returned = if valid {
            Value::Tuple(Rc::new(vec![closure, Value::Unit]))
        } else {
            closure
        };
        let Outcome::Done(result) =
            machine.reply(&program, Reply::Value(Ok(returned)))
        else {
            panic!("terminal")
        };
        assert_eq!(result.is_ok(), valid);
    }
}

#[test]
fn resource_alias_survives_a_generic_closure_and_open_function_guard() {
    let program=program("pub type resource Rd<T>\npub open: Rd<Integer>\npub fresh: () -> Rd<a>\npub choose: () -> Bool","use csv\nmake: csv.Rd<a> -> (U8 -> Integer) = x=>(n=>{ ignored=if csv.choose () { csv.fresh () } else { x }\n n })\nf = make csv.open\ng = n => map f [n]\ng 3");
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, Reply::Value(Ok(alias.clone())))
    else {
        panic!("guarded body choice")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "choose"
    );
    assert_eq!(arguments, [Value::Unit]);
    let no = fipe::value::Prelude::new(&program.tables.borrow()).bool(false);
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(no))),
        Outcome::Done(Ok(Value::Seq(values))) if *values == vec![Value::Int(3)]
    ));
    let (_, Value::Function(guarded)) = machine
        .globals()
        .find(|(index, _)| {
            program.tables.borrow().definitions[*index].label == "f"
        })
        .expect("stored guarded function")
    else {
        panic!("function")
    };
    assert!(
        !guarded.meanings.is_empty(),
        "must exercise actual materialized generic witnesses"
    );
    assert!(
        guarded
            .captures
            .iter()
            .chain(&guarded.filled)
            .any(|value| *value == alias),
        "must retain the issued alias"
    );
    let invalid = self::program("pub type resource Rd<T>\npub open: Rd<Integer>\npub fresh: () -> Rd<a>\npub choose: () -> Bool", "use csv\nmake: csv.Rd<a> -> (U8 -> Integer) = x=>(n=>{ ignored=if csv.choose () { csv.fresh () } else { x }\n n })\nf = make csv.open\ng = n => map f [n]\ng 300");
    let mut rejected = Machine::new(None);
    assert!(matches!(rejected.run(&invalid), Outcome::Request(_)));
    let alias = ResourceDomain::new().issue(
        &rejected.pending_resource_type().unwrap(),
        Rc::from(&b"guard-negative"[..]),
    );
    let Outcome::Done(Err(fipe::vm::Fault {
        reason: fipe::value::Reason::Failed { entry, value },
        ..
    })) = rejected.reply(&invalid, Reply::Value(Ok(alias)))
    else {
        panic!("open guard must reject before choose callback")
    };
    assert_eq!(value, "300");
    assert!(invalid.tables.borrow().entries[entry]
        .label
        .starts_with("U8 ->"));
}

#[test]
fn resource_typed_function_memo_does_not_suppress_data_only_capture_scan() {
    let program=program("pub type resource Table\npub open: Table\npub result: () -> ((() -> Integer) * Packet)","use csv\nx=csv.open\ncsv.result ()");
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(alias.clone()))),
        Outcome::Request(_)
    ));
    let function = Value::Function(Rc::new(fipe::value::Closure {
        body: 0,
        captures: vec![alias],
        meanings: vec![],
        filled: vec![],
        guards: vec![],
    }));
    assert!(matches!(
        machine.reply(
            &program,
            Reply::Value(Ok(Value::Tuple(Rc::new(vec![
                function.clone(),
                function
            ]))))
        ),
        Outcome::Done(Err(_))
    ));
}
#[test]
fn resource_free_unfixed_session_result_rejects_foreign_carrier_but_admits_data(
) {
    let producer = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut issuing = Machine::new(None);
    assert!(matches!(issuing.run(&producer), Outcome::Request(_)));
    let alias = ResourceDomain::new().issue(
        &issuing.pending_resource_type().unwrap(),
        Rc::from(&b"foreign-entry"[..]),
    );
    assert!(issuing.abandon());
    for (value, valid) in [(Value::Int(7), true), (alias, false)] {
        let mut host = Declarations::new();
        host.commands("pub unknown: a").unwrap();
        let mut session = fipe::session::Session::new(host);
        let consumer = session_program(&mut session, "[x]=[unknown]\nx");
        assert!(!consumer.tables.borrow().has_resources);
        let mut actual_unfixed_host_result = false;
        for body in &consumer.bodies {
            for block in &body.blocks {
                if let fipe::mir::Terminator::Call {
                    callee: fipe::mir::Callee::Host(_),
                    dest,
                    ..
                } = &block.terminator
                {
                    if let hir::Type::Session(slot) = body.locals[*dest].ty {
                        assert!(consumer.tables.borrow().session_meanings
                            [slot]
                            .is_none());
                        actual_unfixed_host_result = true;
                    }
                }
            }
        }
        assert!(
            actual_unfixed_host_result,
            "fixture must exercise the unresolved Session admission branch"
        );
        let mut machine = Machine::new(None);
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.run(&consumer)
        else {
            panic!("unknown result request")
        };
        assert_eq!(
            consumer.tables.borrow().declarations[declaration].label,
            "unknown"
        );
        let Outcome::Done(result) =
            machine.reply(&consumer, Reply::Value(Ok(value)))
        else {
            panic!("consumer terminal")
        };
        assert_eq!(result.is_ok(), valid);
        if valid {
            assert_eq!(result, Ok(Value::Int(7)));
        } else {
            assert!(matches!(
                result,
                Err(fipe::vm::Fault {
                    reason: fipe::value::Reason::Host(_),
                    ..
                })
            ));
        }
    }
}

#[test]
fn resource_data_constructor_rejects_hidden_aliases_without_taking_payload_ownership(
) {
    use fipe::value::Packed;
    let program = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let reference = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    for filled in [false, true] {
        let payload = Value::Function(Rc::new(fipe::value::Closure {
            body: usize::MAX,
            captures: if filled {
                vec![]
            } else {
                vec![reference.clone()]
            },
            meanings: vec![],
            filled: if filled {
                vec![reference.clone()]
            } else {
                vec![]
            },
            guards: vec![],
        }));
        let mut source = fipe::hir::Type::Unit;
        let mut target = fipe::hir::Type::Unit;
        for _ in 0..4096 {
            source = fipe::hir::Type::Not(Box::new(source));
            target = fipe::hir::Type::Not(Box::new(target));
        }
        assert!(Packed::from_data(source, target, &payload).is_none());
        let Value::Function(retained) = payload else {
            unreachable!()
        };
        assert_eq!(
            if filled {
                &retained.filled[0]
            } else {
                &retained.captures[0]
            },
            &reference
        );
    }
    assert!(Packed::from_data(
        fipe::hir::Type::Unit,
        fipe::hir::Type::Unit,
        &Value::Int(7)
    )
    .is_some());
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(reference))),
        Outcome::Done(Ok(Value::Resource(_)))
    ));
}

// Reuse that file's public program/ResourceDomain/Reply/Value/Rc imports.
fn ordinary_frozen_request_label(
    program: &fipe::mir::Program,
    outcome: &Outcome<Result<Value, fipe::vm::Fault>>,
    expected: &str,
) {
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        outcome
    else {
        panic!("a Host request, not {outcome:?}")
    };
    assert_eq!(
        program.tables.borrow().declarations[*declaration].label,
        expected
    );
}

fn ordinary_frozen_late_token(
    program: &fipe::mir::Program,
    label: &str,
) -> Value {
    {
        let mut tables = program.tables.borrow_mut();
        let token = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Token")
            .unwrap();
        assert!(!tables.meanings[token].resource);
        assert!(tables.meanings[token].constructors.is_empty());
        tables.meanings[token].resource = true;
        tables.has_resources = true;
    }
    // The SAME checked program now captures a resource result in a second Machine.
    let mut producer = Machine::new(None);
    ordinary_frozen_request_label(program, &producer.run(program), label);
    let witness = producer
        .pending_resource_type()
        .expect("new result is marked");
    let alias =
        ResourceDomain::new().issue(&witness, Rc::from(&b"late-token"[..]));
    assert!(producer.abandon());
    alias
}

#[test]
fn ordinary_frozen_opaque_keeps_its_data_policy_after_live_resource_marking() {
    for kind in 0..4 {
        let program =
            program("pub type Token\npub get: Token", "use csv\ncsv.get");
        assert!(!program.tables.borrow().has_resources);
        let mut consumer = Machine::new(None);
        ordinary_frozen_request_label(&program, &consumer.run(&program), "get");
        assert_eq!(
            consumer.pending_resource_type(),
            Err(ResourceError::NotResourceResult)
        );
        let alias = ordinary_frozen_late_token(&program, "get");
        assert_eq!(
            consumer.pending_resource_type(),
            Err(ResourceError::NotResourceResult)
        );
        let reply = match kind {
            0 => alias,
            1 | 2 => Value::Function(Rc::new(fipe::value::Closure {
                body: program.main,
                captures: if kind == 1 {
                    vec![alias.clone()]
                } else {
                    vec![]
                },
                meanings: vec![],
                filled: if kind == 2 { vec![alias] } else { vec![] },
                guards: vec![],
            })),
            _ => Value::Int(7),
        };
        let outcome = consumer.reply(&program, Reply::Value(Ok(reply)));
        if kind == 3 {
            assert_eq!(outcome, Outcome::Done(Ok(Value::Int(7))));
        } else {
            assert!(
                matches!(
                    outcome,
                    Outcome::Done(Err(fipe::vm::Fault {
                        reason: fipe::value::Reason::Host(_),
                        ..
                    }))
                ),
                "opaque case {kind}: {outcome:?}"
            );
        }
    }
}

#[test]
fn ordinary_frozen_explicit_function_position_still_accepts_genuine_alias_capture(
) {
    let program=program(
        "pub type Token\npub token: Token\npub result: () -> ((() -> Integer) * ())",
        "use csv\nx=csv.token\ncsv.result ()",
    );
    assert!(!program.tables.borrow().has_resources);
    let mut consumer = Machine::new(None);
    ordinary_frozen_request_label(&program, &consumer.run(&program), "token");
    ordinary_frozen_request_label(
        &program,
        &consumer.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        "result",
    );
    let alias = ordinary_frozen_late_token(&program, "token");
    let function = Value::Function(Rc::new(fipe::value::Closure {
        body: program.main,
        captures: vec![alias],
        meanings: vec![],
        filled: vec![],
        guards: vec![],
    }));
    let value = Value::Tuple(Rc::new(vec![function, Value::Unit]));
    assert_eq!(
        consumer.reply(&program, Reply::Value(Ok(value.clone()))),
        Outcome::Done(Ok(value))
    );
    // Function receipt is deliberately kind-opaque. Do not call this artificial
    // opaque callback or infer its body/capture signature from its receipt.
    // Existing retired-alias checked-function invocation regression stays unchanged.
}
