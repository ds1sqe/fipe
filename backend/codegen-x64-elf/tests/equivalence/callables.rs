//! Current source callable selection, argument checks and structured values.

use super::*;

const CURRENT_CALLABLE_U8_HOST: &str =
    "pub tick: () -> Integer\npub after: () -> Integer\npub arg: () -> Integer";
const CURRENT_CALLABLE_U8_GENERIC: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> U8 -> U8 = self => (x => x) }\nget = m => m.op\nf = get (M 7)\nhost.after ()\nf (host.arg ())";
const CURRENT_CALLABLE_U8_DIRECT: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> U8 -> U8 = self => (x => x) }\nf = (M 7).op\nhost.after ()\nf (host.arg ())";
const CURRENT_CALLABLE_U8_PLAIN: &str = "use host\nk: Integer -> U8 -> U8 = self => (x => x)\nget = m => k m\nf = get 7\nhost.after ()\nf (host.arg ())";

const CURRENT_CALLABLE_PRESTRUCTURED_HOST: &str =
    "pub after: () -> Integer\npub arg: () -> Integer\n";
const CURRENT_CALLABLE_PRESTRUCTURED_GET: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> Vec<Integer -> U8> -> Integer = self => (fs => host.after ()) }\nget = m => m.op\nf = get (M 7)\nprovide: Integer -> U8 = n => 3\nf [provide]";
const CURRENT_CALLABLE_PRESTRUCTURED_INVOKE: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> Vec<Integer -> U8> -> Integer = self => (fs => host.after ()) }\ninvoke = m fs => m.op fs\nprovide: Integer -> U8 = n => 3\ninvoke (M 7) [provide]";
fn current_callable_host_label(program: &Program, request: &Request) -> String {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("only the exact typed Host callbacks are allowed: {request:?}")
    };
    assert_eq!(arguments, &[Value::Unit]);
    assert!(environment.is_empty());
    let tables = program.tables.borrow();
    let declaration = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declaration.namespace], "host");
    declaration.label.clone()
}

fn current_callable_u8_reply(
    program: &Program,
    request: &Request,
    argument: i64,
    labels: &mut Vec<String>,
) -> Value {
    let label = current_callable_host_label(program, request);
    labels.push(label.clone());
    match label.as_str() {
        "after" => {
            assert_eq!(
                labels.as_slice(),
                ["after"],
                "original earlier effect precedes argument/refusal"
            );
            Value::Int(99)
        }
        "arg" => {
            assert_eq!(labels.as_slice(), ["after", "arg"]);
            Value::Int(argument)
        }
        _ => panic!("no tick or extra effect in original U8 fixture: {label}"),
    }
}

fn current_callable_u8_case(name: &str, source: &str, argument: i64) {
    let (unit, program) = Unit::new(
        source,
        vec![("host".into(), CURRENT_CALLABLE_U8_HOST.into())],
        vec![],
    )
    .expect("unchanged qualified current-source U8 fixture");
    assert!(!program.tables.borrow().has_resources);
    let on_vm = |budget| {
        let mut labels = Vec::new();
        host_run_vm(&program, budget, |request| {
            current_callable_u8_reply(&program, request, argument, &mut labels)
        })
    };
    let whole = on_vm(None);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| current_callable_host_label(&program, request))
        .collect();
    assert_eq!(labels, ["after", "arg"]);
    if argument == 3 {
        assert_eq!(whole.0.as_ref().unwrap(), &Value::Int(3));
        assert_eq!(whole.4, 0);
    } else {
        assert_eq!(argument, 300);
        let fault = whole
            .0
            .as_ref()
            .expect_err("original authored U8 contract must refuse 300");
        let Reason::Failed { entry, value } = &fault.reason else {
            panic!("{fault:?}")
        };
        assert_eq!(value, "300");
        let tables = program.tables.borrow();
        let label = &tables.entries[*entry].label;
        assert!(
            label.starts_with("U8") || label.contains("-> U8"),
            "actual Failed entry must identify authored U8 limit: {label}"
        );
        assert_eq!(tables.namespaces[fault.namespace], "main");
        assert!(
            fault.span.start < fault.span.end && fault.span.end <= source.len()
        );
        assert_eq!(whole.4, 1);
    }
    let executable = common::executable(name, &unit, &program);
    let on_native = |budget| {
        let mut labels = Vec::new();
        host_run_native(&executable, budget, |request| {
            current_callable_u8_reply(&program, request, argument, &mut labels)
        })
    };
    current_callable_assert_parity(name, &whole, on_vm, on_native);
}

fn current_callable_prestructured_case(name: &str, source: &str) {
    let (unit, program) = Unit::new(
        source,
        vec![("host".into(), CURRENT_CALLABLE_PRESTRUCTURED_HOST.into())],
        vec![],
    )
    .expect("unchanged qualified healthy prestructured function-list fixture");
    assert!(!program.tables.borrow().has_resources);
    let reply = |request: &Request| {
        assert_eq!(
            current_callable_host_label(&program, request),
            "after",
            "provide is not executed or sent to the Host"
        );
        Value::Int(7)
    };
    let on_vm = |budget| host_run_vm(&program, budget, reply);
    let whole = on_vm(None);
    assert_eq!(whole.0.as_ref().unwrap(), &Value::Int(7));
    assert_eq!(whole.1.len(), 1);
    assert_eq!(
        current_callable_host_label(&program, &whole.1[0].0),
        "after"
    );
    assert_eq!(whole.4, 0);
    let executable = common::executable(name, &unit, &program);
    let on_native = |budget| host_run_native(&executable, budget, reply);
    current_callable_assert_parity(name, &whole, on_vm, on_native);
}

#[test]
fn current_source_callable_u8_generic_accepts() {
    current_callable_u8_case(
        "current-callable-u8-generic-3",
        CURRENT_CALLABLE_U8_GENERIC,
        3,
    );
}

#[test]
fn current_source_callable_u8_generic_refuses() {
    current_callable_u8_case(
        "current-callable-u8-generic-300",
        CURRENT_CALLABLE_U8_GENERIC,
        300,
    );
}

#[test]
fn current_source_callable_u8_direct_accepts() {
    current_callable_u8_case(
        "current-callable-u8-direct-3",
        CURRENT_CALLABLE_U8_DIRECT,
        3,
    );
}

#[test]
fn current_source_callable_u8_direct_refuses() {
    current_callable_u8_case(
        "current-callable-u8-direct-300",
        CURRENT_CALLABLE_U8_DIRECT,
        300,
    );
}

#[test]
fn current_source_callable_u8_plain_accepts() {
    current_callable_u8_case(
        "current-callable-u8-plain-3",
        CURRENT_CALLABLE_U8_PLAIN,
        3,
    );
}

#[test]
fn current_source_callable_u8_plain_refuses() {
    current_callable_u8_case(
        "current-callable-u8-plain-300",
        CURRENT_CALLABLE_U8_PLAIN,
        300,
    );
}

#[test]
fn current_source_callable_prestructured_get() {
    current_callable_prestructured_case(
        "current-callable-prestructured-get",
        CURRENT_CALLABLE_PRESTRUCTURED_GET,
    );
}

#[test]
fn current_source_callable_prestructured_invoke() {
    current_callable_prestructured_case(
        "current-callable-prestructured-invoke",
        CURRENT_CALLABLE_PRESTRUCTURED_INVOKE,
    );
}
