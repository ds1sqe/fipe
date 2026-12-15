//! Input and reply checks, budgets and pending calls during stepping.
use super::*;

#[test]
fn resource_input_uses_checked_identity_and_preserves_bad_arity_run() {
    let program = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    assert!(machine.run_with_input(&program, Value::Unit).is_err());
    let ty = machine.pending_resource_type().unwrap();
    let alias = ResourceDomain::new().issue(&ty, Rc::from(&b"entry"[..]));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(alias))),
        Outcome::Done(Ok(_))
    ));
}
#[test]
fn resource_work_budget_refuses_before_call_and_after_reply() {
    let program = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut unbounded = Machine::new(None);
    assert!(matches!(unbounded.run(&program), Outcome::Request(_)));
    let before = unbounded.charged();
    assert!(before > 1);
    let mut limited = Machine::new(Some(before - 1));
    assert!(matches!(
        limited.run(&program),
        Outcome::Done(Err(fipe::vm::Fault {
            reason: fipe::value::Reason::Budget,
            ..
        }))
    ));
    assert_eq!(limited.charged(), before - 1);
    let mut limited = Machine::new(Some(before + 1));
    assert!(matches!(limited.run(&program), Outcome::Request(_)));
    // The Host has already performed its effect by the time it returns a value.
    let alias = ResourceDomain::new().issue(
        &limited.pending_resource_type().unwrap(),
        Rc::from(&b"effect-already-done"[..]),
    );
    assert!(matches!(
        limited.reply(&program, Reply::Value(Ok(alias))),
        Outcome::Done(Err(fipe::vm::Fault {
            reason: fipe::value::Reason::Budget,
            ..
        }))
    ));
    assert_eq!(limited.charged(), before + 1);
}
#[test]
fn resource_reply_uses_frozen_fields_and_frozen_error_site() {
    let declarations="pub type resource Table\npub open: Table\npub type Box { pub value: Table }\npub boxed: Box";
    let program = program(declarations, "use csv\nx=csv.open\ncsv.boxed");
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
    let boxed = {
        let tables = program.tables.borrow();
        tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Box")
            .unwrap()
    };
    program.tables.borrow_mut().meanings[boxed].constructors[0].fields[0].ty =
        fipe::hir::Type::Unit;
    let value = Value::Record(Rc::new(fipe::value::Record {
        meaning: boxed,
        constructor: 0,
        fields: vec![alias],
    }));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(value))),
        Outcome::Done(Ok(_))
    ));

    let direct = program_for_frozen_site();
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&direct), Outcome::Request(_)));
    let source = "use csv\ncsv.open";
    let old = (
        fipe::token::Span {
            start: source.find("csv.open").unwrap(),
            end: source.len(),
        },
        direct
            .tables
            .borrow()
            .namespaces
            .iter()
            .position(|name| name == "main")
            .unwrap(),
    );
    {
        let mut tables = direct.tables.borrow_mut();
        for node in &mut tables.nodes {
            node.span = fipe::token::Span { start: 0, end: 0 };
        }
        for meaning in &mut tables.meanings {
            if meaning.label == "Table" {
                meaning.label = "changed-private-label".into();
            }
        }
    }
    let Outcome::Done(Err(fault)) =
        machine.reply(&direct, Reply::Value(Ok(Value::Int(4))))
    else {
        panic!("type mismatch")
    };
    assert_eq!((fault.span, fault.namespace), old);
    assert!(
        matches!(fault.reason,fipe::value::Reason::Host(ref message) if message.contains("Table")&&!message.contains("changed-private-label"))
    );
}
fn program_for_frozen_site() -> fipe::mir::Program {
    program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    )
}
fn resource_initial_reply_charge(
    calibration: &mut Machine,
    program: &fipe::mir::Program,
) -> u64 {
    calibration.begin(program);
    assert!(matches!(
        next_protocol_stop(calibration),
        fipe::vm::Stop::Request(_)
    ));
    assert!(calibration.abandon());
    calibration.begin(program);
    assert!(matches!(
        next_protocol_stop(calibration),
        fipe::vm::Stop::Request(_)
    ));
    let before = calibration.charged();
    assert!(calibration.abandon());
    before
}

#[test]
fn resource_stepped_reply_admits_exact_alias_and_refuses_before_later_effect() {
    let program = program(
        "pub type resource Table\npub open: Table\npub after: Table -> Integer",
        "use csv\nx=csv.open\ncsv.after x",
    );
    let mut calibration = Machine::new(None);
    let before = resource_initial_reply_charge(&mut calibration, &program);
    let foreign = self::program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let foreign_type =
        ResourceType::registered(&foreign.tables.borrow(), "csv", "Table")
            .unwrap();
    for case in ["healthy", "wrong-type", "scalar", "budget"] {
        let allowance = if case == "budget" {
            // Earlier cases may stamp ordinary result meanings. Measure the
            // current identity-cache state, not the earlier Table-only state.
            let mut current = Machine::new(None);
            current.begin(&program);
            let fipe::vm::Stop::Request(fipe::embed::Request::Call {
                declaration,
                ..
            }) = next_protocol_stop(&mut current)
            else {
                panic!("current-state open calibration")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "open"
            );
            let current_before = current.charged();
            assert!(current_before >= before);
            assert!(current.abandon());
            Some(current_before + 1)
        } else {
            None
        };
        let mut machine = Machine::new(allowance);
        machine.begin(&program);
        let fipe::vm::Stop::Request(fipe::embed::Request::Call {
            declaration,
            ..
        }) = next_protocol_stop(&mut machine)
        else {
            panic!("open request")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "open"
        );
        let ty = machine.pending_resource_type().unwrap();
        let value = match case {
            "wrong-type" => ResourceDomain::new()
                .issue(&foreign_type, Rc::from(&b"foreign"[..])),
            "scalar" => Value::Int(4),
            _ => ResourceDomain::new().issue(&ty, Rc::from(&b"entry"[..])),
        };
        let original = value.clone();
        machine.answer(Reply::Value(Ok(value)));
        let raw = machine.next_stop();
        if case == "healthy" {
            assert!(
                matches!(raw,fipe::vm::Stop::After(_,ref value) if *value==original)
            );
            let fipe::vm::Stop::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = next_protocol_stop(&mut machine)
            else {
                panic!("healthy sentinel")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments, [original]);
            machine.answer(Reply::Value(Ok(Value::Int(77))));
            assert!(matches!(
                next_protocol_stop(&mut machine),
                fipe::vm::Stop::Done(Ok(Value::Int(77)))
            ));
        } else {
            let fipe::vm::Stop::Done(Err(fault)) = raw else {
                panic!("no later effect")
            };
            if case == "budget" {
                assert_eq!(fault.reason, fipe::value::Reason::Budget);
                assert_eq!(machine.charged(), allowance.unwrap());
            } else {
                assert!(matches!(fault.reason, fipe::value::Reason::Host(_)));
            }
        }
    }
}
fn resource_input_program() -> fipe::mir::Program {
    let mut host = Declarations::new();
    host.module("csv","pub type resource Table\npub tick: Integer\npub inspect: Table -> Integer").unwrap();
    let files = [(
        "boot".into(),
        parse(lex("use csv\npub start=csv.tick")).unwrap(),
    )];
    let module=parse(lex("use csv\nuse boot\nf: csv.Table -> Integer = x => { ignored=boot.start\n csv.inspect x }\nf")).unwrap();
    let program = check::program(
        &check::check(&module, &host, &files, check::Options::default())
            .unwrap(),
    );
    assert!(
        !program.inits.is_empty(),
        "the fixture must execute a real file init"
    );
    program
}
fn resource_input_allowance(program: &fipe::mir::Program) -> u64 {
    // The first tick capture can stamp Integer. Warm that known identity once,
    // then measure the same cache state used by the finite ordinary control.
    let charge_to_tick = || {
        let mut calibration = Machine::new(None);
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = calibration.run(program)
        else {
            panic!("calibration init")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "tick"
        );
        let charged = calibration.charged();
        assert!(calibration.abandon());
        charged
    };
    charge_to_tick();
    let allowance = charge_to_tick();
    assert!(allowance > 0);
    let mut ordinary = Machine::new(Some(allowance));
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        ordinary.run(program)
    else {
        panic!("same finite budget must reach init without input admission")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "tick"
    );
    assert!(ordinary.abandon());
    allowance
}
#[test]
fn resource_direct_and_stepped_input_gate_module_init_and_preserve_alias() {
    let program = resource_input_program();
    let same =
        ResourceType::registered(&program.tables.borrow(), "csv", "Table")
            .unwrap();
    let other = resource_input_program();
    let foreign =
        ResourceType::registered(&other.tables.borrow(), "csv", "Table")
            .unwrap();
    let alias = ResourceDomain::new()
        .issue(&same, Rc::from(&b"original-live-entry"[..]));
    let allowance = resource_input_allowance(&program);
    for stepped in [false, true] {
        for case in ["healthy", "wrong-type", "scalar", "budget"] {
            let mut machine =
                Machine::new((case == "budget").then_some(allowance));
            let input = match case {
                "wrong-type" => ResourceDomain::new()
                    .issue(&foreign, Rc::from(&b"foreign"[..])),
                "scalar" => Value::Int(3),
                _ => alias.clone(),
            };
            let first = if stepped {
                machine.begin_with_input(&program, input).unwrap();
                match next_protocol_stop(&mut machine) {
                    fipe::vm::Stop::Request(request) => {
                        Outcome::Request(request)
                    }
                    fipe::vm::Stop::Done(result) => Outcome::Done(result),
                    _ => unreachable!(),
                }
            } else {
                machine.run_with_input(&program, input).unwrap()
            };
            if case != "healthy" {
                let Outcome::Done(Err(fault)) = first else {
                    panic!("input must refuse before init")
                };
                if case == "budget" {
                    assert_eq!(fault.reason, fipe::value::Reason::Budget);
                    assert_eq!(machine.charged(), allowance);
                } else {
                    assert!(matches!(
                        fault.reason,
                        fipe::value::Reason::Host(_)
                    ));
                }
                continue;
            }
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                ..
            }) = first
            else {
                panic!("healthy init")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "tick"
            );
            let next = if stepped {
                machine.answer(Reply::Value(Ok(Value::Int(1))));
                match next_protocol_stop(&mut machine) {
                    fipe::vm::Stop::Request(request) => {
                        Outcome::Request(request)
                    }
                    _ => panic!("input use"),
                }
            } else {
                machine.reply(&program, Reply::Value(Ok(Value::Int(1))))
            };
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = next
            else {
                panic!("input inspect")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "inspect"
            );
            assert_eq!(arguments.as_slice(), std::slice::from_ref(&alias));
            if stepped {
                machine.answer(Reply::Value(Ok(Value::Int(7))));
                assert!(matches!(
                    next_protocol_stop(&mut machine),
                    fipe::vm::Stop::Done(Ok(Value::Int(7)))
                ));
            } else {
                assert!(matches!(
                    machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                    Outcome::Done(Ok(Value::Int(7)))
                ));
            }
        }
    }
}
#[test]
fn resource_stepped_invalid_input_arity_preserves_original_pending_call() {
    let program = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut machine = Machine::new(None);
    machine.begin(&program);
    assert!(matches!(
        next_protocol_stop(&mut machine),
        fipe::vm::Stop::Request(_)
    ));
    let ty = machine.pending_resource_type().unwrap();
    assert!(machine.begin_with_input(&program, Value::Unit).is_err());
    assert_eq!(machine.pending_resource_type().unwrap(), ty);
    let alias = ResourceDomain::new().issue(&ty, Rc::from(&b"entry"[..]));
    machine.answer(Reply::Value(Ok(alias.clone())));
    assert!(
        matches!(next_protocol_stop(&mut machine),fipe::vm::Stop::Done(Ok(value)) if value==alias)
    );
}
