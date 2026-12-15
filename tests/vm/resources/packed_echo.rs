//! Alias and type preservation through packed echoes and external input.
use super::*;

#[test]
fn resource_named_packed_echo_admits_the_checked_alias_without_opaque_bypass() {
    let declarations="pub type Key: Eq\npub type resource Rd<T>\npub open: Rd<()>\npub echo: Key -> Key\nimpl Rd<a>: Key { eq = other self => True }";
    let program = program(declarations, "use csv\ncsv.echo csv.open");
    let mut boundary = false;
    for body in &program.bodies {
        for block in &body.blocks {
            if let fipe::mir::Terminator::Call {
                callee: fipe::mir::Callee::Host(declaration),
                dest,
                ..
            } = &block.terminator
            {
                let tables = program.tables.borrow();
                if tables.declarations[*declaration].label == "echo" {
                    let fipe::hir::Type::Meaning { index, .. } =
                        &body.locals[*dest].ty
                    else {
                        panic!("named packed boundary must lower to Meaning")
                    };
                    let meaning = &tables.meanings[*index];
                    assert_eq!(meaning.label, "Key");
                    assert!(!meaning.resource);
                    assert!(meaning.constructors.is_empty());
                    boundary = true;
                }
            }
        }
    }
    assert!(
        boundary,
        "must prove actual echo destination, not cached declaration metadata"
    );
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
        panic!("typed packed echo")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    let [value @ Value::Packed(packed)] = arguments.as_slice() else {
        panic!("checker-produced packed input")
    };
    assert_eq!(packed.value(), &alias);
    assert!(machine.pending_resource_type().is_err());
    let echoed = machine.reply(&program, Reply::Value(Ok(value.clone())));
    assert!(
        matches!(&echoed,Outcome::Done(Ok(returned)) if returned==value),
        "{echoed:?}"
    );
}

#[test]
fn resource_packed_result_only_alias_uses_the_pending_snapshot() {
    let header = "pub type Key: Eq\npub type resource Rd<T>\npub open: Rd<()>\npub echo: Key -> Key\npub saved: Key\nimpl Rd<a>: Key { eq: Self -> (self: Self) -> Bool }";
    let program = program(header, "use csv\ntype Box { value: Integer }\nkeep: Box -> Box = x => x\n(csv.echo csv.open, csv.saved)");
    let mut machine = Machine::new(None);
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.run(&program)
    else {
        panic!("open")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "open"
    );
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"saved"[..]),
    );
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, Reply::Value(Ok(alias.clone())))
    else {
        panic!("echo")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    let [value @ Value::Packed(packed)] = arguments.as_slice() else {
        panic!("checked association")
    };
    assert_eq!(packed.value(), &alias);
    let packed = value.clone();
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.reply(&program, Reply::Value(Ok(packed.clone())))
    else {
        panic!("saved")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "saved"
    );
    assert!(
        machine.pending_resource_type().is_err(),
        "result-only Key is not a direct resource witness"
    );
    {
        let mut tables = program.tables.borrow_mut();
        let key = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Key")
            .unwrap();
        let boxed = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Box")
            .unwrap();
        assert!(tables.meanings[key].constructors.is_empty());
        tables.meanings[key].constructors =
            tables.meanings[boxed].constructors.clone();
    }
    let outcome = machine.reply(&program, Reply::Value(Ok(packed.clone())));
    let Outcome::Done(Ok(Value::Tuple(parts))) = outcome else {
        panic!("frozen result-only association: {outcome:?}")
    };
    assert_eq!(parts.as_slice(), [packed.clone(), packed]);
}

#[test]
fn resource_packed_budget_stops_before_echo_and_before_post_reply_effect() {
    let header = "pub type Key: Eq\npub type resource Rd<T>\npub open: Rd<()>\npub echo: Key -> Key\npub after: Key -> Integer\nimpl Rd<a>: Key { eq: Self -> (self: Self) -> Bool }";
    let program = program(header, "use csv\ncsv.after (csv.echo csv.open)");
    let domain = ResourceDomain::new();
    let mut reference = Value::Unit;
    let mut allowance = 0;
    for _ in 0..2 {
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        reference = domain.issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"entry"[..]),
        );
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.reply(&program, Reply::Value(Ok(reference.clone())))
        else {
            panic!("calibration echo")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "echo"
        );
        allowance = machine.charged();
        assert!(machine.abandon());
    }
    assert!(allowance > 1);
    for finite in [allowance - 1, allowance, allowance + 1] {
        let mut machine = Machine::new(Some(finite));
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let outcome =
            machine.reply(&program, Reply::Value(Ok(reference.clone())));
        if finite < allowance {
            assert!(matches!(
                outcome,
                Outcome::Done(Err(fipe::vm::Fault {
                    reason: fipe::value::Reason::Budget,
                    ..
                }))
            ));
        } else {
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("finite positive echo: {outcome:?}")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "echo"
            );
            let [packed @ Value::Packed(_)] = arguments.as_slice() else {
                panic!("actual pack")
            };
            assert!(
                matches!(
                    machine.reply(&program, Reply::Value(Ok(packed.clone()))),
                    Outcome::Done(Err(fipe::vm::Fault {
                        reason: fipe::value::Reason::Budget,
                        ..
                    }))
                ),
                "no after callback may occur"
            );
        }
        assert_eq!(machine.charged(), finite);
    }
}

// Original named Packed route, with one init sentinel for external-input checks.
const PACKED_ROUTE_HEADER: &str = "pub type Key: Eq\npub type resource Rd<T>\npub open: Rd<()>\npub echo: Key -> Key\nimpl Rd<a>: Key { eq = other self => True }\npub tick: Integer";
const PACKED_ROUTE_SOURCE: &str = "use csv\ncsv.echo csv.open";
const PACKED_ROUTE_INPUT: &str = "use csv\nuse boot\nf: csv.Key -> csv.Key = x => { ignored=boot.start\n x }\nf";

fn packed_route_stop(
    machine: &mut Machine,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    match next_protocol_stop(machine) {
        fipe::vm::Stop::Request(request) => Outcome::Request(request),
        fipe::vm::Stop::Done(result) => Outcome::Done(result),
        other => panic!("protocol stop: {other:?}"),
    }
}

fn packed_route_reply(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    value: Value,
    stepped: bool,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    if stepped {
        machine.answer(Reply::Value(Ok(value)));
        packed_route_stop(machine)
    } else {
        machine.reply(program, Reply::Value(Ok(value)))
    }
}

fn packed_route_label(
    machine: &Machine,
    outcome: &Outcome<Result<Value, fipe::vm::Fault>>,
) -> String {
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        outcome
    else {
        panic!("actual call: {outcome:?}")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let declared = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declared.namespace], "csv");
    declared.label.clone()
}

fn assert_packed_route_alias(actual: &Value, original: &Value) {
    let (Value::Packed(actual), Value::Packed(original)) = (actual, original)
    else {
        panic!("actual checked Packed values")
    };
    assert!(Rc::ptr_eq(actual, original));
    let (Value::Resource(actual), Value::Resource(original)) =
        (actual.value(), original.value())
    else {
        panic!("genuine inner resource aliases")
    };
    assert!(Rc::ptr_eq(actual, original));
}

fn assert_packed_route_types(
    machine: &Machine,
    packed: &fipe::value::Packed,
    alias: &Value,
) {
    let tables = machine.program().unwrap().tables.borrow();
    let fipe::hir::Type::Meaning { index, arguments } = packed.source_type()
    else {
        panic!("full Rd source")
    };
    assert_eq!(tables.meanings[*index].label, "Rd");
    assert_eq!(arguments, &[fipe::hir::Type::Unit]);
    let fipe::hir::Type::Meaning { index, arguments } = packed.target_type()
    else {
        panic!("named Key target")
    };
    assert_eq!(tables.meanings[*index].label, "Key");
    assert!(!tables.meanings[*index].resource);
    assert!(tables.meanings[*index].constructors.is_empty());
    assert!(arguments.is_empty());
    let (Value::Resource(inner), Value::Resource(original)) =
        (packed.value(), alias)
    else {
        panic!("genuine inner alias")
    };
    assert!(Rc::ptr_eq(inner, original));
}

fn assert_packed_route_destination(program: &fipe::mir::Program) {
    let tables = program.tables.borrow();
    let mut found = 0;
    for body in &program.bodies {
        for block in &body.blocks {
            let fipe::mir::Terminator::Call {
                callee: fipe::mir::Callee::Host(declaration),
                dest,
                ..
            } = &block.terminator
            else {
                continue;
            };
            if tables.declarations[*declaration].label != "echo" {
                continue;
            }
            let fipe::hir::Type::Meaning { index, arguments } =
                &body.locals[*dest].ty
            else {
                panic!("actual named echo destination")
            };
            assert_eq!(tables.meanings[*index].label, "Key");
            assert!(!tables.meanings[*index].resource);
            assert!(tables.meanings[*index].constructors.is_empty());
            assert!(arguments.is_empty());
            found += 1;
        }
    }
    assert_eq!(found, 1);
}

fn packed_route_echo(program: &fipe::mir::Program, stepped: bool) -> Value {
    assert_packed_route_destination(program);
    let mut machine = Machine::new(None);
    let outcome = if stepped {
        machine.begin(program);
        packed_route_stop(&mut machine)
    } else {
        machine.run(program)
    };
    assert_eq!(packed_route_label(&machine, &outcome), "open");
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"packed-route-entry"[..]),
    );
    let outcome =
        packed_route_reply(&mut machine, program, alias.clone(), stepped);
    assert_eq!(packed_route_label(&machine, &outcome), "echo");
    let Outcome::Request(fipe::embed::Request::Call { arguments, .. }) =
        outcome
    else {
        unreachable!()
    };
    let [value @ Value::Packed(packed)] = arguments.as_slice() else {
        panic!("actual checker-produced Packed echo operand")
    };
    assert_packed_route_types(&machine, packed, &alias);
    assert!(machine.pending_resource_type().is_err());
    let outcome =
        packed_route_reply(&mut machine, program, value.clone(), stepped);
    let Outcome::Done(Ok(returned)) = outcome else {
        panic!("echo: {outcome:?}")
    };
    assert_packed_route_alias(&returned, value);
    returned
}

fn packed_route_consumer(
    session: &mut fipe::session::Session,
) -> fipe::mir::Program {
    let outcome = session.line(PACKED_ROUTE_INPUT);
    let outcome = match outcome {
        Outcome::Request(fipe::embed::Request::File { stem }) => {
            assert_eq!(stem, "boot");
            session
                .reply(Reply::File(Some("use csv\npub start=csv.tick".into())))
        }
        done => done,
    };
    let Outcome::Done(report) = outcome else {
        panic!("checked input consumer")
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let program = check::program(report.unit.as_ref().unwrap());
    assert!(!program.inits.is_empty(), "real module-init sentinel");
    let fipe::hir::Type::Meaning { index, arguments } =
        fipe::vm::input_spot(&program).unwrap()
    else {
        panic!("actual named Key input")
    };
    assert_eq!(program.tables.borrow().meanings[index].label, "Key");
    assert!(arguments.is_empty());
    program
}

fn packed_route_context() -> (
    fipe::session::Session,
    fipe::mir::Program,
    fipe::mir::Program,
) {
    let mut host = Declarations::new();
    host.module("csv", PACKED_ROUTE_HEADER).unwrap();
    let mut session = fipe::session::Session::new(host);
    let producer = session_program(&mut session, PACKED_ROUTE_SOURCE);
    let consumer = packed_route_consumer(&mut session);
    assert!(Rc::ptr_eq(&producer.tables, &consumer.tables));
    (session, producer, consumer)
}

fn packed_route_input(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    value: &Value,
    stepped: bool,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    if stepped {
        machine.begin_with_input(program, value.clone()).unwrap();
        packed_route_stop(machine)
    } else {
        machine.run_with_input(program, value.clone()).unwrap()
    }
}

#[test]
fn resource_named_packed_stepped_echo_preserves_both_aliases() {
    let program = program(PACKED_ROUTE_HEADER, PACKED_ROUTE_SOURCE);
    let value = packed_route_echo(&program, true);
    assert!(matches!(value, Value::Packed(_)));
}

#[test]
fn resource_named_packed_direct_and_stepped_input_precedes_real_init() {
    let (_session, producer, consumer) = packed_route_context();
    let value = packed_route_echo(&producer, false);
    for stepped in [false, true] {
        let mut machine = Machine::new(None);
        let outcome =
            packed_route_input(&mut machine, &consumer, &value, stepped);
        assert_eq!(packed_route_label(&machine, &outcome), "tick");
        let Outcome::Request(fipe::embed::Request::Call { arguments, .. }) =
            outcome
        else {
            unreachable!()
        };
        assert!(arguments.is_empty());
        let outcome =
            packed_route_reply(&mut machine, &consumer, Value::Int(1), stepped);
        let Outcome::Done(Ok(returned)) = outcome else {
            panic!("input: {outcome:?}")
        };
        assert_packed_route_alias(&returned, &value);
    }
}

#[test]
fn resource_named_packed_forked_input_refuses_before_real_init() {
    for populated in [false, true] {
        let (session, producer, _consumer) = packed_route_context();
        let mut fork = (!populated).then(|| session.clone());
        let value = packed_route_echo(&producer, false);
        if populated {
            fork = Some(session.clone());
        }
        let forked = packed_route_consumer(fork.as_mut().unwrap());
        assert!(!Rc::ptr_eq(&producer.tables, &forked.tables));
        for stepped in [false, true] {
            let original = value.clone();
            let mut machine = Machine::new(None);
            let outcome =
                packed_route_input(&mut machine, &forked, &value, stepped);
            let Outcome::Done(Err(fault)) = outcome else {
                panic!("fork must refuse before init/effects: {outcome:?}")
            };
            assert!(
                matches!(fault.reason, fipe::value::Reason::Host(_)),
                "{fault:?}"
            );
            assert_packed_route_alias(&value, &original);
        }
    }
}

fn ordinary_array_echo_types(
    program: &fipe::mir::Program,
) -> (fipe::hir::Type, fipe::hir::Type) {
    use fipe::hir::Type;
    let tables = program.tables.borrow();
    assert!(
        !tables.has_resources,
        "exercise the original ordinary route"
    );
    let named = |label| Type::Meaning {
        index: tables
            .meanings
            .iter()
            .position(|meaning| {
                meaning.label == label
                    && tables.namespaces[meaning.namespace] == "prelude"
            })
            .unwrap(),
        arguments: Vec::new(),
    };
    let source = Type::Array {
        element: Box::new(named("Integer")),
        length: Box::new(Type::Number(
            fipe::token::Magnitude::parse("1", 10).unwrap(),
        )),
    };
    let target = named("Eq");
    let mut found = false;
    for body in &program.bodies {
        for block in &body.blocks {
            let fipe::mir::Terminator::Call {
                callee: fipe::mir::Callee::Host(declaration),
                dest,
                args,
                ..
            } = &block.terminator
            else {
                continue;
            };
            let declaration = &tables.declarations[*declaration];
            if declaration.label != "echo" {
                continue;
            }
            assert_eq!(tables.namespaces[declaration.namespace], "csv");
            assert_eq!(body.locals[*dest].ty, target);
            let [fipe::mir::Operand::Local(argument)] = args.as_slice() else {
                panic!("actual echo operand")
            };
            assert!(body.blocks.iter().flat_map(|part| &part.statements).any(|statement| matches!(statement,
                fipe::mir::Statement::Assign(local, fipe::mir::Rvalue::Pack { tag, .. })
                    if local == argument && tag == &source
            )), "echo must receive the actual full Array Pack local");
            assert!(!found, "one original echo call");
            found = true;
        }
    }
    assert!(found);
    (source, target)
}

fn assert_ordinary_array_echo_value(
    value: &Value,
    source: &fipe::hir::Type,
    target: &fipe::hir::Type,
) {
    let Value::Packed(packed) = value else {
        panic!("actual checker-produced structural Packed")
    };
    assert_eq!(packed.source_type(), source);
    assert_eq!(packed.target_type(), target);
    let Value::Seq(items) = packed.value() else {
        panic!("original one-element array payload")
    };
    assert_eq!(items.as_slice(), [Value::Int(7)]);
}

#[test]
fn ordinary_integer_array_packed_echo_preserves_full_source_and_target() {
    // Exact original derived_array_integer producer, with no resource marker.
    let program = program(
        "pub open: Integer\npub echo: Eq -> Eq",
        "use csv\ncsv.echo [csv.open]",
    );
    let (source, target) = ordinary_array_echo_types(&program);
    let mut machine = Machine::new(None);
    let mut calls = Vec::new();
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("original open call")
    };
    {
        let tables = machine.program().unwrap().tables.borrow();
        let declaration = &tables.declarations[declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "csv");
        assert_eq!(declaration.label, "open");
        calls.push(declaration.label.clone());
    }
    assert!(arguments.is_empty());
    let outcome = machine.reply(&program, Reply::Value(Ok(Value::Int(7))));
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("original array echo: {outcome:?}")
    };
    {
        let tables = machine.program().unwrap().tables.borrow();
        let declaration = &tables.declarations[declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "csv");
        assert_eq!(declaration.label, "echo");
        calls.push(declaration.label.clone());
    }
    let [echoed] = arguments.as_slice() else {
        panic!("one whole Packed input")
    };
    assert_ordinary_array_echo_value(echoed, &source, &target);
    let outcome = machine.reply(&program, Reply::Value(Ok(echoed.clone())));
    let Outcome::Done(Ok(returned)) = outcome else {
        panic!("ordinary Array echo must finish: {outcome:?}")
    };
    assert_eq!(&returned, echoed);
    assert_ordinary_array_echo_value(&returned, &source, &target);
    assert_eq!(calls, ["open", "echo"]);
}
