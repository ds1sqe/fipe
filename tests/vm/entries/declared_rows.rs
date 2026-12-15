//! Predicate witnesses and partial inputs in declared rows.
use super::*;

const DECLARED_SORTED_METHODS: &str = "step = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\npub type Sorted<T: Ord>: Vec<T> where is_sorted self\npub type M<T: Ord> { pub token: T }\nimpl M { op: Sorted<T> -> (self: Self) -> Integer }\n";

fn declared_sorted_witness(
    machine: &Machine,
    frame: &fipe::vm::BodyFrame,
    test: usize,
    meaning: &str,
) {
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let parameter = tables.tests[test].parameters[0];
    let position = joined.bodies[frame.body]
        .hidden
        .iter()
        .position(|id| *id == parameter)
        .unwrap();
    let fipe::hir::Type::Meaning { index, arguments } =
        &frame.meanings[position]
    else {
        panic!("real predicate type witness")
    };
    assert!(arguments.is_empty());
    assert_eq!(
        tables.namespaces[tables.meanings[*index].namespace],
        "prelude"
    );
    assert_eq!(tables.meanings[*index].label, meaning);
}

fn declared_sorted_operation(
    machine: &Machine,
    arguments: &[super::Value],
    items: &[super::Value],
    meaning: &str,
) {
    use fipe::value::Value;
    assert_eq!(arguments.len(), 2);
    assert_eq!(arguments[0], Value::seq(items.to_vec()));
    let Value::Record(receiver) = &arguments[1] else {
        panic!("raw self is last")
    };
    let tables = machine.program().unwrap().tables.borrow();
    assert_eq!(
        tables.namespaces[tables.meanings[receiver.meaning].namespace],
        "methods"
    );
    assert_eq!(tables.meanings[receiver.meaning].label, "M");
    assert_eq!(
        receiver.fields,
        [if meaning == "Integer" {
            Value::Int(7)
        } else {
            Value::text("tag")
        }]
    );
}

fn declared_sorted_result(
    machine: &Machine,
    good: bool,
    tested: bool,
    test: usize,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
) {
    use fipe::value::Value;
    assert!(
        tested,
        "actual Sorted test executes with its real T witness"
    );
    if good {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert_eq!(calls, ["after", "arg", "op"]);
    } else {
        let fault = result.unwrap_err();
        let Reason::Failed { entry, .. } = fault.reason else {
            panic!("semantic Sorted refusal")
        };
        let tables = machine.program().unwrap().tables.borrow();
        assert!(sorted_predicate_contains_test(
            &tables.entries[entry].predicate,
            test
        ));
        assert_eq!(calls, ["after", "arg"]);
    }
}

fn declared_sorted_test(machine: &Machine) -> (usize, usize) {
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        let tests: Vec<_> = tables
            .tests
            .iter()
            .enumerate()
            .filter_map(|(index, test)| {
                (tables.namespaces[test.namespace] == "methods"
                    && DECLARED_SORTED_METHODS
                        .get(test.span.start..test.span.end)
                        == Some("is_sorted self"))
                .then_some(index)
            })
            .collect();
        assert_eq!(tests.len(), 1);
        (
            tests[0],
            joined.tests[tests[0]].expect("actual source Test body reached"),
        )
    }
}

fn declared_row_sorted_case(
    marker: &str,
    items: &[super::Value],
    good: bool,
    meaning: &str,
) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::{Frame, Stop},
    };
    let mut declarations = Declarations::new();
    declarations
        .module("methods", DECLARED_SORTED_METHODS)
        .unwrap();
    declarations
        .module(
            "host",
            &format!(
                "pub after: () -> Integer\npub arg: () -> Vec<{meaning}>\n"
            ),
        )
        .unwrap();
    let source = format!("use host\nuse methods\nget = m => m.op\nf = get (methods.M {marker})\nhost.after ()\nf (host.arg ())\n");
    let module = parse(lex(&source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let (test, body) = declared_sorted_test(&machine);
    let mut tested = false;
    let mut calls = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if let Some(Frame::Body(frame)) = machine.frames().last() {
            if frame.body == body {
                declared_sorted_witness(&machine, frame, test, meaning);
                tested = true;
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let (namespace, label) = {
                    let tables = machine.program().unwrap().tables.borrow();
                    let declaration = &tables.declarations[declaration];
                    (
                        tables.namespaces[declaration.namespace].clone(),
                        declaration.label.clone(),
                    )
                };
                let reply = if namespace == "host" {
                    assert_eq!(arguments, [Value::Unit]);
                    match label.as_str() {
                        "after" => Value::Int(7),
                        "arg" => Value::seq(items.to_vec()),
                        _ => panic!("callback"),
                    }
                } else {
                    assert!(
                        good,
                        "refuted input cannot cross methods.op boundary"
                    );
                    assert!(tested);
                    assert_eq!(namespace, "methods");
                    assert_eq!(label, "op");
                    declared_sorted_operation(
                        &machine, &arguments, items, meaning,
                    );
                    Value::Int(7)
                };
                calls.push(label);
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                declared_sorted_result(
                    &machine, good, tested, test, result, &calls,
                );
                return;
            }
            Stop::Request(_) => panic!("unexpected request"),
        }
    }
    panic!("bounded stepped Test must finish");
}

fn sorted_predicate_contains_test(
    predicate: &fipe::hir::Predicate,
    test: usize,
) -> bool {
    let mut pending = vec![predicate];
    while let Some(predicate) = pending.pop() {
        match predicate {
            fipe::hir::Predicate::All(parts)
            | fipe::hir::Predicate::Any(parts) => pending.extend(parts),
            fipe::hir::Predicate::Not(inner) => pending.push(inner),
            fipe::hir::Predicate::Function { parameter, result } => {
                pending.extend([parameter.as_ref(), result.as_ref()]);
            }
            fipe::hir::Predicate::Test { index, .. } if *index == test => {
                return true
            }
            _ => {}
        }
    }
    false
}

#[test]
fn declared_row_sorted_input_uses_integer_and_string_witnesses() {
    use super::Value;
    for good in [true, false] {
        declared_row_sorted_case(
            "7",
            &if good {
                vec![Value::Int(1), Value::Int(2)]
            } else {
                vec![Value::Int(2), Value::Int(1)]
            },
            good,
            "Integer",
        );
        declared_row_sorted_case(
            "\"tag\"",
            &if good {
                vec![Value::text("a"), Value::text("b")]
            } else {
                vec![Value::text("b"), Value::text("a")]
            },
            good,
            "String",
        );
    }
}

#[test]
fn declared_row_unbound_predicate_witness_faults_before_host_effects() {
    let mut declarations = Declarations::new();
    declarations.module("methods", "pub type Tagged<T>: Integer where self < 10\npub type M { pub token: Integer }\nimpl M { op: Tagged<a> -> (self: Self) -> Integer }\n").unwrap();
    declarations.module("host", PROVIDER_CALLBACKS).unwrap();
    let module = parse(lex(PROVIDER_MAIN[0])).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    let Outcome::Done(Err(fault)) = machine.run(&program) else {
        panic!("missing actual witness must fail before any callback")
    };
    assert_eq!(
        fault.reason,
        Reason::Host("missing predicate witness".into())
    );
}

fn declared_scalar_row_case(
    header: &str,
    source: &str,
    argument: i64,
    good: bool,
    limit: &str,
    receiver_name: &str,
) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    let mut declarations = Declarations::new();
    declarations.module("methods", header).unwrap();
    declarations.module("host", PROVIDER_CALLBACKS).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    let mut outcome = machine.run(&program);
    let mut calls = Vec::new();
    for _ in 0..8 {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let tables = machine.program().unwrap().tables.borrow();
                let declaration = &tables.declarations[declaration];
                let label = declaration.label.clone();
                let reply =
                    if tables.namespaces[declaration.namespace] == "host" {
                        assert_eq!(arguments, [Value::Unit]);
                        match label.as_str() {
                            "after" => 7,
                            "arg" => argument,
                            _ => panic!("callback"),
                        }
                    } else {
                        assert!(
                            good,
                            "refinement gate runs before selected Host effect"
                        );
                        assert_eq!(label, "op");
                        let [Value::Int(value), Value::Record(receiver)] =
                            arguments.as_slice()
                        else {
                            panic!("raw declared inputs")
                        };
                        assert_eq!(*value, argument);
                        assert_eq!(
                            tables.meanings[receiver.meaning].label,
                            receiver_name
                        );
                        7
                    };
                drop(tables);
                calls.push(label);
                outcome = machine
                    .reply(&program, Reply::Value(Ok(Value::Int(reply))));
            }
            Outcome::Done(result) => {
                if good {
                    assert_eq!(result.unwrap(), Value::Int(7));
                    assert_eq!(calls, ["after", "arg", "op"]);
                } else {
                    let fault = result.unwrap_err();
                    let Reason::Failed { entry, .. } = fault.reason else {
                        panic!("selected semantic input limit")
                    };
                    assert!(machine.program().unwrap().tables.borrow().entries
                        [entry]
                        .label
                        .contains(limit));
                    assert_eq!(calls, ["after", "arg"]);
                }
                return;
            }
            Outcome::Request(_) => panic!("unexpected request"),
        }
    }
    panic!("bounded scalar row must finish");
}

#[test]
fn declared_row_input_uses_selected_non_u8_predicate() {
    const METHODS: &str = "pub type Tagged<T>: Integer where self < 10\npub type M<T> { pub token: T }\nimpl M { op: Tagged<T> -> (self: Self) -> Integer }\n";
    const ROWS: &str = "pub type A { pub n: Integer }\npub type B { pub n: Integer }\nimpl A { op: U8 -> (self: Self) -> Integer }\nimpl B { op: I8 -> (self: Self) -> Integer }\n";
    for (argument, good) in [(3, true), (11, false)] {
        declared_scalar_row_case(
            METHODS,
            PROVIDER_MAIN[0],
            argument,
            good,
            "Tagged",
            "M",
        );
    }
    for (receiver, good, limit) in [("a", true, "U8"), ("b", false, "I8")] {
        let source = format!("use host\nuse methods\nget = m => m.op\na = methods.A 7\nb = methods.B 7\nf = get {receiver}\nhost.after ()\nf (host.arg ())\n");
        declared_scalar_row_case(
            ROWS,
            &source,
            200,
            good,
            limit,
            if good { "A" } else { "B" },
        );
    }
}

fn assert_declared_partial_call(program: &fipe::mir::Program, source: &str) {
    let site = source.find("f (host.arg ())").unwrap();
    assert!(
        program
            .bodies
            .iter()
            .any(|body| body.blocks.iter().any(|block| {
                let fipe::mir::Terminator::Call {
                    callee: fipe::mir::Callee::Value(_),
                    args,
                    ..
                } = &block.terminator
                else {
                    return false;
                };
                let tables = program.tables.borrow();
                args.len() == 1
                    && block.nodes.last().is_some_and(|node| {
                        let node = &tables.nodes[*node];
                        tables.namespaces[node.namespace] == "main"
                            && node.span.start == site
                            && node.span.end == site + "f (host.arg ())".len()
                    })
            })),
        "actual source-owned closed Value call supplies only one argument"
    );
}

fn assert_declared_saved_partial(
    joined: &fipe::mir::Program,
    partial: &fipe::value::Closure,
) {
    use fipe::value::Value;
    assert!(joined
        .receiver_adapters
        .iter()
        .any(|adapter| adapter.body == partial.body));
    assert_eq!(joined.bodies[partial.body].arity, 3);
    assert_eq!(
        partial.filled.len(),
        2,
        "same adapter, not an open-spot wrapper"
    );
    assert!(
        matches!(&partial.filled[0], Value::Record(receiver) if receiver.fields == [Value::Int(7)])
    );
    assert_eq!(partial.filled[1], Value::Int(3));
}

fn assert_declared_partial_result(
    machine: &Machine,
    argument: i64,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
) {
    use fipe::value::Value;
    if argument == 3 {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert_eq!(calls, ["after", "arg", "saved", "op"]);
    } else {
        let fault = result.unwrap_err();
        let Reason::Failed { entry, value } = fault.reason else {
            panic!("U8 partial refusal")
        };
        assert_eq!(value, "300");
        assert_eq!(
            machine.program().unwrap().tables.borrow().entries[entry].label,
            "U8"
        );
        assert_eq!(calls, ["after", "arg"]);
    }
}

#[test]
fn declared_row_partial_input_refuses_before_saved_and_host_operation() {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    const METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: U8 -> Integer -> (self: Self) -> Integer }\n";
    const HOST: &str = "pub after: () -> Integer\npub arg: () -> Integer\npub saved: (Integer -> Integer) -> Integer\n";
    const MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\ng = f (host.arg ())\nhost.saved g\ng 9\n";
    for argument in [3, 300] {
        let mut declarations = Declarations::new();
        declarations.module("methods", METHODS).unwrap();
        declarations.module("host", HOST).unwrap();
        let module = parse(lex(MAIN)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        assert_declared_partial_call(&program, MAIN);
        let mut machine = Machine::new(Some(1 << 20));
        let mut outcome = machine.run(&program);
        let mut calls = Vec::new();
        let mut finished = false;
        for _ in 0..10 {
            match outcome {
                Outcome::Request(Request::Call {
                    declaration,
                    arguments,
                    environment,
                }) => {
                    assert!(environment.is_empty());
                    let tables = machine.program().unwrap().tables.borrow();
                    let declaration = &tables.declarations[declaration];
                    let label = declaration.label.clone();
                    let reply = match label.as_str() {
                        "after" => {
                            assert_eq!(arguments, [Value::Unit]);
                            7
                        }
                        "arg" => {
                            assert_eq!(arguments, [Value::Unit]);
                            argument
                        }
                        "saved" => {
                            assert_eq!(
                                argument, 3,
                                "invalid input faults before partial escapes"
                            );
                            let [Value::Function(partial)] =
                                arguments.as_slice()
                            else {
                                panic!("actual saved partial")
                            };
                            assert_declared_saved_partial(
                                machine.program().unwrap(),
                                partial,
                            );
                            0
                        }
                        "op" => {
                            assert_eq!(argument, 3);
                            let [Value::Int(3), Value::Int(9), Value::Record(receiver)] =
                                arguments.as_slice()
                            else {
                                panic!("raw full spots")
                            };
                            assert_eq!(receiver.fields, [Value::Int(7)]);
                            7
                        }
                        _ => panic!("unexpected callback"),
                    };
                    drop(tables);
                    calls.push(label);
                    outcome = machine
                        .reply(&program, Reply::Value(Ok(Value::Int(reply))));
                }
                Outcome::Done(result) => {
                    assert_declared_partial_result(
                        &machine, argument, result, &calls,
                    );
                    finished = true;
                    break;
                }
                Outcome::Request(_) => panic!("unexpected request"),
            }
        }
        assert!(finished, "bounded partial case must finish");
    }
}
