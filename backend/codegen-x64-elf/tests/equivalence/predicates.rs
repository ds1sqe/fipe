//! Raw host helper predicates and generic defaults.

use super::*;

fn raw_host_semantic_test(program: &Program, host: &str) -> usize {
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "host"
                && host.get(test.span.start..test.span.end)
                    == Some("self.len > 0"))
            .then_some(index)
        })
        .collect();
    let [test] = tests.as_slice() else {
        panic!("one semantic Host Nonempty test")
    };
    assert!(
        program.tests[*test].is_some(),
        "actual supplied predicate body is lowered"
    );
    *test
}

fn raw_host_helper_case(
    name: &str,
    host: &str,
    source: &str,
    expected: Option<&Value>,
    expected_calls: &[&str],
) {
    let (unit, program) =
        Unit::new(source, vec![("host".into(), host.into())], vec![])
            .expect("exact qualified raw Host predicate fixture");
    assert!(!program.tables.borrow().has_resources);
    let test = raw_host_semantic_test(&program, host);
    let reply = |request: &Request| {
        let Request::Call {
            declaration,
            arguments,
            environment,
        } = request
        else {
            panic!("only typed Host callbacks")
        };
        let tables = program.tables.borrow();
        let declaration = &tables.declarations[*declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "host");
        assert_eq!(declaration.label, "after");
        assert_eq!(arguments, &[Value::Int(0)]);
        assert!(environment.is_empty());
        Value::Int(7)
    };
    let on_vm = |budget| host_run_vm(&program, budget, reply);
    let whole = on_vm(None);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| {
            let Request::Call { declaration, .. } = request else {
                panic!("typed Host callback")
            };
            program.tables.borrow().declarations[*declaration]
                .label
                .clone()
        })
        .collect();
    assert_eq!(labels, expected_calls);
    if let Some(value) = expected {
        assert_eq!(whole.0.as_ref().unwrap(), value);
        assert_eq!(whole.4, 0);
    } else {
        let fault = whole.0.as_ref().unwrap_err();
        let Reason::Failed { entry, .. } = &fault.reason else {
            panic!("Nonempty refuses input: {fault:?}")
        };
        let tables = program.tables.borrow();
        let mut predicates = vec![&tables.entries[*entry].predicate];
        let mut same_test = false;
        while let Some(predicate) = predicates.pop() {
            match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    predicates.extend(parts);
                }
                hir::Predicate::Not(inner) => predicates.push(inner),
                hir::Predicate::Function { parameter, result } => {
                    predicates.push(result);
                    predicates.push(parameter);
                }
                hir::Predicate::Test { index, .. } => {
                    same_test |= *index == test;
                }
                hir::Predicate::Nonzero { .. } => {}
            }
        }
        assert!(
            same_test,
            "refusal names the actual Host Nonempty predicate"
        );
        assert_eq!(whole.4, 1);
    }
    assert!(whole.3 > 1);
    let executable = common::executable(name, &unit, &program);
    let on_native = |budget| host_run_native(&executable, budget, reply);
    assert_eq!(
        on_native(None),
        whole,
        "full raw Host outcome/Fault, callbacks/replies/lines, work and exit"
    );
    for limit in [whole.3 / 2, whole.3.saturating_sub(1)] {
        let vm = on_vm(Some(limit));
        assert!(
            matches!(&vm.0, Err(fault) if fault.reason == Reason::Budget),
            "cut is a real Budget refusal"
        );
        assert_eq!(
            on_native(Some(limit)),
            vm,
            "raw Host predicate parity at budget {limit}"
        );
    }
}

#[test]
fn raw_host_helper_fixed_predicate_matches_vm() {
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub helper: Vec<Integer> -> Integer = xs => {\n checked: Nonempty<Integer> = xs\n 0\n}\npub after: Integer -> Integer\n";
    raw_host_helper_case(
        "raw-host-helper-empty",
        HOST,
        "use host\nhost.after (host.helper [])\n",
        None,
        &[],
    );
    raw_host_helper_case(
        "raw-host-helper-nonempty",
        HOST,
        "use host\nhost.after (host.helper [1])\n",
        Some(&Value::Int(7)),
        &["after"],
    );
}

#[test]
fn raw_host_helper_generic_default_matches_vm() {
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\npub helper: Vec<a> -> Integer = xs => {\n checked: Nonempty<a> = xs\n 0\n}\npub read: R<a> -> Integer = r => r.checked\n";
    for (name, uses) in [
        (
            "raw-host-helper-default-string-first",
            "(host.read (make [\"s\"]), host.read (make [1]))",
        ),
        (
            "raw-host-helper-default-int-first",
            "(host.read (make [1]), host.read (make [\"s\"]))",
        ),
    ] {
        let source =
            format!("use host\nmake = xs => host.R {{ items: xs }}\n{uses}\n");
        raw_host_helper_case(
            name,
            HOST,
            &source,
            Some(&Value::Tuple(std::rc::Rc::new(vec![
                Value::Int(0),
                Value::Int(0),
            ]))),
            &[],
        );
    }
}

#[test]
fn raw_host_generic_helper_body_predicate_matches_vm() {
    const HOST: &str = "pub type Nonempty<T>: Vec<T> where self.len > 0\npub helper: Vec<a> -> Integer = xs => {\n checked: Nonempty<a> = xs\n 0\n}\npub after: Integer -> Integer\n";
    raw_host_helper_case(
        "raw-host-generic-helper-empty",
        HOST,
        "use host\nhost.after (host.helper [])\n",
        None,
        &[],
    );
    raw_host_helper_case(
        "raw-host-generic-helper-nonempty",
        HOST,
        "use host\nhost.after (host.helper [1])\n",
        Some(&Value::Int(7)),
        &["after"],
    );
}
