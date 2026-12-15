//! Sorted predicates on generic, concrete and dynamically selected callables.

use super::*;

const PREDICATE_NATIVE_HOST: &str =
    "pub items: () -> Vec<Integer>\npub after: () -> Integer\n";
const PREDICATE_NATIVE_GENERIC: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Sorted<a> -> Integer = xs => host.after ()\napply = f x => f x\ngo = xs => apply keep xs\ngo (host.items ())\n";
const PREDICATE_NATIVE_CONCRETE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nx: Sorted<Integer> = host.items ()\nhost.after ()\n";

fn native_sorted_identity(program: &Program, source: &str) -> (usize, usize) {
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "main"
                && source.get(test.span.start..test.span.end)
                    == Some("is_sorted self"))
            .then_some(index)
        })
        .collect();
    let [test] = tests.as_slice() else {
        panic!("one semantic Sorted source predicate");
    };
    (
        *test,
        program.tests[*test].expect("actual lowered Sorted body"),
    )
}

fn native_sorted_failed_at(program: &Program, fault: &Fault, test: usize) {
    let Reason::Failed { entry, .. } = &fault.reason else {
        panic!("Sorted must refute its input, not fail for an unrelated reason: {fault:?}");
    };
    let tables = program.tables.borrow();
    let mut predicates = vec![&tables.entries[*entry].predicate];
    let mut found = false;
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
            hir::Predicate::Test { index, .. } => found |= *index == test,
            hir::Predicate::Nonzero { .. } => {}
        }
    }
    assert!(found, "failed entry is the same semantic Sorted test");
}

fn native_sorted_reply(
    program: &Program,
    request: &Request,
    sorted: bool,
) -> Value {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("only typed Host callbacks in unchanged Sorted fixture");
    };
    let tables = program.tables.borrow();
    let declaration = &tables.declarations[*declaration];
    assert_eq!(tables.namespaces[declaration.namespace], "host");
    assert_eq!(arguments, &[Value::Unit]);
    assert!(environment.is_empty());
    match declaration.label.as_str() {
        "items" => Value::seq(if sorted {
            vec![Value::Int(1), Value::Int(2)]
        } else {
            vec![Value::Int(2), Value::Int(1)]
        }),
        "after" => {
            assert!(sorted, "after cannot run past a refuted Sorted predicate");
            Value::Int(7)
        }
        label => panic!("unexpected typed Host callback {label}"),
    }
}

/// Observe the real joined predicate frame, rather than a guessed function label.
fn native_sorted_observe_integer(
    program: &Program,
    source: &str,
    sorted: bool,
) {
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(program);
    let (test, body) =
        native_sorted_identity(machine.program().unwrap(), source);
    let mut tested = false;
    let mut labels = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if let Some(vm::Frame::Body(frame)) = machine.frames().last() {
            if frame.body == body {
                let joined = machine.program().unwrap();
                let tables = joined.tables.borrow();
                let body = &joined.bodies[frame.body];
                assert!(
                    !body.hidden.is_empty(),
                    "actual Sorted body has a generic witness"
                );
                assert_eq!(body.hidden.len(), frame.meanings.len());
                for meaning in &frame.meanings {
                    let hir::Type::Meaning { index, arguments } = meaning
                    else {
                        panic!("actual predicate receives Integer, not template {meaning:?}");
                    };
                    assert_eq!(tables.meanings[*index].label, "Integer");
                    assert!(arguments.is_empty());
                }
                tested = true;
            }
        }
        match stop {
            vm::Stop::Before(_) | vm::Stop::After(..) => {}
            vm::Stop::Request(request) => {
                let Request::Call { declaration, .. } = &request else {
                    panic!("typed callback");
                };
                labels.push(
                    machine.program().unwrap().tables.borrow().declarations
                        [*declaration]
                        .label
                        .clone(),
                );
                let answer = native_sorted_reply(
                    machine.program().unwrap(),
                    &request,
                    sorted,
                );
                machine.answer(Reply::Value(Ok(answer)));
            }
            vm::Stop::Done(result) => {
                assert!(
                    tested,
                    "the semantic Sorted predicate body must actually execute"
                );
                if sorted {
                    assert_eq!(result.unwrap(), Value::Int(7));
                    assert_eq!(labels, ["items", "after"]);
                } else {
                    native_sorted_failed_at(
                        machine.program().unwrap(),
                        &result.unwrap_err(),
                        test,
                    );
                    assert_eq!(labels, ["items"]);
                }
                return;
            }
        }
    }
    panic!("bounded actual Sorted predicate observation did not finish");
}

fn native_sorted_case(name: &str, source: &str, sorted: bool) {
    let (unit, program) = Unit::new(
        source,
        vec![("host".into(), PREDICATE_NATIVE_HOST.into())],
        vec![],
    )
    .expect("unchanged original Sorted fixture");
    assert!(!program.tables.borrow().has_resources);
    native_sorted_observe_integer(&program, source, sorted);
    let (test, _) = native_sorted_identity(&program, source);
    let on_vm = |budget| {
        host_run_vm(&program, budget, |request| {
            native_sorted_reply(&program, request, sorted)
        })
    };
    let whole = on_vm(None);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| {
            let Request::Call { declaration, .. } = request else {
                panic!("typed call");
            };
            program.tables.borrow().declarations[*declaration]
                .label
                .clone()
        })
        .collect();
    if sorted {
        assert_eq!(whole.0.as_ref().unwrap(), &Value::Int(7));
        assert_eq!(labels, ["items", "after"]);
        assert_eq!(whole.4, 0);
    } else {
        native_sorted_failed_at(&program, whole.0.as_ref().unwrap_err(), test);
        assert_eq!(labels, ["items"]);
        assert_eq!(whole.4, 1);
    }
    assert!(whole.3 > 0);
    let executable = common::executable(name, &unit, &program);
    let on_native = |budget| {
        host_run_native(&executable, budget, |request| {
            native_sorted_reply(&program, request, sorted)
        })
    };
    assert_eq!(
        on_native(None),
        whole,
        "actual predicate result/Fault, typed callbacks, lines, work and exit"
    );
    for limit in [whole.3 / 3, whole.3 / 2, whole.3.saturating_sub(1)] {
        let vm = on_vm(Some(limit));
        assert!(
            matches!(&vm.0, Err(fault) if fault.reason == Reason::Budget),
            "cut is a real budget refusal"
        );
        assert_eq!(
            on_native(Some(limit)),
            vm,
            "actual predicate work/fault boundary at budget {limit}"
        );
    }
}

#[test]
fn generic_sorted_predicate_matches_the_vm() {
    native_sorted_case(
        "generic-sorted-predicate",
        PREDICATE_NATIVE_GENERIC,
        true,
    );
}
#[test]
fn generic_unsorted_predicate_matches_the_vm() {
    native_sorted_case(
        "generic-unsorted-predicate",
        PREDICATE_NATIVE_GENERIC,
        false,
    );
}
#[test]
fn concrete_sorted_predicate_matches_the_vm() {
    native_sorted_case(
        "concrete-sorted-predicate",
        PREDICATE_NATIVE_CONCRETE,
        true,
    );
}
#[test]
fn concrete_unsorted_predicate_matches_the_vm() {
    native_sorted_case(
        "concrete-unsorted-predicate",
        PREDICATE_NATIVE_CONCRETE,
        false,
    );
}

const CURRENT_CALLABLE_DYNAMIC_SORTED: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\ntype M<T: Ord> { n: Integer }\nimpl M<a> { op: Self -> Sorted<a> -> Integer = self => (xs => host.after ()) }\nget = m => m.op\nx: M<Integer> = M 7\nf = get x\nf (host.items ())";

#[test]
fn current_source_callable_dynamic_sorted_accepts() {
    native_sorted_case(
        "current-callable-dynamic-sorted",
        CURRENT_CALLABLE_DYNAMIC_SORTED,
        true,
    );
}

#[test]
fn current_source_callable_dynamic_sorted_refuses() {
    native_sorted_case(
        "current-callable-dynamic-unsorted",
        CURRENT_CALLABLE_DYNAMIC_SORTED,
        false,
    );
}
