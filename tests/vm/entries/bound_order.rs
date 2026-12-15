//! Argument order and holes in bound declared rows.
use super::*;

const BOUND_ORDER_NEXT_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\nf (host.arg ()) (host.later ())\n";
const BOUND_ORDER_NEXT_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: U8 -> Integer -> (self: Self) -> Integer }\n";
const BOUND_ORDER_NEXT_HOST: &str = "pub after: () -> Integer\npub arg: () -> Integer\npub later: () -> Integer\n";
const BOUND_ORDER_HOLE_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\ng = f (host.arg ())\nhost.saved g\nTrue | g\n";
const BOUND_ORDER_HOLE_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: (enabled: Bool) -> (n: U8) -> (self: Self) -> Integer }\n";
const BOUND_ORDER_HOLE_HOST: &str = "pub after: () -> Integer\npub arg: () -> Integer\npub saved: (Bool -> Integer) -> Integer\n";

fn bound_order_metadata(
    module: &fipe::ast::Module,
    typed: &fipe::typed::Typed,
    program: &fipe::mir::Program,
    source: &str,
    hole: bool,
) {
    use fipe::ast::{Entry, ExprKind};
    let text = if hole {
        "f (host.arg ())"
    } else {
        "f (host.arg ()) (host.later ())"
    };
    let start = source.find(text).unwrap();
    let matching: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            let Entry::Line(id) = entry else { return None };
            let expression = module.expr(*id).unwrap();
            let expression =
                if let ExprKind::Bind { value, .. } = &expression.kind {
                    module.expr(*value).unwrap()
                } else {
                    expression
                };
            (expression.span.start == start
                && expression.span.end == start + text.len())
            .then_some(expression)
        })
        .collect();
    println!(
        "BOUND_ORDER_AST matching={} target={text:?}",
        matching.len()
    );
    let [expression] = matching.as_slice() else {
        panic!("one exact source-owned call")
    };
    let ExprKind::Call {
        callee,
        arguments,
        style,
    } = &expression.kind
    else {
        panic!("actual ungrouped AST Call")
    };
    let callee = module.expr(*callee).unwrap();
    println!("BOUND_ORDER_AST_CALL callee={:?} count={} style={style:?} args={arguments:?}", source.get(callee.span.start..callee.span.end), arguments.len());
    assert_eq!(source.get(callee.span.start..callee.span.end), Some("f"));
    assert_eq!(arguments.len(), if hole { 1 } else { 2 });
    let key = (expression.span.start, expression.span.end);
    let bound = typed.bound.get(&key).expect("actual call Bound");
    println!("BOUND_ORDER_TYPED key={key:?} bound={bound:?} selected={:?} access={:?} callee_type={:?}", typed.selected.get(&key), typed.accesses.get(&key), typed.callee_types.get(&key));
    assert!(typed.member_contracts.is_empty(), "no written-provider contract substitutes for the selected bodyless row");
    assert!(bound.defaults.is_empty());
    assert!(bound.applied.is_empty());
    assert_eq!(bound.open, if hole { vec![0] } else { vec![] });
    assert_eq!(
        bound
            .supplies
            .iter()
            .map(|(spot, _)| *spot)
            .collect::<Vec<_>>(),
        if hole { vec![1] } else { vec![0, 1] }
    );
    let tables = program.tables.borrow();
    let calls: Vec<_> = tables
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(index, node)| {
            let fipe::hir::Kind::Call {
                callee,
                slots,
                supplies,
                defaults,
                open,
            } = &node.kind
            else {
                return None;
            };
            (tables.namespaces[node.namespace] == "main"
                && node.span.start == key.0
                && node.span.end == key.1)
                .then_some((index, *callee, slots, supplies, defaults, open))
        })
        .collect();
    println!("BOUND_ORDER_IR count={} calls={calls:?}", calls.len());
    assert!(!calls.is_empty(), "actual matching IR call must exist");
    for (index, callee, slots, supplies, defaults, open) in calls {
        println!("BOUND_ORDER_IR_CALL node={index} callee_kind={:?} slots={slots:?} supplies={supplies:?} defaults={defaults:?} open={open:?}", tables.nodes[callee].kind);
        assert!(defaults.is_empty());
        assert_eq!(*open, bound.open);
        assert_eq!(
            supplies
                .iter()
                .map(|supply| supply.spot)
                .collect::<Vec<_>>(),
            bound
                .supplies
                .iter()
                .map(|(spot, _)| *spot)
                .collect::<Vec<_>>()
        );
        assert!(supplies.iter().all(|supply| !supply.element));
    }
}

fn bound_order_selected_entry(machine: &Machine) -> usize {
    use fipe::value::Value;
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let globals: Vec<_> = machine
        .globals()
        .filter(|(index, _)| {
            let definition = &tables.definitions[*index];
            tables.namespaces[definition.namespace] == "main"
                && definition.label == "f"
        })
        .collect();
    let [(_, Value::Function(function))] = globals.as_slice() else {
        panic!("actual current bound method f")
    };
    let adapters: Vec<_> = joined
        .receiver_adapters
        .iter()
        .filter(|adapter| adapter.body == function.body)
        .collect();
    let [adapter] = adapters.as_slice() else {
        panic!("actual f identifies one joined adapter")
    };
    let row = &tables.dispatch[adapter.member].rows[adapter.row];
    let fipe::hir::Implementation::Declared(declaration) = &row.target else {
        panic!("actual selected bodyless row")
    };
    let declaration = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declaration.namespace], "methods");
    assert_eq!(declaration.label, "op");
    assert_eq!(row.receiver_spot, Some(2));
    let context = joined.receiver_contexts[function.body].as_ref().unwrap();
    let entry = row
        .input_contract
        .expect("actual selected row owns an input contract");
    assert_eq!(context.input_contract, Some(entry));
    println!("BOUND_ORDER_ACTUAL_ROW member={} row={} body={} raw_arity={} filled={:?} self_spot={} entry={entry} parameters={:?} predicate={:?}", adapter.member, adapter.row, function.body, joined.bodies[function.body].arity, function.filled, adapter.receiver_spot, context.input_parameters, tables.entries[entry].predicate);
    assert_eq!(joined.bodies[function.body].arity, 3);
    assert_eq!(function.filled.len(), 1);
    assert!(
        matches!(&function.filled[0], Value::Record(receiver) if receiver.fields == [Value::Int(7)])
    );
    entry
}

fn bound_order_operation(
    joined: &fipe::mir::Program,
    arguments: &[super::Value],
    hole: bool,
    argument: i64,
) {
    use fipe::value::Value;
    let [first, second, Value::Record(receiver)] = arguments else {
        panic!("actual three raw spots")
    };
    assert_eq!(receiver.fields, [Value::Int(7)]);
    if hole {
        let Value::Record(boolean) = first else {
            panic!("actual Bool record")
        };
        let tables = joined.tables.borrow();
        let meaning = &tables.meanings[boolean.meaning];
        assert_eq!(tables.namespaces[meaning.namespace], "prelude");
        assert_eq!(meaning.label, "Bool");
        assert_eq!(meaning.constructors[boolean.constructor].label, "True");
        assert!(boolean.fields.is_empty());
        assert_eq!(second, &Value::Int(argument));
    } else {
        assert_eq!(first, &Value::Int(argument));
        assert_eq!(second, &Value::Int(9));
    }
}

fn bound_order_result(
    machine: &Machine,
    hole: bool,
    argument: i64,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
    selected_entry: Option<usize>,
) {
    use fipe::value::Value;
    println!("BOUND_ORDER_DONE hole={hole} argument={argument} result={result:?} calls={calls:?} charged={}", machine.charged());
    let entry =
        selected_entry.expect("actual row captured before argument effects");
    if argument == 3 {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert_eq!(
            calls,
            if hole {
                vec!["host.after", "host.arg", "host.saved", "methods.op"]
            } else {
                vec!["host.after", "host.arg", "host.later", "methods.op"]
            }
        );
    } else {
        assert_eq!(argument, 300);
        let fault =
            result.expect_err("the exact selected U8 contract refuses 300");
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        println!(
            "BOUND_ORDER_FAULT namespace={} span={:?} reason={:?}",
            tables.namespaces[fault.namespace], fault.span, fault.reason
        );
        let Reason::Failed {
            entry: failed,
            value,
        } = &fault.reason
        else {
            panic!("actual semantic U8 refusal")
        };
        assert_eq!(value, "300");
        assert_eq!(
            *failed, entry,
            "actual failure belongs to the selected row input contract"
        );
        assert_eq!(tables.entries[*failed].label, "U8");
        let row_tests = bound_order_test_ids(&tables.entries[entry].predicate);
        let failed_tests =
            bound_order_test_ids(&tables.entries[*failed].predicate);
        println!("BOUND_ORDER_TEST_IDENTITY row={row_tests:?} failed={failed_tests:?}");
        assert!(!failed_tests.is_empty());
        assert!(
            failed_tests.iter().all(|test| row_tests.contains(test)),
            "failure uses the selected row's actual semantic test"
        );
        assert_eq!(calls, ["host.after", "host.arg"], "required refusal before later/saved/op, not merely before operation");
    }
}

fn bound_order_program(
    source: &str,
    methods: &str,
    host: &str,
    hole: bool,
) -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations.module("methods", methods).unwrap();
    declarations.module("host", host).unwrap();
    let module = parse(lex(source)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    bound_order_metadata(&module, &typed, &program, source, hole);
    program
}

fn bound_order_saved(joined: &fipe::mir::Program, arguments: &[super::Value]) {
    use fipe::value::Value;
    let [Value::Function(function)] = arguments else {
        panic!("actual remaining Bool function")
    };
    println!(
        "BOUND_ORDER_SAVED body={} arity={} filled={:?} captures={:?}",
        function.body,
        joined.bodies[function.body].arity,
        function.filled,
        function.captures
    );
    assert_eq!(joined.bodies[function.body].arity, 1);
    assert!(function.captures.iter().any(|capture| matches!(capture, Value::Function(original) if joined.receiver_adapters.iter().any(|adapter| adapter.body == original.body))), "nonprefix wrapper captures the actual selected adapter");
}

fn bound_order_case(hole: bool, argument: i64) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    let (source, methods, host) = if hole {
        (
            BOUND_ORDER_HOLE_MAIN,
            BOUND_ORDER_HOLE_METHODS,
            BOUND_ORDER_HOLE_HOST,
        )
    } else {
        (
            BOUND_ORDER_NEXT_MAIN,
            BOUND_ORDER_NEXT_METHODS,
            BOUND_ORDER_NEXT_HOST,
        )
    };
    println!(
        "BOUND_ORDER_CASE hole={hole} argument={argument} source={source:?}"
    );
    let program = bound_order_program(source, methods, host, hole);
    let mut machine = Machine::new(Some(1 << 20));
    let mut outcome = machine.run(&program);
    let mut calls = Vec::new();
    let mut selected_entry = None;
    for _ in 0..10 {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                let joined = machine.program().unwrap();
                let (namespace, label) = {
                    let tables = joined.tables.borrow();
                    let declaration = &tables.declarations[declaration];
                    (
                        tables.namespaces[declaration.namespace].clone(),
                        declaration.label.clone(),
                    )
                };
                println!("BOUND_ORDER_CALLBACK hole={hole} argument={argument} namespace={namespace} label={label} args={arguments:?} env={environment:?} charged={}", machine.charged());
                assert!(environment.is_empty());
                let reply = if namespace == "host" {
                    match label.as_str() {
                        "after" => {
                            assert_eq!(arguments, [Value::Unit]);
                            selected_entry =
                                Some(bound_order_selected_entry(&machine));
                            7
                        }
                        "arg" => {
                            assert_eq!(arguments, [Value::Unit]);
                            argument
                        }
                        "later" => {
                            assert!(!hole);
                            assert_eq!(arguments, [Value::Unit]);
                            9
                        }
                        "saved" => {
                            assert!(hole);
                            bound_order_saved(joined, &arguments);
                            7
                        }
                        _ => panic!("unexpected callback"),
                    }
                } else {
                    assert_eq!(namespace, "methods");
                    assert_eq!(label, "op");
                    bound_order_operation(joined, &arguments, hole, argument);
                    7
                };
                calls.push(format!("{namespace}.{label}"));
                outcome = machine
                    .reply(&program, Reply::Value(Ok(Value::Int(reply))));
            }
            Outcome::Done(result) => {
                bound_order_result(
                    &machine,
                    hole,
                    argument,
                    result,
                    &calls,
                    selected_entry,
                );
                return;
            }
            Outcome::Request(other) => {
                panic!("typed callbacks only: {other:?}")
            }
        }
    }
    panic!("bounded diagnostic must finish");
}

#[test]
fn declared_row_next_argument_healthy_diagnostic() {
    bound_order_case(false, 3);
}
#[test]
fn declared_row_next_argument_refuses_before_later_diagnostic() {
    bound_order_case(false, 300);
}
#[test]
fn declared_row_nonprefix_bool_hole_healthy_diagnostic() {
    bound_order_case(true, 3);
}
#[test]
fn declared_row_nonprefix_bool_hole_refuses_before_saved_diagnostic() {
    bound_order_case(true, 300);
}
