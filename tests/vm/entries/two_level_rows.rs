//! Witnesses and execution through two levels of declared rows.
use super::*;

const DEPTH2_ROW_METHODS: &str = "step = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\npub type Sorted<T: Ord>: Vec<T> where is_sorted self\npub type M<T: Ord> { pub token: T }\nimpl M { op: ((Sorted<T> -> Integer) -> Integer) -> (self: Self) -> Integer }\n";
const DEPTH2_ROW_HOST_INTEGER: &str = "pub after: () -> Integer\npub arg: () -> Vec<Integer>\npub recall: () -> a\n";
const DEPTH2_ROW_HOST_STRING: &str = "pub after: () -> Integer\npub arg: () -> Vec<String>\npub recall: () -> a\n";
const DEPTH2_ROW_MAIN_INTEGER: &str = "use host\nuse methods\nget = m => m.op\nrelay = get (methods.M 7)\nop_result = relay (fn => fn (host.arg ()))\nwrapped: (Vec<Integer> -> Integer) -> Integer = host.recall ()\nwrapped (xs => host.after ())\n";
const DEPTH2_ROW_MAIN_STRING: &str = "use host\nuse methods\nget = m => m.op\nrelay = get (methods.M \"tag\")\nop_result = relay (fn => fn (host.arg ()))\nwrapped: (Vec<String> -> Integer) -> Integer = host.recall ()\nwrapped (xs => host.after ())\n";

type GuardWitnesses = std::rc::Rc<[(usize, std::rc::Rc<fipe::value::Meaning>)]>;

#[derive(Default, Debug)]
struct DeclaredDepth2Attachments {
    outer: bool,
    inner: bool,
    same_creator: bool,
}

#[derive(Default, Debug)]
struct DeclaredDepth2Execution {
    tested: bool,
    inner_entered: bool,
}

#[derive(Default, Debug)]
struct DeclaredDepth2Observation {
    entry: Option<usize>,
    witnesses: Option<GuardWitnesses>,
    original_inner: Option<super::Value>,
    attachments: DeclaredDepth2Attachments,
    execution: DeclaredDepth2Execution,
    errors: Vec<String>,
}

fn declared_depth2_witness(
    guard: &fipe::value::Guard,
    tables: &fipe::hir::Tables,
    test: usize,
    meaning: &str,
) -> Result<Vec<usize>, String> {
    use fipe::hir::{Predicate, Type};
    let mut pending = vec![&guard.predicate];
    let mut parameters = Vec::new();
    let mut matched = false;
    while let Some(predicate) = pending.pop() {
        match predicate {
            Predicate::All(parts) | Predicate::Any(parts) => {
                pending.extend(parts);
            }
            Predicate::Not(inner) => pending.push(inner),
            Predicate::Function { parameter, result } => {
                pending.push(result);
                pending.push(parameter);
            }
            Predicate::Test { index, meanings } if *index == test => {
                matched = true;
                for ty in meanings {
                    let Type::Parameter(parameter) = ty else {
                        return Err(format!(
                            "unexpected source Test prototype {ty:?}"
                        ));
                    };
                    let witness = guard
                        .witnesses
                        .iter()
                        .find(|(known, _)| known == parameter)
                        .ok_or_else(|| {
                            format!("missing creator parameter {parameter}")
                        })?;
                    let Type::Meaning { index, arguments } =
                        witness.1.as_type()
                    else {
                        return Err("creator witness is not concrete".into());
                    };
                    if !arguments.is_empty()
                        || tables.namespaces[tables.meanings[*index].namespace]
                            != "prelude"
                        || tables.meanings[*index].label != meaning
                    {
                        return Err(format!(
                            "wrong creator witness {:?}",
                            witness.1.as_type()
                        ));
                    }
                    if !parameters.contains(parameter) {
                        parameters.push(*parameter);
                    }
                }
            }
            _ => {}
        }
    }
    if !matched || parameters.is_empty() {
        return Err("source Sorted Test has no captured binder".into());
    }
    Ok(parameters)
}

fn declared_depth2_outer(
    machine: &Machine,
    declaration: usize,
    arguments: &[super::Value],
    test: Option<usize>,
    meaning: &str,
    observed: &mut DeclaredDepth2Observation,
) {
    use fipe::{hir, value::Value};
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let [Value::Function(function), Value::Record(receiver)] = arguments else {
        observed
            .errors
            .push("actual op must receive Function/self".into());
        return;
    };
    let candidates: Vec<_> = tables.dispatch.iter().enumerate().flat_map(|(member, dispatch)| dispatch.rows.iter().enumerate().map(move |(row, value)| (member, row, value)))
        .filter(|(_, _, row)| matches!(&row.target, hir::Implementation::Declared(index) if *index == declaration)
            && matches!(&row.receiver, hir::Type::Meaning { index, .. } if *index == receiver.meaning)).collect();
    println!(
        "DEPTH2_ROW_CANDIDATES {:?} received_body={} guards={:?}",
        candidates, function.body, function.guards
    );
    let Some(test) = test else {
        observed
            .errors
            .push("source Test absent while observing outer guard".into());
        return;
    };
    let found = function.guards.iter().find_map(|guard| {
        if guard.spot != function.filled.len()
            || !matches!(&guard.predicate, hir::Predicate::Function { .. })
            || !bound_order_test_ids(&guard.predicate).contains(&test)
        {
            return None;
        }
        candidates
            .iter()
            .find(|(_, _, row)| row.input_contract == Some(guard.entry))
            .map(|row| (guard, row))
    });
    let Some((guard, (member, row_index, row))) = found else {
        observed.errors.push(
            "missing row-owned leading Function guard on actual op input"
                .into(),
        );
        return;
    };
    println!("DEPTH2_ROW_OUTER member={member} row={row_index} entry={} receiver={:?} witness={:?}", guard.entry, row.receiver, guard.witnesses);
    match declared_depth2_witness(guard, &tables, test, meaning) {
        Ok(parameters) => {
            let hir::Type::Meaning { arguments, .. } = &row.receiver else {
                unreachable!()
            };
            let receiver_parameters: Vec<_> = arguments
                .iter()
                .filter_map(|ty| {
                    if let hir::Type::Parameter(id) = ty {
                        Some(*id)
                    } else {
                        None
                    }
                })
                .collect();
            if parameters
                .iter()
                .any(|id| !receiver_parameters.contains(id))
            {
                observed.errors.push(
                    "Test binder not the actual row receiver binder".into(),
                );
            }
        }
        Err(error) => observed.errors.push(error),
    }
    observed.entry = Some(guard.entry);
    observed.witnesses = Some(guard.witnesses.clone());
    observed.attachments.outer = true;
}

fn observe_depth2_original_inner(
    value: Option<&super::Value>,
    observed: &mut DeclaredDepth2Observation,
) -> bool {
    use fipe::value::Value;
    let Some(Value::Function(function)) = value else {
        observed
            .errors
            .push("original unsigned inner operand absent".into());
        return false;
    };
    println!(
        "DEPTH2_ROW_ORIGINAL_INNER body={} guards={:?}",
        function.body, function.guards
    );
    if !function.guards.is_empty() {
        observed.errors.push(
            "unsigned inner already guarded before recursive binding".into(),
        );
    }
    observed.original_inner = Some(Value::Function(function.clone()));
    true
}

fn observe_depth2_inner_guard(
    tables: &fipe::hir::Tables,
    function: &std::rc::Rc<fipe::value::Closure>,
    test: Option<usize>,
    meaning: &str,
    observed: &mut DeclaredDepth2Observation,
) {
    use fipe::{hir::Predicate, value::Value};
    println!(
        "DEPTH2_ROW_INNER body={} guards={:?}",
        function.body, function.guards
    );
    let Some(Value::Function(original)) = &observed.original_inner else {
        observed
            .errors
            .push("original inner body association absent".into());
        return;
    };
    if function.body != original.body {
        observed
            .errors
            .push("recursive binding changed inner body".into());
    }
    if std::rc::Rc::ptr_eq(function, original) {
        observed.errors.push(
            "recursive binding did not produce a distinct Function Rc".into(),
        );
    }
    if !original.guards.is_empty() {
        observed.errors.push("original inner alias mutated".into());
    }
    let (Some(entry), Some(test)) = (observed.entry, test) else {
        observed
            .errors
            .push("outer row entry/source Test absent for inner guard".into());
        return;
    };
    let found = function.guards.iter().find(|guard| {
        guard.entry == entry
            && guard.spot == function.filled.len()
            && !matches!(&guard.predicate, Predicate::Function { .. })
            && bound_order_test_ids(&guard.predicate).contains(&test)
    });
    let Some(guard) = found else {
        observed
            .errors
            .push("missing recursively derived same-row Sorted guard".into());
        return;
    };
    if let Err(error) = declared_depth2_witness(guard, tables, test, meaning) {
        observed.errors.push(error);
    }
    observed.attachments.same_creator =
        observed.witnesses.as_ref().is_some_and(|witnesses| {
            std::rc::Rc::ptr_eq(witnesses, &guard.witnesses)
        });
    if !observed.attachments.same_creator {
        observed.errors.push(
            "inner guard did not retain exact outer creator witnesses".into(),
        );
    }
    observed.attachments.inner = true;
}

fn declared_depth2_before_call(
    machine: &Machine,
    source: &str,
    test: Option<usize>,
    meaning: &str,
    observed: &mut DeclaredDepth2Observation,
) {
    use fipe::{
        mir::{Callee, Operand, Terminator},
        value::Value,
        vm::Frame,
    };
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return;
    };
    let joined = machine.program().unwrap();
    let block = &joined.bodies[frame.body].blocks[frame.block];
    if frame.statement != block.statements.len() {
        return;
    }
    let Terminator::Call {
        callee: Callee::Value(callee),
        args,
        ..
    } = &block.terminator
    else {
        return;
    };
    let Some(node) = block.nodes.last() else {
        return;
    };
    let tables = joined.tables.borrow();
    let node = &tables.nodes[*node];
    if tables.namespaces[node.namespace] != "main" {
        return;
    }
    let value = |operand: &Operand| match operand {
        Operand::Local(index) => frame.locals.get(*index),
        Operand::Capture(index) => frame.captures.get(*index),
        Operand::Const(index) => joined.constants.get(*index),
        Operand::Global(index) => machine
            .globals()
            .find_map(|(known, value)| (known == *index).then_some(value)),
        // Hidden operands are meanings, not callable Values; report their use
        // through the required Function operand observations below.
        Operand::Hidden(_) => None,
    };
    let expression_source = source.get(node.span.start..node.span.end);
    if expression_source == Some("wrapped (xs => host.after ())")
        && observed.original_inner.is_none()
        && !observe_depth2_original_inner(
            args.first().and_then(&value),
            observed,
        )
    {
        return;
    }
    if expression_source != Some("fn (host.arg ())")
        || observed.attachments.inner
    {
        return;
    }
    let Some(Value::Function(function)) = value(callee) else {
        observed
            .errors
            .push("callback's actual fn operand absent".into());
        return;
    };
    observe_depth2_inner_guard(&tables, function, test, meaning, observed);
}

fn check_depth2_selected_adapter(
    joined: &fipe::mir::Program,
    tables: &fipe::hir::Tables,
    adapter: &fipe::mir::ReceiverAdapter,
    meanings: &[fipe::hir::Type],
    requested: usize,
    meaning: &str,
) -> Result<(), String> {
    use fipe::hir::Type;
    let row = &tables.dispatch[adapter.member].rows[adapter.row];
    if !matches!(&row.target, fipe::hir::Implementation::Declared(index) if *index == requested)
        || row.receiver_spot != Some(1)
        || joined.bodies[adapter.body].arity != 2
    {
        return Err("selected declared row/receiver/arity mismatch".into());
    }
    let context = joined.receiver_contexts[adapter.body]
        .as_ref()
        .ok_or("selected receiver context absent")?;
    let Type::Meaning {
        index: row_meaning,
        arguments: row_arguments,
    } = &row.receiver
    else {
        return Err("selected receiver is not M<T>".into());
    };
    let [Type::Parameter(parameter)] = row_arguments.as_slice() else {
        return Err("selected receiver binder absent".into());
    };
    let Some(Type::Meaning {
        index: actual_meaning,
        arguments: actual_arguments,
    }) = meanings.get(context.receiver_meaning)
    else {
        return Err("selected receiver captured meaning absent".into());
    };
    let [Type::Meaning {
        index: actual,
        arguments,
    }] = actual_arguments.as_slice()
    else {
        return Err("selected receiver T absent".into());
    };
    if actual_meaning != row_meaning
        || !arguments.is_empty()
        || tables.namespaces[tables.meanings[*actual].namespace] != "prelude"
        || tables.meanings[*actual].label != meaning
    {
        return Err(
            "selected receiver T differs from actual creator meaning".into()
        );
    }
    println!("DEPTH2_ROW_SELECTED member={} row={} adapter={} parameter={parameter} input={:?} meanings={meanings:?}", adapter.member, adapter.row, adapter.body, context.input_contract);
    Ok(())
}

fn declared_depth2_selected(
    machine: &Machine,
    meaning: &str,
    requested: usize,
    observed: &mut DeclaredDepth2Observation,
) {
    use fipe::{value::Value, vm::Frame};
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let mut selected = Vec::new();
    for (index, value) in machine.globals() {
        let definition = &tables.definitions[index];
        if tables.namespaces[definition.namespace] != "main"
            || definition.label != "relay"
        {
            continue;
        }
        let Value::Function(function) = value else {
            observed
                .errors
                .push("retained relay is not a Function".into());
            continue;
        };
        let adapters: Vec<_> = joined
            .receiver_adapters
            .iter()
            .filter(|adapter| adapter.body == function.body)
            .collect();
        if let [adapter] = adapters.as_slice() {
            selected.push((*adapter, function.meanings.as_slice()));
        } else {
            observed.errors.push(format!(
                "retained relay adapter association count {}",
                adapters.len()
            ));
        }
    }
    for frame in machine.frames() {
        let Frame::Body(frame) = frame else { continue };
        for adapter in joined
            .receiver_adapters
            .iter()
            .filter(|adapter| adapter.body == frame.body)
        {
            let row = &tables.dispatch[adapter.member].rows[adapter.row];
            if matches!(&row.target, fipe::hir::Implementation::Declared(index) if *index == requested)
            {
                selected.push((adapter, frame.meanings.as_slice()));
            }
        }
    }
    for (adapter, meanings) in selected {
        if let Err(error) = check_depth2_selected_adapter(
            joined, &tables, adapter, meanings, requested, meaning,
        ) {
            observed.errors.push(error);
        }
    }
}

fn depth2_fixture(
    strings: bool,
    healthy: bool,
) -> (
    &'static str,
    &'static str,
    &'static str,
    super::Value,
    Vec<super::Value>,
) {
    use fipe::value::Value;
    if strings {
        (
            DEPTH2_ROW_MAIN_STRING,
            DEPTH2_ROW_HOST_STRING,
            "String",
            Value::text("tag"),
            if healthy {
                vec![Value::text("a"), Value::text("b")]
            } else {
                vec![Value::text("b"), Value::text("a")]
            },
        )
    } else {
        (
            DEPTH2_ROW_MAIN_INTEGER,
            DEPTH2_ROW_HOST_INTEGER,
            "Integer",
            Value::Int(7),
            if healthy {
                vec![Value::Int(1), Value::Int(2)]
            } else {
                vec![Value::Int(2), Value::Int(1)]
            },
        )
    }
}

fn depth2_program(source: &str, host: &str) -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations.module("methods", DEPTH2_ROW_METHODS).unwrap();
    declarations.module("host", host).unwrap();
    let module = parse(lex(source)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    println!(
        "DEPTH2_ROW_TYPED op={:?} caller_checks={:?}",
        typed
            .dispatch
            .iter()
            .filter(|dispatch| dispatch.name == "op")
            .collect::<Vec<_>>(),
        typed.checks
    );
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    check::program(&unit)
}

fn depth2_catalog(
    machine: &Machine,
    observed: &mut DeclaredDepth2Observation,
) -> (Option<usize>, Option<usize>) {
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        let tests: Vec<_> = tables
            .tests
            .iter()
            .enumerate()
            .filter_map(|(index, test)| {
                (tables.namespaces[test.namespace] == "methods"
                    && DEPTH2_ROW_METHODS.get(test.span.start..test.span.end)
                        == Some("is_sorted self"))
                .then_some(index)
            })
            .collect();
        println!("DEPTH2_ROW_CATALOG tests={tests:?}");
        match tests.as_slice() {
            [] => (None, None),
            [test] => (Some(*test), joined.tests[*test]),
            _ => {
                observed
                    .errors
                    .push(format!("ambiguous source Sorted tests {tests:?}"));
                (None, None)
            }
        }
    }
}

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn observe_depth2_execution(
    machine: &Machine,
    stop: &fipe::vm::Stop,
    test: Option<usize>,
    test_body: Option<usize>,
    meaning: &str,
    observed: &mut DeclaredDepth2Observation,
) {
    use fipe::{
        value::Value,
        vm::{Frame, Stop},
    };
    if matches!(stop, Stop::Before(_)) {
        if let Some(Frame::Body(frame)) = machine.frames().last() {
            let joined = machine.program().unwrap();
            let body = &joined.bodies[frame.body];
            let first = body.blocks[0]
                .statements
                .iter()
                .position(|statement| {
                    !matches!(statement, fipe::mir::Statement::Charge(_))
                })
                .unwrap_or(body.blocks[0].statements.len());
            let entered = frame.block == 0 && frame.statement == first;
            if let Some(Value::Function(original)) = &observed.original_inner {
                if frame.body == original.body && entered {
                    observed.execution.inner_entered = true;
                }
            }
            if Some(frame.body) == test_body && entered {
                let tables = joined.tables.borrow();
                println!(
                    "DEPTH2_ROW_ACTUAL_TEST body={} hidden={:?} meanings={:?}",
                    frame.body, body.hidden, frame.meanings
                );
                if let Some(test) =
                    test.and_then(|index| tables.tests.get(index))
                {
                    if test.parameters.is_empty() {
                        observed
                            .errors
                            .push("actual generic Test binder absent".into());
                    }
                    for parameter in &test.parameters {
                        let actual = body
                            .hidden
                            .iter()
                            .position(|id| id == parameter)
                            .and_then(|position| frame.meanings.get(position));
                        match actual {
                            Some(fipe::hir::Type::Meaning { index, arguments })
                                if arguments.is_empty() && tables.namespaces[tables.meanings[*index].namespace] == "prelude"
                                    && tables.meanings[*index].label == meaning => {}
                            _ => observed.errors.push(format!("actual Test binder {parameter} has wrong/missing witness {actual:?}")),
                        }
                    }
                } else {
                    observed
                        .errors
                        .push("actual Test catalog association absent".into());
                }
                observed.execution.tested = true;
            }
        }
    }
}

fn depth2_operation(
    machine: &Machine,
    declaration: usize,
    arguments: &[super::Value],
    marker: &super::Value,
    test: Option<usize>,
    meaning: &str,
    observed: &mut DeclaredDepth2Observation,
) {
    use fipe::value::Value;
    let [Value::Function(_), Value::Record(receiver)] = arguments else {
        panic!("actual Function/self spots")
    };
    assert_eq!(receiver.fields.as_slice(), core::slice::from_ref(marker));
    declared_depth2_selected(machine, meaning, declaration, observed);
    declared_depth2_outer(
        machine,
        declaration,
        arguments,
        test,
        meaning,
        observed,
    );
}

fn assert_depth2_result(
    machine: &Machine,
    healthy: bool,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
    test: Option<usize>,
    observed: &DeclaredDepth2Observation,
) {
    use fipe::value::Value;
    assert!(
        observed.errors.is_empty(),
        "observer nonvacuity: {:?}",
        observed.errors
    );
    assert!(
        observed.attachments.outer
            && observed.attachments.inner
            && observed.attachments.same_creator
            && observed.execution.tested,
        "actual two-level row guard/witness/Test association"
    );
    if healthy {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert!(observed.execution.inner_entered);
        assert_eq!(
            calls,
            ["methods.op", "host.recall", "host.arg", "host.after"]
        );
    } else {
        let fault =
            result.expect_err("reversed input must fail before inner lambda");
        let Reason::Failed { entry, .. } = fault.reason else {
            panic!("actual semantic Sorted failure")
        };
        assert_eq!(Some(entry), observed.entry);
        assert!(bound_order_test_ids(
            &machine.program().unwrap().tables.borrow().entries[entry]
                .predicate
        )
        .contains(&test.unwrap()));
        assert!(!observed.execution.inner_entered);
        assert_eq!(calls, ["methods.op", "host.recall", "host.arg"]);
    }
}

fn declared_depth2_case(strings: bool, healthy: bool) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::Stop,
    };
    let (source, host, meaning, marker, items) =
        depth2_fixture(strings, healthy);
    let program = depth2_program(source, host);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let mut observed = DeclaredDepth2Observation::default();
    let (test, test_body) = depth2_catalog(&machine, &mut observed);
    println!("DEPTH2_ROW_TEST test={test:?} body={test_body:?}");
    let mut stored = None;
    let mut calls = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if matches!(&stop, Stop::Before(_)) {
            declared_depth2_before_call(
                &machine,
                source,
                test,
                meaning,
                &mut observed,
            );
        }
        observe_depth2_execution(
            &machine,
            &stop,
            test,
            test_body,
            meaning,
            &mut observed,
        );
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                let (namespace, label) = {
                    let tables = machine.program().unwrap().tables.borrow();
                    let d = &tables.declarations[declaration];
                    (tables.namespaces[d.namespace].clone(), d.label.clone())
                };
                println!("DEPTH2_ROW_CALLBACK namespace={namespace} label={label} arguments={arguments:?} env={environment:?}");
                assert!(environment.is_empty());
                let reply = if namespace == "methods" {
                    assert_eq!(label, "op");
                    depth2_operation(
                        &machine,
                        declaration,
                        &arguments,
                        &marker,
                        test,
                        meaning,
                        &mut observed,
                    );
                    stored = Some(arguments[0].clone());
                    Value::Int(7)
                } else {
                    assert_eq!(namespace, "host");
                    assert_eq!(arguments, [Value::Unit]);
                    match label.as_str() {
                        "recall" => stored
                            .as_ref()
                            .expect("actual received callback")
                            .clone(),
                        "arg" => Value::seq(items.clone()),
                        "after" => Value::Int(7),
                        _ => panic!("unexpected typed callback"),
                    }
                };
                calls.push(format!("{namespace}.{label}"));
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                println!("DEPTH2_ROW_TERMINAL meaning={meaning} healthy={healthy} result={result:?} calls={calls:?} observed={observed:?} charged={}", machine.charged());
                assert_depth2_result(
                    &machine, healthy, result, &calls, test, &observed,
                );
                return;
            }
            Stop::Request(other) => panic!("typed callbacks only: {other:?}"),
        }
    }
    panic!("bounded declared depth2 observer must finish");
}

#[test]
fn declared_row_depth2_integer_healthy_diagnostic() {
    declared_depth2_case(false, true);
}
#[test]
fn declared_row_depth2_integer_reversed_diagnostic() {
    declared_depth2_case(false, false);
}
#[test]
fn declared_row_depth2_string_healthy_diagnostic() {
    declared_depth2_case(true, true);
}
#[test]
fn declared_row_depth2_string_reversed_diagnostic() {
    declared_depth2_case(true, false);
}
