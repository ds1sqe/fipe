//! Ordered checks of multiple contracts at the same argument spot.
use super::*;

const SAME_SPOT_MAIN: &str = "use host\nuse methods\nget_first = m => m.first\nget_second = m => m.second\nfirst = get_first (methods.M 7)\nsecond = get_second (methods.M 7)\noriginal = fn => fn (host.arg ())\nfirst_result = first original\nmiddle: (Integer -> Integer) -> Integer = host.recall ()\nsecond_result = second middle\nwrapped: (Integer -> Integer) -> Integer = host.recall ()\nwrapped (x => host.after ())\n";
const SAME_SPOT_METHODS: &str = "pub type Positive: Integer where self > 0\npub type Small: Integer where self < 10\npub type M { pub token: Integer }\nimpl M {\n first: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer,\n second: ((Small -> Integer) -> Integer) -> (self: Self) -> Integer\n}\n";
const SAME_SPOT_HOST: &str =
    "pub arg: () -> Integer\npub after: () -> Integer\npub recall: () -> a\n";

#[derive(Default)]
struct SameSpotObservation {
    callback_entered: bool,
    test_order: Vec<usize>,
    calls: Vec<String>,
    stored: Option<super::Value>,
    inner: Option<std::rc::Rc<fipe::value::Closure>>,
    callback: Option<std::rc::Rc<fipe::value::Closure>>,
    original: Option<std::rc::Rc<fipe::value::Closure>>,
    outer: Vec<std::rc::Rc<fipe::value::Closure>>,
    entries: [Option<usize>; 2],
    errors: Vec<String>,
}

fn same_spot_tests(
    machine: &Machine,
    observed: &mut SameSpotObservation,
) -> ([Option<usize>; 2], [Option<usize>; 2]) {
    let mut tests = [None; 2];
    let mut test_bodies = [None; 2];
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        for (which, text) in ["self > 0", "self < 10"].iter().enumerate() {
            let found: Vec<_> = tables
                .tests
                .iter()
                .enumerate()
                .filter(|(_, test)| {
                    tables.namespaces[test.namespace] == "methods"
                        && SAME_SPOT_METHODS.get(test.span.start..test.span.end)
                            == Some(*text)
                })
                .map(|(index, _)| index)
                .collect();
            if let [index] = found.as_slice() {
                tests[which] = Some(*index);
                test_bodies[which] = joined.tests[*index];
            } else {
                observed
                    .errors
                    .push(format!("source Test {text}: {found:?}"));
            }
            if test_bodies[which].is_none() {
                observed
                    .errors
                    .push(format!("source Test {text} body absent"));
            }
        }
    }
    (tests, test_bodies)
}

fn observe_same_spot_entry(
    machine: &Machine,
    test_bodies: &[Option<usize>; 2],
    observed: &mut SameSpotObservation,
) {
    use fipe::{value::Value, vm::Frame};
    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().unwrap();
        let body = &joined.bodies[frame.body];
        let first = body.blocks[0]
            .statements
            .iter()
            .position(|s| !matches!(s, fipe::mir::Statement::Charge(_)))
            .unwrap_or(body.blocks[0].statements.len());
        if frame.block == 0 && frame.statement == first {
            for (which, test_body) in test_bodies.iter().enumerate() {
                if *test_body == Some(frame.body) {
                    observed.test_order.push(which);
                }
            }
            if observed.callback.as_ref().is_some_and(
                |function: &std::rc::Rc<fipe::value::Closure>| {
                    function.body == frame.body
                },
            ) {
                observed.callback_entered = true;
            }
            if observed.original.as_ref().is_some_and(
                |function: &std::rc::Rc<fipe::value::Closure>| {
                    function.body == frame.body
                },
            ) && observed.inner.is_none()
            {
                let tables = joined.tables.borrow();
                let parameter = body
                    .locals
                    .iter()
                    .enumerate()
                    .skip(1)
                    .take(body.arity)
                    .filter_map(|(index, local)| {
                        let (namespace, span) =
                            tables.slots.get(local.slot?)?.name?;
                        (tables.namespaces[namespace] == "main"
                            && SAME_SPOT_MAIN.get(span.start..span.end)
                                == Some("fn"))
                        .then_some(index)
                    })
                    .collect::<Vec<_>>();
                match parameter.as_slice() {
                    [slot] if body.arity == 1 => match frame.locals.get(*slot) {
                        Some(Value::Function(function)) => observed.inner = Some(function.clone()),
                        other => observed.errors.push(format!("transformed callback argument absent: {other:?}")),
                    },
                    _ => observed.errors.push(format!("original parameter metadata: arity={} slots={parameter:?}", body.arity)),
                }
            }
        }
    }
}

fn observe_same_spot_admit(
    machine: &Machine,
    observed: &mut SameSpotObservation,
) {
    use fipe::{
        mir::{Rvalue, Statement},
        value::Value,
        vm::Frame,
    };
    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().unwrap();
        let body = &joined.bodies[frame.body];
        let block = &body.blocks[frame.block];
        if let Some(Statement::Assign(_, Rvalue::Admit { values, .. })) =
            block.statements.get(frame.statement)
        {
            if let Some(node) = block.nodes.get(frame.statement) {
                let tables = joined.tables.borrow();
                let node = &tables.nodes[*node];
                let text = (tables.namespaces[node.namespace] == "main")
                    .then(|| SAME_SPOT_MAIN.get(node.span.start..node.span.end))
                    .flatten();
                let target = if text == Some("first original") {
                    Some(&mut observed.original)
                } else if text == Some("wrapped (x => host.after ())") {
                    Some(&mut observed.callback)
                } else {
                    None
                };
                if let Some(target) = target {
                    if target.is_none() {
                        match owned_guard_operand(machine, frame, values[1]) {
                            Some(Value::Function(function)) => *target = Some(function),
                            other => observed.errors.push(format!("pre-admission operand {text:?} absent: {other:?}")),
                        }
                    }
                }
            }
        }
    }
}

fn same_spot_received(
    machine: &Machine,
    declaration: usize,
    label: &str,
    arguments: &[super::Value],
    observed: &mut SameSpotObservation,
) -> super::Value {
    use fipe::{hir::Implementation, value::Value};
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let which = match label {
        "first" => 0,
        "second" => 1,
        _ => panic!("unexpected method {label}"),
    };
    let [Value::Function(function), Value::Record(receiver)] = arguments else {
        panic!("Function/self protocol")
    };
    assert_eq!(receiver.fields, [Value::Int(7)]);
    let candidates: Vec<_> = tables.dispatch.iter().flat_map(|dispatch| &dispatch.rows).filter(|row| matches!(row.target, Implementation::Declared(index) if index == declaration) && matches!(&row.receiver, fipe::hir::Type::Meaning { index, .. } if *index == receiver.meaning)).collect();
    if let [row] = candidates.as_slice() {
        observed.entries[which] = row.input_contract;
    } else {
        observed
            .errors
            .push(format!("ambiguous selected {label} rows: {candidates:?}"));
    }
    if observed.entries[which].is_none() {
        observed
            .errors
            .push(format!("{label} input contract absent"));
    }
    println!(
        "SAME_SPOT_RECEIVED {label} entry={:?} guards={:?}",
        observed.entries[which], function.guards
    );
    observed.outer.push(function.clone());
    observed.stored = Some(Value::Function(function.clone()));
    Value::Int(7)
}

fn assert_same_spot_sources(
    observed: &SameSpotObservation,
    tests: &[Option<usize>; 2],
) {
    assert!(observed.entries.iter().all(Option::is_some));
    assert_ne!(observed.entries[0], observed.entries[1]);
    assert!(tests.iter().all(Option::is_some));
    assert_ne!(tests[0], tests[1]);
    assert_eq!(observed.outer.len(), 2);
}

fn assert_same_spot_aliases(
    machine: &Machine,
    observed: &SameSpotObservation,
    tests: &[Option<usize>; 2],
    original: &std::rc::Rc<fipe::value::Closure>,
    callback: &std::rc::Rc<fipe::value::Closure>,
    inner: &std::rc::Rc<fipe::value::Closure>,
) {
    use fipe::hir::Predicate;
    assert!(original.guards.is_empty());
    assert!(callback.guards.is_empty());
    for (function, source, count, leading_function) in [
        (&observed.outer[0], original, 1, true),
        (&observed.outer[1], original, 2, true),
        (inner, callback, 2, false),
    ] {
        assert!(!std::rc::Rc::ptr_eq(function, source));
        assert_eq!(function.body, source.body);
        assert_eq!(function.captures, source.captures);
        assert_eq!(function.filled, source.filled);
        assert_eq!(function.guards.len(), count);
        for (which, guard) in function.guards.iter().enumerate() {
            assert_eq!(guard.spot, 0);
            assert_eq!(Some(guard.entry), observed.entries[which]);
            assert_eq!(
                matches!(&guard.predicate, Predicate::Function { .. }),
                leading_function
            );
            assert_eq!(
                bound_order_test_ids(&guard.predicate),
                [tests[which].unwrap()]
            );
            let tables = machine.program().unwrap().tables.borrow();
            assert!(bound_order_test_ids(
                &tables.entries[guard.entry].predicate
            )
            .contains(&tests[which].unwrap()));
        }
    }
    assert!(std::rc::Rc::ptr_eq(
        &observed.outer[0].guards[0].witnesses,
        &observed.outer[1].guards[0].witnesses
    ));
    for which in 0..2 {
        assert!(std::rc::Rc::ptr_eq(
            &inner.guards[which].witnesses,
            &observed.outer[1].guards[which].witnesses
        ));
    }
}

fn assert_same_spot_result(
    argument: i64,
    result: Result<super::Value, fipe::vm::Fault>,
    observed: &SameSpotObservation,
) {
    use fipe::value::Value;
    let mut expected_calls = vec![
        "methods.first",
        "host.recall",
        "methods.second",
        "host.recall",
        "host.arg",
    ];
    if argument == 5 {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert!(observed.callback_entered);
        expected_calls.push("host.after");
    } else {
        let fault = result.unwrap_err();
        let Reason::Failed { entry, .. } = fault.reason else {
            panic!("source Test refusal: {fault:?}")
        };
        assert_eq!(Some(entry), observed.entries[usize::from(argument != 0)]);
        assert!(!observed.callback_entered);
    }
    assert_eq!(observed.calls, expected_calls);
    assert_eq!(
        observed.test_order,
        if argument == 0 { vec![0] } else { vec![0, 1] }
    );
    assert!(
        observed.errors.is_empty(),
        "metadata observations: {:?}",
        observed.errors
    );
}

fn same_spot_guard_case(argument: i64) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::Stop,
    };
    let mut declarations = Declarations::new();
    declarations.module("methods", SAME_SPOT_METHODS).unwrap();
    declarations.module("host", SAME_SPOT_HOST).unwrap();
    let module = parse(lex(SAME_SPOT_MAIN)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let mut observed = SameSpotObservation::default();
    let (tests, test_bodies) = same_spot_tests(&machine, &mut observed);
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if matches!(&stop, Stop::Before(_)) {
            observe_same_spot_entry(&machine, &test_bodies, &mut observed);
            observe_same_spot_admit(&machine, &mut observed);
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
                let tables = joined.tables.borrow();
                let d = &tables.declarations[declaration];
                let namespace = tables.namespaces[d.namespace].as_str();
                let label = d.label.as_str();
                let reply = if namespace == "methods" {
                    same_spot_received(
                        &machine,
                        declaration,
                        label,
                        &arguments,
                        &mut observed,
                    )
                } else {
                    assert_eq!(namespace, "host");
                    assert_eq!(arguments, [Value::Unit]);
                    match label {
                        "recall" => observed
                            .stored
                            .as_ref()
                            .expect("actual received Function")
                            .clone(),
                        "arg" => Value::Int(argument),
                        "after" => Value::Int(7),
                        _ => panic!("unexpected host {label}"),
                    }
                };
                observed.calls.push(format!("{namespace}.{label}"));
                drop(tables);
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Request(other) => panic!("unexpected request {other:?}"),
            Stop::Done(result) => {
                let (entries, test_order, calls, errors, inner) = (
                    &observed.entries,
                    &observed.test_order,
                    &observed.calls,
                    &observed.errors,
                    &observed.inner,
                );
                println!("SAME_SPOT_TERMINAL arg={argument} entries={entries:?} tests={tests:?} order={test_order:?} calls={calls:?} result={result:?} errors={errors:?} inner={inner:?}");
                assert_same_spot_sources(&observed, &tests);
                let original =
                    observed.original.take().expect("observed original alias");
                let callback =
                    observed.callback.take().expect("observed callback alias");
                let inner = observed
                    .inner
                    .take()
                    .expect("observed transformed callback");
                assert_same_spot_aliases(
                    &machine, &observed, &tests, &original, &callback, &inner,
                );
                assert_same_spot_result(argument, result, &observed);
                return;
            }
        }
    }
    panic!("bounded same-slot producer must finish");
}

#[test]
fn same_spot_declared_contracts_keep_ordered_transformed_argument() {
    same_spot_guard_case(5);
}
#[test]
fn same_spot_declared_contracts_first_failure_stops_second() {
    same_spot_guard_case(0);
}
#[test]
fn same_spot_declared_contracts_second_failure_keeps_first() {
    same_spot_guard_case(20);
}
