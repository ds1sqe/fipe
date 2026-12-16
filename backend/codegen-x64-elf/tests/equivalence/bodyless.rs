//! Bodyless wrapper callbacks, predicates, unbound rows and partial application.

use super::*;

fn assert_bodyless_wrapper_vm(
    vm: &mut Machine,
    program: &Program,
    declaration: usize,
    yes: &Value,
) -> Value {
    let Outcome::Request(Request::Call {
        declaration: actual,
        arguments,
        ..
    }) = vm.run(program)
    else {
        panic!(
            "VM must invoke wrapper-owned Eq before unequal payload fallback"
        )
    };
    assert_eq!(actual, declaration);
    assert_eq!(arguments.len(), 2);
    assert!(arguments
        .iter()
        .all(|value| matches!(value, Value::Packed(_))));
    let Outcome::Done(Ok(vm_value)) =
        vm.reply(program, Reply::Value(Ok(yes.clone())))
    else {
        panic!("VM accepts real Eq reply")
    };
    assert_eq!(&vm_value, yes);
    vm_value
}

#[test]
fn bodyless_ordinary_wrapper_eq_keeps_its_host_callback() {
    let header =
        "pub type Key: Eq\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool }";
    let source = "use probe\ntype P: probe.Key { n: Integer }\nx: probe.Key = P 1\ny: probe.Key = P 2\n(x, 0) == (y, 0)";
    let (unit, program) =
        Unit::new(source, vec![("probe".into(), header.into())], vec![])
            .expect(
                "ordinary bodyless wrapper is admitted by native Unit::compile",
            );
    let (declaration, yes) = {
        let tables = program.tables.borrow();
        assert!(!tables.has_resources);
        let key = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Key")
            .unwrap();
        let declaration = tables.dispatch.iter().filter(|member| member.label == "eq").flat_map(|member| &member.rows).find_map(|row| {
            if matches!(row.receiver, hir::Type::Meaning { index, .. } if index == key) {
                if let hir::Implementation::Declared(declaration) = row.target { return Some(declaration); }
            }
            None
        }).expect("actual Key-owned bodyless Host eq row");
        (declaration, value::Prelude::new(&tables).bool(true))
    };
    let mut vm = Machine::new(None);
    let vm_value =
        assert_bodyless_wrapper_vm(&mut vm, &program, declaration, &yes);
    let executable =
        common::executable("bodyless-ordinary-wrapper-eq", &unit, &program);
    let mut child = PipeChild::new(
        Command::new("sh")
            .args(["-c", "exec \"$0\" 3>&1 4<&0 1>&2 0</dev/null"])
            .arg(&executable)
            .env_remove("FIPE_BUDGET")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut frames = child.stdout.take().unwrap();
    let mut replies = child.stdin.take().unwrap();
    let mut calls = 0;
    let native_value = loop {
        let mut length = [0; 8];
        frames.read_exact(&mut length).unwrap();
        let mut payload =
            vec![0; usize::try_from(u64::from_le_bytes(length)).unwrap()];
        frames.read_exact(&mut payload).unwrap();
        match Frame::decode(&payload).unwrap() {
            Frame::Call {
                request:
                    Request::Call {
                        declaration: actual,
                        arguments,
                        ..
                    },
                ..
            } => {
                assert_eq!(actual, declaration);
                assert_eq!(arguments.len(), 2);
                assert!(arguments
                    .iter()
                    .all(|value| matches!(value, Value::Packed(_))));
                calls += 1;
                assert!(calls <= 1, "one actual comparison");
                if let Err(error) = pipe_reply(&mut replies, &Ok(yes.clone())) {
                    drop(replies);
                    drop(frames);
                    drop(child);
                    panic!("wrapper reply failed before completion: {error}");
                }
            }
            Frame::Done { result, .. } => break result.unwrap(),
            other @ Frame::Call {
                request: Request::File { .. },
                ..
            } => panic!("unexpected native protocol: {other:?}"),
        }
    };
    drop(replies);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        calls, 1,
        "native must preserve the admitted wrapper-owned Host effect"
    );
    assert_eq!(
        native_value, vm_value,
        "unequal payloads cannot override Host Eq True"
    );
}

// These fixtures retain the public bodyless-row boundary independently of written methods.
const ROW_NATIVE_METHODS: &str =
    "pub type M { pub n: Integer }\nimpl M { op: U8 -> (self: Self) -> U8 }\n";
const ROW_NATIVE_HOST: &str =
    "pub after: () -> Integer\npub arg: () -> Integer\n";
const ROW_NATIVE_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\nf (host.arg ())";
const ROW_NATIVE_SORTED_METHODS: &str = "step = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\npub type Sorted<T: Ord>: Vec<T> where is_sorted self\npub type M<T: Ord> { pub token: T }\nimpl M { op: Sorted<T> -> (self: Self) -> Integer }\n";
const ROW_NATIVE_SORTED_INTEGER: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\nf (host.arg ())\n";
const ROW_NATIVE_SORTED_STRING: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M \"tag\")\nhost.after ()\nf (host.arg ())\n";
const ROW_NATIVE_UNBOUND_METHODS: &str = "pub type Tagged<T>: Integer where self < 10\npub type M { pub token: Integer }\nimpl M { op: Tagged<a> -> (self: Self) -> Integer }\n";
const ROW_NATIVE_PARTIAL_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: U8 -> Integer -> (self: Self) -> Integer }\n";
const ROW_NATIVE_PARTIAL_HOST: &str = "pub after: () -> Integer\npub arg: () -> Integer\npub saved: (Integer -> Integer) -> Integer\n";
const ROW_NATIVE_PARTIAL_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\ng = f (host.arg ())\nhost.saved g\ng 9\n";

fn row_native_reply(
    program: &Program,
    request: &Request,
    input: &Value,
    partial: bool,
) -> Value {
    let (label, arguments) = row_native_call(program, request);
    match label.as_str() {
        "host.after" | "host.saved" => {
            assert_eq!(arguments, [Value::Unit]);
            if label == "host.saved" {
                assert!(partial);
            }
            Value::Int(7)
        }
        "host.arg" => {
            assert_eq!(arguments, [Value::Unit]);
            input.clone()
        }
        "methods.op" => {
            let (actual, receiver) = if partial {
                let [actual, Value::Int(9), Value::Record(receiver)] =
                    arguments
                else {
                    panic!("the actual raw three-spot operation: {arguments:?}")
                };
                (actual, receiver)
            } else {
                let [actual, Value::Record(receiver)] = arguments else {
                    panic!("the actual raw two-spot operation: {arguments:?}")
                };
                (actual, receiver)
            };
            assert_eq!(actual, input);
            assert_eq!(receiver.fields.len(), 1);
            assert!(
                receiver.fields[0] == Value::Int(7)
                    || receiver.fields[0] == Value::text("tag")
            );
            if matches!(input, Value::Int(3)) && !partial {
                Value::Int(3)
            } else {
                Value::Int(7)
            }
        }
        _ => panic!("no extra callback is admitted: {label}"),
    }
}

fn row_native_u8_failed(program: &Program, source: &str, run: &HostRun) {
    let fault = run
        .0
        .as_ref()
        .expect_err("300 is refused before the bodyless operation");
    let Reason::Failed { entry, value } = &fault.reason else {
        panic!("{fault:?}")
    };
    assert_eq!(value, "300");
    let tables = program.tables.borrow();
    assert_eq!(tables.entries[*entry].label, "U8");
    assert_eq!(tables.namespaces[fault.namespace], "main");
    assert!(
        fault.span.start < fault.span.end && fault.span.end <= source.len()
    );
    assert_eq!(run.4, 1);
}

fn row_native_closed_call(program: &Program, source: &str) {
    let text = "f (host.arg ())";
    let start = source.find(text).unwrap();
    let tables = program.tables.borrow();
    assert!(
        program
            .bodies
            .iter()
            .any(|body| body.blocks.iter().any(|block| {
                matches!(&block.terminator, mir::Terminator::Call {
            callee: mir::Callee::Value(_), args, ..
        } if args.len() == 1)
                    && block.nodes.last().is_some_and(|node| {
                        let node = &tables.nodes[*node];
                        tables.namespaces[node.namespace] == "main"
                            && node.span.start == start
                            && node.span.end == start + text.len()
                    })
            })),
        "actual source-owned closed Value call supplies one argument"
    );
}

fn row_native_partial_observe(argument: i64) {
    let (_, program) = Unit::new(
        ROW_NATIVE_PARTIAL_MAIN,
        vec![
            ("host".into(), ROW_NATIVE_PARTIAL_HOST.into()),
            ("methods".into(), ROW_NATIVE_PARTIAL_METHODS.into()),
        ],
        vec![],
    )
    .expect("the original saved-Function VM fixture must be admitted");
    row_native_closed_call(&program, ROW_NATIVE_PARTIAL_MAIN);
    let input = Value::Int(argument);
    let mut saved = false;
    let whole = host_run_vm_observed(&program, None, |machine, request| {
        let joined = machine.program().unwrap();
        let (label, arguments) = row_native_call(joined, request);
        if label == "host.saved" {
            assert_eq!(
                argument, 3,
                "invalid input is refused before the saved partial escapes"
            );
            let [Value::Function(partial)] = arguments else {
                panic!("actual saved Function")
            };
            assert!(joined
                .receiver_adapters
                .iter()
                .any(|adapter| adapter.body == partial.body));
            assert_eq!(joined.bodies[partial.body].arity, 3);
            assert_eq!(
                partial.filled.len(),
                2,
                "same adapter rather than an open wrapper"
            );
            assert!(
                matches!(&partial.filled[0], Value::Record(receiver) if receiver.fields == [Value::Int(7)])
            );
            assert_eq!(partial.filled[1], Value::Int(3));
            saved = true;
            Value::Int(7)
        } else {
            row_native_reply(joined, request, &input, true)
        }
    });
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| row_native_call(&program, request).0)
        .collect();
    if argument == 3 {
        assert!(saved);
        assert_eq!(whole.0, Ok(Value::Int(7)));
        assert_eq!(
            labels,
            ["host.after", "host.arg", "host.saved", "methods.op"]
        );
    } else {
        assert!(!saved);
        row_native_u8_failed(&program, ROW_NATIVE_PARTIAL_MAIN, &whole);
        assert_eq!(labels, ["host.after", "host.arg"]);
    }
}

fn row_native_case(
    name: &str,
    sources: (&str, &str, &str),
    input: &Value,
    healthy: bool,
    partial: bool,
) {
    let (methods, source, host) = sources;
    let (unit, program) = Unit::new(
        source,
        vec![
            ("host".into(), host.into()),
            ("methods".into(), methods.into()),
        ],
        vec![],
    )
    .expect("the exact bodyless-row fixture is source-admitted");
    assert!(!program.tables.borrow().has_resources);
    if partial {
        row_native_closed_call(&program, source);
    }
    let on_vm = |budget| {
        host_run_vm(&program, budget, |request| {
            row_native_reply(&program, request, input, partial)
        })
    };
    let whole = on_vm(None);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| row_native_call(&program, request).0)
        .collect();
    if healthy {
        assert_eq!(
            whole.0,
            Ok(if partial {
                Value::Int(7)
            } else {
                Value::Int(3)
            })
        );
        assert_eq!(whole.4, 0);
        assert_eq!(
            labels,
            if partial {
                vec!["host.after", "host.arg", "host.saved", "methods.op"]
            } else {
                vec!["host.after", "host.arg", "methods.op"]
            }
        );
    } else {
        assert_eq!(
            labels,
            ["host.after", "host.arg"],
            "refusal precedes sentinel and operation callbacks"
        );
        row_native_u8_failed(&program, source, &whole);
    }
    let executable = common::executable(name, &unit, &program);
    let on_native = |budget| {
        host_run_native(&executable, budget, |request| {
            row_native_reply(&program, request, input, partial)
        })
    };
    current_callable_assert_parity(name, &whole, on_vm, on_native);
}

fn row_native_u8(argument: i64) {
    row_native_case(
        &format!("bodyless-u8-{argument}"),
        (ROW_NATIVE_METHODS, ROW_NATIVE_MAIN, ROW_NATIVE_HOST),
        &Value::Int(argument),
        argument == 3,
        false,
    );
}

/// The checked producer refuses the `Sorted` refinement, whose predicate
/// is a definition of its host module, so no native start, which checks
/// the program again, runs it: the unit is refused before any host
/// operation, healthy input or not.
fn row_native_sorted(strings: bool, _healthy: bool) {
    let (source, ty) = if strings {
        (ROW_NATIVE_SORTED_STRING, "String")
    } else {
        (ROW_NATIVE_SORTED_INTEGER, "Integer")
    };
    let host = format!("pub after: () -> Integer\npub arg: () -> Vec<{ty}>\n");
    let refused = Unit::new(
        source,
        vec![
            ("host".into(), host),
            ("methods".into(), ROW_NATIVE_SORTED_METHODS.into()),
        ],
        vec![],
    )
    .err();
    assert!(
        refused.as_deref().is_some_and(|error| error.starts_with(
            "main: error[ADM028] admission.invalid-declaration: invalid \
             declaration contract reported at module index "
        )),
        "{refused:?}"
    );
}

fn row_native_partial_sentinel(argument: i64) {
    // Function inputs are not representable in the existing native Call codec.
    // The original VM fixture above proves the actual partial before this scalar sentinel variant.
    row_native_partial_observe(argument);
    let host = ROW_NATIVE_PARTIAL_HOST.replace(
        "pub saved: (Integer -> Integer) -> Integer",
        "pub saved: () -> Integer",
    );
    let source =
        ROW_NATIVE_PARTIAL_MAIN.replace("host.saved g", "host.saved ()");
    row_native_case(
        &format!("bodyless-partial-sentinel-{argument}"),
        (ROW_NATIVE_PARTIAL_METHODS, &source, &host),
        &Value::Int(argument),
        argument == 3,
        true,
    );
}

#[test]
fn bodyless_row_u8_accepts_before_host_operation() {
    row_native_u8(3);
}
#[test]
fn bodyless_row_u8_refuses_before_host_operation() {
    row_native_u8(300);
}
#[test]
fn bodyless_row_sorted_integer_accepts_before_host_operation() {
    row_native_sorted(false, true);
}
#[test]
fn bodyless_row_sorted_integer_refuses_before_host_operation() {
    row_native_sorted(false, false);
}
#[test]
fn bodyless_row_sorted_string_accepts_before_host_operation() {
    row_native_sorted(true, true);
}
#[test]
fn bodyless_row_sorted_string_refuses_before_host_operation() {
    row_native_sorted(true, false);
}
#[test]
fn bodyless_row_partial_sentinel_accepts_after_actual_adapter_partial() {
    row_native_partial_sentinel(3);
}
#[test]
fn bodyless_row_partial_sentinel_refuses_before_saved_and_operation() {
    row_native_partial_sentinel(300);
}

#[test]
fn bodyless_row_unbound_predicate_refuses_before_all_callbacks() {
    let (unit, program) = Unit::new(
        ROW_NATIVE_MAIN,
        vec![
            ("host".into(), ROW_NATIVE_HOST.into()),
            ("methods".into(), ROW_NATIVE_UNBOUND_METHODS.into()),
        ],
        vec![],
    )
    .expect("the exact unbound predicate fixture is admitted");
    let on_vm = |budget| {
        host_run_vm(&program, budget, |request| {
            panic!("missing predicate witness precedes every callback: {request:?}")
        })
    };
    let whole = on_vm(None);
    assert!(whole.1.is_empty());
    let fault = whole.0.as_ref().unwrap_err();
    assert_eq!(
        fault.reason,
        Reason::Host("missing predicate witness".into())
    );
    let tables = program.tables.borrow();
    assert_eq!(tables.namespaces[fault.namespace], "main");
    assert!(
        fault.span.start < fault.span.end
            && fault.span.end <= ROW_NATIVE_MAIN.len()
    );
    drop(tables);
    assert_eq!(whole.4, 1);
    let executable =
        common::executable("bodyless-unbound-predicate", &unit, &program);
    let on_native = |budget| {
        host_run_native(&executable, budget, |request| {
            panic!("no callback on native missing witness: {request:?}")
        })
    };
    current_callable_assert_parity(
        "bodyless-unbound-predicate",
        &whole,
        on_vm,
        on_native,
    );
}
