//! Checked identities at registration and issue across types and tables.
use super::*;

#[test]
fn resource_registered_and_pending_share_exact_checked_identity() {
    let program = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut machine = Machine::new(None);
    assert_eq!(
        machine.pending_resource_type(),
        Err(ResourceError::NoPendingCall)
    );
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let pending = machine.pending_resource_type().unwrap();
    let registered =
        ResourceType::registered(&program.tables.borrow(), "csv", "Table")
            .unwrap();
    assert_eq!(pending, registered);
    let domain = ResourceDomain::new();
    let value = domain.issue(&pending, Rc::from(&b"private-entry"[..]));
    assert_eq!(format!("{value:?}"), "Resource(<resource>)");
    let Outcome::Done(Ok(returned)) =
        machine.reply(&program, Reply::Value(Ok(value.clone())))
    else {
        panic!("resource reply")
    };
    assert_eq!(returned, value);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Err(_))
    ));
}
#[test]
fn resource_fresh_tables_reject_same_name_and_slot() {
    let first = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let second = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&first), Outcome::Request(_)));
    let value = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    assert!(machine.abandon());
    assert!(matches!(machine.run(&second), Outcome::Request(_)));
    assert!(matches!(
        machine.reply(&second, Reply::Value(Ok(value))),
        Outcome::Done(Err(_))
    ));
}

#[test]
fn resource_pending_generic_arguments_and_typed_containers() {
    let program=program("pub type resource Rd<T>\npub unit: Rd<()>\npub integer: Rd<Integer>\npub sequence: Vec<Rd<()>>","use csv\nx=csv.unit\ny=csv.integer\ncsv.sequence");
    let mut machine = Machine::new(None);
    let domain = ResourceDomain::new();
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let unit = machine.pending_resource_type().unwrap();
    let alias = domain.issue(&unit, Rc::from(&b"u"[..]));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(alias.clone()))),
        Outcome::Request(_)
    ));
    let integer = machine.pending_resource_type().unwrap();
    assert_ne!(unit, integer);
    let integer = domain.issue(&integer, Rc::from(&b"i"[..]));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(integer))),
        Outcome::Request(_)
    ));
    assert_eq!(
        machine.pending_resource_type(),
        Err(ResourceError::NotResourceResult)
    );
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::seq(vec![alias])))),
        Outcome::Done(Ok(_))
    ));
}

#[test]
fn resource_full_module_marker_and_unit_are_distinct_arguments() {
    let mut host = Declarations::new();
    host.commands("pub type resource Rd<T>").unwrap();
    host.module("full.api", "pub open: Rd<full.api>\npub unit: Rd<()>")
        .unwrap();
    let module =
        parse(lex("use full.api\nx=full.api.open\nfull.api.unit")).unwrap();
    let program = check::program(
        &check::check(&module, &host, &[], check::Options::default()).unwrap(),
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let module = machine.pending_resource_type().unwrap();
    let value = ResourceDomain::new().issue(&module, Rc::from(&b"entry"[..]));
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(value.clone()))),
        Outcome::Request(_)
    ));
    assert_ne!(module, machine.pending_resource_type().unwrap());
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(value))),
        Outcome::Done(Err(_))
    ));
}

#[test]
fn resource_same_tables_and_new_machine_preserve_type_without_granting_authority(
) {
    let program = program(
        "pub type resource Table\npub open: Table",
        "use csv\ncsv.open",
    );
    let mut first = Machine::new(None);
    assert!(matches!(first.run(&program), Outcome::Request(_)));
    let ty = first.pending_resource_type().unwrap();
    let domain = ResourceDomain::new();
    let alias = domain.issue(&ty, Rc::from(&b"entry"[..]));
    assert!(matches!(
        first.reply(&program, Reply::Value(Ok(alias.clone()))),
        Outcome::Done(Ok(_))
    ));
    let mut second = Machine::new(None);
    assert!(matches!(second.run(&program), Outcome::Request(_)));
    assert_eq!(ty, second.pending_resource_type().unwrap());
    // Type fit intentionally does not certify that the first owner is still live.
    assert!(matches!(
        second.reply(&program, Reply::Value(Ok(alias.clone()))),
        Outcome::Done(Ok(_))
    ));
    assert_ne!(
        alias,
        ResourceDomain::new().issue(&ty, Rc::from(&b"entry"[..]))
    );
    assert_eq!(alias, domain.issue(&ty, Rc::from(&b"entry"[..])));
}

#[test]
fn resource_registered_refuses_missing_ordinary_generic_and_ambiguous_types() {
    let program=program("pub type resource Rd<T>\npub type resource Table\npub get: Rd<Integer>","use csv\ncsv.get");
    let tables = program.tables.borrow();
    assert_eq!(
        ResourceType::registered(&tables, "csv", "missing"),
        Err(ResourceError::NotFound)
    );
    assert_eq!(
        ResourceType::registered(&tables, "csv", "Table"),
        Err(ResourceError::NotFound)
    );
    assert_eq!(
        ResourceType::registered(&tables, "csv", "Rd"),
        Err(ResourceError::NotMonomorphic)
    );
    assert_eq!(
        ResourceType::registered(&tables, "prelude", "Integer"),
        Err(ResourceError::NotResource)
    );
    drop(tables);
    let duplicate = {
        let tables = program.tables.borrow();
        tables
            .meanings
            .iter()
            .find(|meaning| meaning.label == "Rd")
            .unwrap()
            .clone()
    };
    program.tables.borrow_mut().meanings.push(duplicate);
    assert_eq!(
        ResourceType::registered(&program.tables.borrow(), "csv", "Rd"),
        Err(ResourceError::Ambiguous)
    );
}

#[test]
fn resource_full_structural_arguments_distinguish_concrete_witnesses() {
    for (left, right) in [
        ("Integer * String", "String * Integer"),
        ("Integer -> String", "String -> Integer"),
        ("[Integer; 2]", "[Integer; 3]"),
        ("Vec<Integer>", "Vec<String>"),
        ("Integer | String", "Integer | Bool"),
    ] {
        for valid in [false, true] {
            let declarations = format!("pub type resource Rd<T>\npub first: Rd<{left}>\npub second: Rd<{right}>\npub after: Rd<{right}> -> Integer");
            let program = program(
                &declarations,
                "use csv\nx=csv.first\ny=csv.second\ncsv.after y",
            );
            let mut machine = Machine::new(None);
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                ..
            }) = machine.run(&program)
            else {
                panic!("first")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "first"
            );
            let first_type = machine.pending_resource_type().unwrap();
            let domain = ResourceDomain::new();
            let first = domain.issue(&first_type, Rc::from(&b"first"[..]));
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                ..
            }) = machine.reply(&program, Reply::Value(Ok(first.clone())))
            else {
                panic!("second")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "second"
            );
            let second_type = machine.pending_resource_type().unwrap();
            assert_ne!(first_type, second_type, "{left} versus {right}");
            let second = domain.issue(&second_type, Rc::from(&b"second"[..]));
            let outcome = machine.reply(
                &program,
                Reply::Value(Ok(if valid { second.clone() } else { first })),
            );
            if valid {
                let Outcome::Request(fipe::embed::Request::Call {
                    declaration,
                    arguments,
                    ..
                }) = outcome
                else {
                    panic!("after: {outcome:?}")
                };
                assert_eq!(
                    program.tables.borrow().declarations[declaration].label,
                    "after"
                );
                assert_eq!(arguments, vec![second]);
                assert!(matches!(
                    machine.reply(&program, Reply::Value(Ok(Value::Int(77)))),
                    Outcome::Done(Ok(Value::Int(77)))
                ));
            } else {
                assert!(
                    matches!(
                        outcome,
                        Outcome::Done(Err(fipe::vm::Fault {
                            reason: fipe::value::Reason::Host(_),
                            ..
                        }))
                    ),
                    "{outcome:?}"
                );
            }
        }
    }
}
