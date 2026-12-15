//! Witness selection for nested function inputs in declared rows.
use super::*;

const NESTED_ROW_METHODS: &str = "step = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\npub type Sorted<T: Ord>: Vec<T> where is_sorted self\npub type M<T: Ord> { pub token: T }\nimpl M { op: (Sorted<T> -> Integer) -> (self: Self) -> Integer }\n";
const NESTED_ROW_HOST_INTEGER: &str = "pub after: () -> Integer\npub arg: () -> Vec<Integer>\npub recall: () -> a\n";
const NESTED_ROW_HOST_STRING: &str = "pub after: () -> Integer\npub arg: () -> Vec<String>\npub recall: () -> a\n";
const NESTED_ROW_MAIN_INTEGER: &str = "use host\nuse methods\nget = m => m.op\nrelay = get (methods.M 7)\nop_result = relay (xs => 7)\nafter_result = host.after ()\nwrapped: Vec<Integer> -> Integer = host.recall ()\nwrapped (host.arg ())\n";
const NESTED_ROW_MAIN_STRING: &str = "use host\nuse methods\nget = m => m.op\nrelay = get (methods.M \"tag\")\nop_result = relay (xs => 7)\nafter_result = host.after ()\nwrapped: Vec<String> -> Integer = host.recall ()\nwrapped (host.arg ())\n";

fn nested_row_metadata(
    typed: &fipe::typed::Typed,
    program: &fipe::mir::Program,
) {
    println!("NESTED_ROW_CALLER_CHECKS {:?}", typed.checks);
    println!(
        "NESTED_ROW_TYPED_OP {:?}",
        typed
            .dispatch
            .iter()
            .filter(|dispatch| dispatch.name == "op")
            .collect::<Vec<_>>()
    );
    for test in typed.tests.iter().filter(|test| {
        test.origin == fipe::resolve::Origin::Host("methods".into())
    }) {
        println!(
            "NESTED_ROW_TYPED_TEST owner={:?} value={:?} recorded={:?}",
            test.owner,
            test.value,
            test.expression
                .as_ref()
                .map(|expression| (&expression.origin, expression.value))
        );
    }
    let tables = program.tables.borrow();
    for (member, dispatch) in tables
        .dispatch
        .iter()
        .enumerate()
        .filter(|(_, dispatch)| dispatch.label == "op")
    {
        for (row_index, row) in dispatch.rows.iter().enumerate() {
            let fipe::hir::Implementation::Declared(declaration) = &row.target
            else {
                continue;
            };
            let declaration = &tables.declarations[*declaration];
            if tables.namespaces[declaration.namespace] != "methods" {
                continue;
            }
            println!("NESTED_ROW_IR member={member} row={row_index} declaration={declaration:?} receiver={:?} ty={:?} rawarity={:?} selfspot={:?} input_contract={:?}", row.receiver, row.ty, row.declared_arity, row.receiver_spot, row.input_contract);
            assert_eq!(row.declared_arity, Some(2));
            assert_eq!(row.receiver_spot, Some(1));
            if let Some(entry) = row.input_contract {
                println!(
                    "NESTED_ROW_INPUT_ENTRY entry={entry} predicate={:?}",
                    tables.entries[entry].predicate
                );
            } else {
                println!("NESTED_ROW_INPUT_ENTRY ABSENT");
            }
        }
    }
    for (index, test) in tables.tests.iter().enumerate().filter(|(_, test)| {
        tables.namespaces[test.namespace] == "methods"
            && NESTED_ROW_METHODS.get(test.span.start..test.span.end)
                == Some("is_sorted self")
    }) {
        println!("NESTED_ROW_IR_SORTED_TEST index={index} parameters={:?} body={:?} span={:?}", test.parameters, program.tests[index], test.span);
    }
}

fn nested_row_selected(machine: &Machine, meaning: &str, requested: usize) {
    use fipe::{hir::Type, value::Value, vm::Frame};
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    for (index, value) in machine.globals() {
        let definition = &tables.definitions[index];
        println!("NESTED_ROW_GLOBAL index={index} namespace={} label={} value={value:?}", tables.namespaces[definition.namespace], definition.label);
    }
    let globals: Vec<_> = machine
        .globals()
        .filter(|(index, _)| {
            let definition = &tables.definitions[*index];
            tables.namespaces[definition.namespace] == "main"
                && definition.label == "relay"
        })
        .collect();
    let mut observed = Vec::new();
    if let [(_, Value::Function(function))] = globals.as_slice() {
        let adapters: Vec<_> = joined
            .receiver_adapters
            .iter()
            .filter(|adapter| adapter.body == function.body)
            .collect();
        let [adapter] = adapters.as_slice() else {
            panic!("actual retained relay receiver adapter")
        };
        observed.push((*adapter, function.meanings.as_slice()));
    } else {
        println!(
            "NESTED_ROW_RELAY_NOT_RETAINED_AS_FUNCTION observed={globals:?}"
        );
    }
    for frame in machine.frames() {
        let Frame::Body(frame) = frame else { continue };
        let root = &tables.nodes[joined.bodies[frame.body].node];
        println!("NESTED_ROW_FRAME body={} namespace={} span={:?} hidden={:?} meanings={:?}", frame.body, tables.namespaces[root.namespace], root.span, joined.bodies[frame.body].hidden, frame.meanings);
        for adapter in joined
            .receiver_adapters
            .iter()
            .filter(|adapter| adapter.body == frame.body)
        {
            let row = &tables.dispatch[adapter.member].rows[adapter.row];
            if matches!(&row.target, fipe::hir::Implementation::Declared(declaration) if *declaration == requested)
            {
                observed.push((adapter, frame.meanings.as_slice()));
            }
        }
    }
    if observed.is_empty() {
        println!("NESTED_ROW_SELECTED_CONTEXT_NOT_RETAINED");
    }
    for (adapter, meanings) in observed {
        let row = &tables.dispatch[adapter.member].rows[adapter.row];
        let fipe::hir::Implementation::Declared(declaration) = &row.target
        else {
            panic!("actual declared row")
        };
        assert_eq!(*declaration, requested);
        assert_eq!(
            tables.namespaces[tables.declarations[*declaration].namespace],
            "methods"
        );
        assert_eq!(tables.declarations[*declaration].label, "op");
        assert_eq!(row.receiver_spot, Some(1));
        assert_eq!(joined.bodies[adapter.body].arity, 2);
        let context = joined.receiver_contexts[adapter.body].as_ref().unwrap();
        let Type::Meaning {
            index: row_meaning,
            arguments: row_arguments,
        } = &row.receiver
        else {
            panic!("actual M<T> row receiver")
        };
        let [Type::Parameter(parameter)] = row_arguments.as_slice() else {
            panic!("one exact row receiver binder")
        };
        let Type::Meaning {
            index: actual_meaning,
            arguments: actual_arguments,
        } = &meanings[context.receiver_meaning]
        else {
            panic!("actual captured receiver meaning")
        };
        assert_eq!(actual_meaning, row_meaning);
        let [Type::Meaning {
            index: actual,
            arguments,
        }] = actual_arguments.as_slice()
        else {
            panic!("actual selected T")
        };
        assert!(arguments.is_empty());
        assert_eq!(
            tables.namespaces[tables.meanings[*actual].namespace],
            "prelude"
        );
        assert_eq!(tables.meanings[*actual].label, meaning);
        println!("NESTED_ROW_SELECTED member={} row={} adapter={} row_parameter={parameter} actual_T={:?} input_contract={:?} input_parameters={:?} hidden={:?} meanings={meanings:?}", adapter.member, adapter.row, adapter.body, actual_arguments[0], context.input_contract, context.input_parameters, joined.bodies[adapter.body].hidden);
    }
}

fn observe_nested_row_test(
    machine: &Machine,
    frame: &fipe::vm::BodyFrame,
    test: Option<usize>,
    meaning: &str,
) {
    let test = test.expect("observed Test body has an actual source Test");
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    println!(
        "NESTED_ROW_ACTUAL_TEST body={} hidden={:?} meanings={:?}",
        frame.body, joined.bodies[frame.body].hidden, frame.meanings
    );
    for parameter in &tables.tests[test].parameters {
        let position = joined.bodies[frame.body]
            .hidden
            .iter()
            .position(|known| known == parameter)
            .expect("actual Test binder in body hidden");
        let fipe::hir::Type::Meaning { index, arguments } =
            &frame.meanings[position]
        else {
            panic!("concrete Test witness")
        };
        assert!(arguments.is_empty());
        assert_eq!(
            tables.namespaces[tables.meanings[*index].namespace],
            "prelude"
        );
        assert_eq!(tables.meanings[*index].label, meaning);
    }
    assert!(!tables.tests[test].parameters.is_empty());
}

fn nested_row_received_function(
    machine: &Machine,
    meaning: &str,
    declaration: usize,
    arguments: &[super::Value],
    marker: &super::Value,
) -> std::rc::Rc<fipe::value::Closure> {
    use fipe::value::Value;
    nested_row_selected(machine, meaning, declaration);
    let [Value::Function(function), Value::Record(receiver)] = arguments else {
        panic!("actual Function and self-last receiver")
    };
    assert_eq!(receiver.fields.as_slice(), core::slice::from_ref(marker));
    let tables = machine.program().unwrap().tables.borrow();
    assert_eq!(
        tables.namespaces[tables.meanings[receiver.meaning].namespace],
        "methods"
    );
    assert_eq!(tables.meanings[receiver.meaning].label, "M");
    println!(
        "NESTED_ROW_RECEIVED_FUNCTION body={} guards={:?} filled={:?}",
        function.body, function.guards, function.filled
    );
    function.clone()
}

fn assert_nested_row_result(
    machine: &Machine,
    healthy: bool,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
    test: Option<usize>,
    tested: bool,
    lambda_entered: bool,
) {
    use fipe::value::Value;
    assert_eq!(
        calls,
        ["methods.op", "host.after", "host.recall", "host.arg"]
    );
    if healthy {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert!(
            tested,
            "real Sorted predicate must execute on admitted function input"
        );
        assert!(lambda_entered);
    } else {
        let fault = result
            .expect_err("reversed input must be refused by the function guard");
        let Reason::Failed { entry, .. } = &fault.reason else {
            panic!("actual Sorted semantic failure: {fault:?}")
        };
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        println!("NESTED_ROW_FAULT namespace={} span={:?} entry={entry} predicate={:?}", tables.namespaces[fault.namespace], fault.span, tables.entries[*entry].predicate);
        assert!(tested, "actual source-owned Sorted Test frame executes");
        let test = test
            .expect("terminal refusal must identify the actual methods Test");
        assert!(bound_order_test_ids(&tables.entries[*entry].predicate)
            .contains(&test));
        assert!(!lambda_entered, "refusal precedes xs=>7 body entry");
    }
}

fn nested_row_fixture(
    strings: bool,
    healthy: bool,
) -> (
    &'static str,
    &'static str,
    &'static str,
    Vec<super::Value>,
    super::Value,
) {
    use fipe::value::Value;
    if strings {
        (
            NESTED_ROW_MAIN_STRING,
            NESTED_ROW_HOST_STRING,
            "String",
            if healthy {
                vec![Value::text("a"), Value::text("b")]
            } else {
                vec![Value::text("b"), Value::text("a")]
            },
            Value::text("tag"),
        )
    } else {
        (
            NESTED_ROW_MAIN_INTEGER,
            NESTED_ROW_HOST_INTEGER,
            "Integer",
            if healthy {
                vec![Value::Int(1), Value::Int(2)]
            } else {
                vec![Value::Int(2), Value::Int(1)]
            },
            Value::Int(7),
        )
    }
}

fn nested_row_program(source: &str, host: &str) -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations.module("methods", NESTED_ROW_METHODS).unwrap();
    declarations.module("host", host).unwrap();
    let module = parse(lex(source)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    nested_row_metadata(&typed, &program);
    program
}

fn nested_row_test(machine: &Machine) -> (Option<usize>, Option<usize>) {
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        let tests: Vec<_> = tables
            .tests
            .iter()
            .enumerate()
            .filter_map(|(index, test)| {
                (tables.namespaces[test.namespace] == "methods"
                    && NESTED_ROW_METHODS.get(test.span.start..test.span.end)
                        == Some("is_sorted self"))
                .then_some(index)
            })
            .collect();
        match tests.as_slice() {
            [] => (None, None),
            [test] => (Some(*test), joined.tests[*test]),
            _ => panic!("ambiguous methods Sorted source tests: {tests:?}"),
        }
    }
}

fn nested_row_host_reply(
    label: &str,
    stored_function: Option<&super::Value>,
    values: &[super::Value],
) -> super::Value {
    use fipe::value::Value;
    match label {
        "after" => Value::Int(7),
        "recall" => {
            let value =
                stored_function.expect("actual op input stored before recall");
            println!("NESTED_ROW_RECALL exact_stored={value:?}");
            value.clone()
        }
        "arg" => Value::seq(values.to_vec()),
        _ => panic!("unexpected callback"),
    }
}

fn nested_row_function_input_case(strings: bool, healthy: bool) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::{Frame, Stop},
    };
    let (source, host, meaning, values, marker) =
        nested_row_fixture(strings, healthy);
    println!(
        "NESTED_ROW_CASE meaning={meaning} healthy={healthy} source={source:?}"
    );
    let program = nested_row_program(source, host);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let (test, test_body) = nested_row_test(&machine);
    println!("NESTED_ROW_JOINED_TEST test={test:?} body={test_body:?}");
    let mut tested = false;
    let mut lambda_body = None;
    let mut stored_function = None;
    let mut lambda_entered = false;
    let mut calls = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if let Some(Frame::Body(frame)) = machine.frames().last() {
            if Some(frame.body) == lambda_body {
                lambda_entered = true;
            }
            if Some(frame.body) == test_body {
                observe_nested_row_test(&machine, frame, test, meaning);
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
                let joined = machine.program().unwrap();
                let (namespace, label) = {
                    let tables = joined.tables.borrow();
                    let declaration = &tables.declarations[declaration];
                    (
                        tables.namespaces[declaration.namespace].clone(),
                        declaration.label.clone(),
                    )
                };
                println!("NESTED_ROW_CALLBACK namespace={namespace} label={label} arguments={arguments:?}");
                let reply = if namespace == "methods" {
                    assert_eq!(label, "op");
                    let function = nested_row_received_function(
                        &machine,
                        meaning,
                        declaration,
                        &arguments,
                        &marker,
                    );
                    lambda_body = Some(function.body);
                    stored_function = Some(Value::Function(function));
                    Value::Int(7)
                } else {
                    assert_eq!(namespace, "host");
                    assert_eq!(arguments, [Value::Unit]);
                    nested_row_host_reply(
                        &label,
                        stored_function.as_ref(),
                        &values,
                    )
                };
                calls.push(format!("{namespace}.{label}"));
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                println!("NESTED_ROW_DONE meaning={meaning} healthy={healthy} result={result:?} calls={calls:?} tested={tested} lambda_entered={lambda_entered} charged={}", machine.charged());
                assert!(
                    lambda_body.is_some(),
                    "Host recalled the exact actual request Function"
                );
                assert_nested_row_result(
                    &machine,
                    healthy,
                    result,
                    &calls,
                    test,
                    tested,
                    lambda_entered,
                );
                return;
            }
            Stop::Request(other) => panic!("typed callbacks only: {other:?}"),
        }
    }
    panic!("bounded nested function-input observer must finish");
}

#[test]
fn declared_nested_function_retrieval_integer_healthy_diagnostic() {
    nested_row_function_input_case(false, true);
}
#[test]
fn declared_nested_function_retrieval_integer_reversed_diagnostic() {
    nested_row_function_input_case(false, false);
}
#[test]
fn declared_nested_function_retrieval_string_healthy_diagnostic() {
    nested_row_function_input_case(true, true);
}
#[test]
fn declared_nested_function_retrieval_string_reversed_diagnostic() {
    nested_row_function_input_case(true, false);
}
