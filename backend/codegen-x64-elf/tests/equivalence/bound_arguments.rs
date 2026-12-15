//! Source order and saved arguments for bound bodyless rows.

use super::*;

const NATIVE_BOUND_NEXT_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\nf (host.arg ()) (host.later ())\n";
const NATIVE_BOUND_NEXT_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: U8 -> Integer -> (self: Self) -> Integer }\n";
const NATIVE_BOUND_NEXT_HOST: &str = "pub after: () -> Integer\npub arg: () -> Integer\npub later: () -> Integer\n";
const NATIVE_BOUND_HOLE_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\ng = f (host.arg ())\nhost.saved g\nTrue | g\n";
const NATIVE_BOUND_HOLE_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: (enabled: Bool) -> (n: U8) -> (self: Self) -> Integer }\n";
const NATIVE_BOUND_HOLE_HOST: &str = "pub after: () -> Integer\npub arg: () -> Integer\npub saved: (Bool -> Integer) -> Integer\n";

fn native_bound_selected(machine: &Machine) -> (usize, usize) {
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
        panic!("actual bound method f")
    };
    let adapters: Vec<_> = joined
        .receiver_adapters
        .iter()
        .filter(|adapter| adapter.body == function.body)
        .collect();
    let [adapter] = adapters.as_slice() else {
        panic!("actual joined adapter")
    };
    let row = &tables.dispatch[adapter.member].rows[adapter.row];
    let hir::Implementation::Declared(declaration) = &row.target else {
        panic!("selected bodyless declaration")
    };
    let declaration = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declaration.namespace], "methods");
    assert_eq!(declaration.label, "op");
    assert_eq!(row.receiver_spot, Some(2));
    let entry = row.input_contract.expect("selected row input contract");
    assert_eq!(
        joined.receiver_contexts[function.body]
            .as_ref()
            .unwrap()
            .input_contract,
        Some(entry)
    );
    assert_eq!(joined.bodies[function.body].arity, 3);
    assert_eq!(function.filled.len(), 1);
    assert!(
        matches!(&function.filled[0], Value::Record(receiver) if receiver.fields == [Value::Int(7)])
    );
    println!("NATIVE_BOUND_ROW member={} row={} body={} entry={entry} predicate={:?}", adapter.member, adapter.row, function.body, tables.entries[entry].predicate);
    (entry, function.body)
}

fn native_bound_reply(
    program: &Program,
    request: &Request,
    argument: i64,
    hole: bool,
) -> Value {
    let (label, arguments) = row_native_call(program, request);
    match label.as_str() {
        "host.after" => {
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(7)
        }
        "host.arg" => {
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(argument)
        }
        "host.later" => {
            assert!(!hole);
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(9)
        }
        "host.saved" => {
            assert!(hole);
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(7)
        }
        "methods.op" => {
            let [first, second, Value::Record(receiver)] = arguments else {
                panic!("actual raw three spots")
            };
            assert_eq!(receiver.fields, [Value::Int(7)]);
            if hole {
                let Value::Record(boolean) = first else {
                    panic!("actual Bool Record")
                };
                let tables = program.tables.borrow();
                let meaning = &tables.meanings[boolean.meaning];
                assert_eq!(tables.namespaces[meaning.namespace], "prelude");
                assert_eq!(meaning.label, "Bool");
                assert_eq!(
                    meaning.constructors[boolean.constructor].label,
                    "True"
                );
                assert!(boolean.fields.is_empty());
                assert_eq!(second, &Value::Int(argument));
            } else {
                assert_eq!(first, &Value::Int(argument));
                assert_eq!(second, &Value::Int(9));
            }
            Value::Int(7)
        }
        _ => panic!("no extra Host callback: {label}"),
    }
}

fn native_bound_expected(
    program: &Program,
    source: &str,
    run: &HostRun,
    argument: i64,
    hole: bool,
    entry: usize,
) {
    let labels: Vec<_> = run
        .1
        .iter()
        .map(|(request, _, _)| row_native_call(program, request).0)
        .collect();
    if argument == 3 {
        assert_eq!(run.0, Ok(Value::Int(7)));
        assert_eq!(run.4, 0);
        assert_eq!(
            labels,
            if hole {
                vec!["host.after", "host.arg", "host.saved", "methods.op"]
            } else {
                vec!["host.after", "host.arg", "host.later", "methods.op"]
            }
        );
    } else {
        assert_eq!(argument, 300);
        let fault = run.0.as_ref().expect_err("selected row U8 refuses 300");
        let Reason::Failed {
            entry: failed,
            value,
        } = &fault.reason
        else {
            panic!("{fault:?}")
        };
        assert_eq!(
            *failed, entry,
            "the real joined selected row owns the failure"
        );
        assert_eq!(value, "300");
        let tables = program.tables.borrow();
        assert_eq!(tables.entries[*failed].label, "U8");
        assert_eq!(tables.namespaces[fault.namespace], "main");
        assert!(
            fault.span.start < fault.span.end && fault.span.end <= source.len()
        );
        assert_eq!(run.4, 1);
        assert_eq!(
            labels,
            ["host.after", "host.arg"],
            "required refusal before later/saved/op"
        );
    }
}

fn native_bound_original_hole(argument: i64) -> (Program, HostRun, usize) {
    let (_, program) = Unit::new(
        NATIVE_BOUND_HOLE_MAIN,
        vec![
            ("host".into(), NATIVE_BOUND_HOLE_HOST.into()),
            ("methods".into(), NATIVE_BOUND_HOLE_METHODS.into()),
        ],
        vec![],
    )
    .expect("unchanged measured original Bool-hole fixture");
    let mut selected = None;
    let run = host_run_vm_observed(&program, None, |machine, request| {
        let joined = machine.program().unwrap();
        let (label, arguments) = row_native_call(joined, request);
        if label == "host.after" {
            selected = Some(native_bound_selected(machine));
        }
        if label == "host.saved" {
            let [Value::Function(function)] = arguments else {
                panic!("actual remaining Bool function")
            };
            assert_eq!(joined.bodies[function.body].arity, 1);
            assert!(function.filled.is_empty());
            let (_, original_body) =
                selected.expect("actual selected adapter before saved");
            assert!(function.captures.contains(&Value::Int(argument)));
            assert!(function.captures.iter().any(|capture| matches!(capture, Value::Function(original) if original.body == original_body)), "nonprefix wrapper captures that actual joined adapter");
            println!("NATIVE_BOUND_ORIGINAL_SAVED argument={argument} body={} filled={:?} captures={:?}", function.body, function.filled, function.captures);
            Value::Int(7)
        } else {
            native_bound_reply(joined, request, argument, true)
        }
    });
    println!(
        "NATIVE_BOUND_ORIGINAL_VM argument={argument} observation={run:?}"
    );
    let entry = selected.expect("actual selected row before arg").0;
    (program, run, entry)
}

fn native_bound_case(hole: bool, argument: i64) {
    use std::cell::Cell;
    // Keep the original Function-input VM fixture separate from the scalar native sentinel.
    let original = hole.then(|| native_bound_original_hole(argument));
    let (source, methods, host) = if hole {
        (
            NATIVE_BOUND_HOLE_MAIN.replace("host.saved g", "host.saved ()"),
            NATIVE_BOUND_HOLE_METHODS,
            NATIVE_BOUND_HOLE_HOST.replace(
                "pub saved: (Bool -> Integer) -> Integer",
                "pub saved: () -> Integer",
            ),
        )
    } else {
        (
            NATIVE_BOUND_NEXT_MAIN.to_owned(),
            NATIVE_BOUND_NEXT_METHODS,
            NATIVE_BOUND_NEXT_HOST.to_owned(),
        )
    };
    let (unit, program) = Unit::new(
        &source,
        vec![("host".into(), host), ("methods".into(), methods.into())],
        vec![],
    )
    .expect("exact next fixture or explicit scalar-sentinel derivative");
    assert!(!program.tables.borrow().has_resources);
    let selected_entry = Cell::new(None);
    let on_vm = |budget| {
        let run = host_run_vm_observed(&program, budget, |machine, request| {
            let joined = machine.program().unwrap();
            if row_native_call(joined, request).0 == "host.after" {
                let (entry, _) = native_bound_selected(machine);
                if budget.is_none() {
                    selected_entry.set(Some(entry));
                }
            }
            native_bound_reply(joined, request, argument, hole)
        });
        println!("NATIVE_BOUND_VM hole={hole} argument={argument} budget={budget:?} observation={run:?}");
        run
    };
    let whole = on_vm(None);
    let entry = selected_entry
        .get()
        .expect("actual selected row observed before argument");
    let name = format!("bodyless-bound-order-{hole}-{argument}");
    let executable = common::executable(&name, &unit, &program);
    let on_native = |budget| {
        let run = host_run_native(&executable, budget, |request| {
            native_bound_reply(&program, request, argument, hole)
        });
        println!("NATIVE_BOUND_NATIVE hole={hole} argument={argument} budget={budget:?} observation={run:?}");
        run
    };
    // Measure both backends and all existing cuts before asserting the required timing.
    current_callable_assert_parity(&name, &whole, on_vm, on_native);
    native_bound_expected(&program, &source, &whole, argument, hole, entry);
    if let Some((original_program, original_run, original_entry)) = original {
        native_bound_expected(
            &original_program,
            NATIVE_BOUND_HOLE_MAIN,
            &original_run,
            argument,
            true,
            original_entry,
        );
    }
}

#[test]
fn bodyless_row_next_argument_accepts_in_source_order() {
    native_bound_case(false, 3);
}
#[test]
fn bodyless_row_next_argument_refuses_before_later() {
    native_bound_case(false, 300);
}
#[test]
fn bodyless_row_nonprefix_bool_sentinel_accepts_in_source_order() {
    native_bound_case(true, 3);
}
#[test]
fn bodyless_row_nonprefix_bool_sentinel_refuses_before_saved() {
    native_bound_case(true, 300);
}
