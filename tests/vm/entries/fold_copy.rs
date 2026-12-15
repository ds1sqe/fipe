//! Scalar refusal and function copy order in the fold queue.
use super::*;

const FOLD_COPY_METHODS: &str = "pub type Positive: Integer where self > 0\npub type Carrier { pub token: Integer }\nimpl Carrier { hold: (Positive -> (Positive -> Integer) -> Integer) -> (self: Self) -> Integer }\npub type M<T> { pub token: T }\nimpl M { op: Integer -> (self: Self) -> Integer }\n";
const FOLD_COPY_HOST: &str = "pub arg: () -> Integer\npub recall: () -> a\npub saved: (Integer -> Integer) -> Integer\n";
const FOLD_COPY_SHALLOW: &str = "use host\nuse methods\nget_hold = m => m.hold\nhold = get_hold (methods.Carrier 7)\noriginal = acc fn => fn acc\nheld = hold original\nwrapped: Integer -> (Integer -> Integer) -> Integer = host.recall ()\nget = m => m.op\nv0 = 7\nv1 = [v0]\nfn = get (methods.M v1)\nsaved = host.saved fn\nfold (host.arg ()) wrapped [fn]\n";
const FOLD_COPY_DEEP: &str = "use host\nuse methods\nget_hold = m => m.hold\nhold = get_hold (methods.Carrier 7)\noriginal = acc fn => fn acc\nheld = hold original\nwrapped: Integer -> (Integer -> Integer) -> Integer = host.recall ()\nget = m => m.op\nv0 = 7\nv1 = [v0]\nv2 = [v1]\nv3 = [v2]\nv4 = [v3]\nv5 = [v4]\nv6 = [v5]\nv7 = [v6]\nv8 = [v7]\nv9 = [v8]\nv10 = [v9]\nv11 = [v10]\nv12 = [v11]\nv13 = [v12]\nv14 = [v13]\nv15 = [v14]\nv16 = [v15]\nv17 = [v16]\nv18 = [v17]\nv19 = [v18]\nv20 = [v19]\nv21 = [v20]\nv22 = [v21]\nv23 = [v22]\nv24 = [v23]\nv25 = [v24]\nv26 = [v25]\nv27 = [v26]\nv28 = [v27]\nv29 = [v28]\nv30 = [v29]\nv31 = [v30]\nv32 = [v31]\nv33 = [v32]\nv34 = [v33]\nv35 = [v34]\nv36 = [v35]\nv37 = [v36]\nv38 = [v37]\nv39 = [v38]\nv40 = [v39]\nv41 = [v40]\nv42 = [v41]\nv43 = [v42]\nv44 = [v43]\nv45 = [v44]\nv46 = [v45]\nv47 = [v46]\nv48 = [v47]\nv49 = [v48]\nv50 = [v49]\nv51 = [v50]\nv52 = [v51]\nv53 = [v52]\nv54 = [v53]\nv55 = [v54]\nv56 = [v55]\nv57 = [v56]\nv58 = [v57]\nv59 = [v58]\nv60 = [v59]\nfn = get (methods.M v60)\nsaved = host.saved fn\nfold (host.arg ()) wrapped [fn]\n";

#[derive(Debug)]
struct FoldCopyReceipt {
    before: u64,
    final_charge: u64,
    entry: usize,
}

#[derive(Default)]
struct FoldCopyObservation {
    calls: Vec<String>,
    reducer_entered: bool,
    test_entries: usize,
    protocol_seen: bool,
    fold_seen: bool,
    before: Option<u64>,
    stored: Option<super::Value>,
    guarded_item: Option<std::rc::Rc<fipe::value::Closure>>,
    item: Option<std::rc::Rc<fipe::value::Closure>>,
    reducer: Option<std::rc::Rc<fipe::value::Closure>>,
    original: Option<std::rc::Rc<fipe::value::Closure>>,
    entry: Option<usize>,
    errors: Vec<String>,
}

fn fold_copy_test(
    machine: &Machine,
    observed: &mut FoldCopyObservation,
) -> (Option<usize>, Option<usize>) {
    {
        let joined = machine.program().unwrap();
        let tables = joined.tables.borrow();
        let found: Vec<_> = tables
            .tests
            .iter()
            .enumerate()
            .filter(|(_, test)| {
                tables.namespaces[test.namespace] == "methods"
                    && FOLD_COPY_METHODS.get(test.span.start..test.span.end)
                        == Some("self > 0")
            })
            .map(|(index, _)| index)
            .collect();
        let test = if let [index] = found.as_slice() {
            Some(*index)
        } else {
            observed
                .errors
                .push(format!("Positive Test catalog: {found:?}"));
            None
        };
        let body = test.and_then(|index| joined.tests[index]);
        if body.is_none() {
            observed.errors.push("Positive Test body absent".into());
        }
        (test, body)
    }
}

fn observe_fold_copy_entry(
    machine: &Machine,
    source: &str,
    test_body: Option<usize>,
    observed: &mut FoldCopyObservation,
) {
    use fipe::{mir::Statement, value::Value, vm::Frame};
    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().unwrap();
        let body = &joined.bodies[frame.body];
        let first = body.blocks[0]
            .statements
            .iter()
            .position(|s| !matches!(s, Statement::Charge(_)))
            .unwrap_or(body.blocks[0].statements.len());
        if frame.block == 0 && frame.statement == first {
            if test_body == Some(frame.body) {
                observed.test_entries += 1;
            }
            if observed.original.as_ref().is_some_and(
                |function: &std::rc::Rc<fipe::value::Closure>| {
                    function.body == frame.body
                },
            ) {
                observed.reducer_entered = true;
                let tables = joined.tables.borrow();
                let slots: Vec<_> = body
                    .locals
                    .iter()
                    .enumerate()
                    .skip(1)
                    .take(body.arity)
                    .filter_map(|(index, local)| {
                        let (namespace, span) =
                            tables.slots.get(local.slot?)?.name?;
                        (tables.namespaces[namespace] == "main"
                            && source.get(span.start..span.end) == Some("fn"))
                        .then_some(index)
                    })
                    .collect();
                match slots.as_slice() {
                    [slot] if body.arity == 2 => {
                        match frame.locals.get(*slot) {
                            Some(Value::Function(function)) => {
                                observed.guarded_item = Some(function.clone());
                            }
                            other => observed.errors.push(format!(
                                "current reducer fn absent: {other:?}"
                            )),
                        }
                    }
                    _ => observed.errors.push(format!(
                        "reducer arity/slots: {} {slots:?}",
                        body.arity
                    )),
                }
            }
        }
    }
}

fn observe_fold_copy_original(
    machine: &Machine,
    source: &str,
    observed: &mut FoldCopyObservation,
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
            let tables = joined.tables.borrow();
            let node = &tables.nodes[block.nodes[frame.statement]];
            if tables.namespaces[node.namespace] == "main"
                && source.get(node.span.start..node.span.end)
                    == Some("hold original")
                && observed.original.is_none()
            {
                match owned_guard_operand(machine, frame, values[1]) {
                    Some(Value::Function(function)) => {
                        observed.original = Some(function);
                    }
                    other => observed.errors.push(format!(
                        "original before hold admission: {other:?}"
                    )),
                }
            }
        }
    }
}

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn observe_fold_copy_boundary(
    machine: &Machine,
    source: &str,
    healthy: bool,
    depth: usize,
    budget: Option<u64>,
    observed: &mut FoldCopyObservation,
) {
    use fipe::{
        mir::{Callee, Terminator},
        value::Value,
        vm::Frame,
    };
    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().unwrap();
        let body = &joined.bodies[frame.body];
        let block = &body.blocks[frame.block];
        if frame.statement == block.statements.len() {
            if let Terminator::Call { callee, args, .. } = &block.terminator {
                let tables = joined.tables.borrow();
                let node = &tables.nodes[*block.nodes.last().unwrap()];
                if tables.namespaces[node.namespace] == "main"
                    && source.get(node.span.start..node.span.end)
                        == Some("fold (host.arg ()) wrapped [fn]")
                    && observed.before.is_none()
                {
                    observed.before = Some(machine.charged());
                    let native_fold = matches!(callee, Callee::Native(index) if tables.namespaces[tables.declarations[*index].namespace] == "prelude" && tables.declarations[*index].label == "fold");
                    observed.fold_seen = native_fold;
                    if !native_fold {
                        observed.errors.push(format!("final fold callee is not native prelude fold: {callee:?}"));
                    }
                    let values: Vec<_> = args
                        .iter()
                        .map(|operand| {
                            owned_guard_operand(machine, frame, *operand)
                        })
                        .collect();
                    match values.as_slice() {
                        [Some(Value::Int(acc)), Some(Value::Function(function)), Some(Value::Seq(items))] =>
                        {
                            if *acc != if healthy { 5 } else { 0 } {
                                observed
                                    .errors
                                    .push(format!("fold accumulator {acc}"));
                            }
                            if !observed.reducer.as_ref().is_some_and(|held| {
                                std::rc::Rc::ptr_eq(held, function)
                            }) {
                                observed.errors.push("fold callback differs from actual held reducer".into());
                            }
                            if !matches!(items.as_slice(), [Value::Function(function)] if observed.item.as_ref().is_some_and(|saved| std::rc::Rc::ptr_eq(saved, function)))
                            {
                                observed.errors.push(
                                    "fold item differs from saved adapter"
                                        .into(),
                                );
                            }
                        }
                        _ => observed
                            .errors
                            .push(format!("actual fold operands: {values:?}")),
                    }
                    let before = &observed.before;
                    println!("FOLD_COPY_BOUNDARY depth={depth} healthy={healthy} budget={budget:?} before={before:?} callee={callee:?}");
                }
            }
        }
    }
}

fn fold_copy_hold(
    tables: &fipe::hir::Tables,
    declaration: usize,
    arguments: &[super::Value],
    observed: &mut FoldCopyObservation,
) -> super::Value {
    use fipe::{
        hir::{Implementation, Type},
        value::Value,
    };
    let [Value::Function(function), Value::Record(receiver)] = arguments else {
        panic!("hold Function/self protocol")
    };
    assert_eq!(receiver.fields, [Value::Int(7)]);
    let rows: Vec<_> = tables.dispatch.iter().flat_map(|dispatch| &dispatch.rows).filter(|row| matches!(&row.target, Implementation::Declared(index) if *index == declaration) && matches!(&row.receiver, Type::Meaning { index, .. } if *index == receiver.meaning)).collect();
    if let [row] = rows.as_slice() {
        observed.entry = row.input_contract;
    } else {
        observed
            .errors
            .push(format!("hold row candidates: {rows:?}"));
    }
    let entry = &observed.entry;
    println!(
        "FOLD_COPY_HELD entry={entry:?} guards={:?}",
        function.guards
    );
    observed.reducer = Some(function.clone());
    observed.stored = Some(Value::Function(function.clone()));
    Value::Int(7)
}

fn fold_copy_receiver_depths(
    callable: &fipe::hir::Type,
    tables: &fipe::hir::Tables,
    errors: &mut Vec<String>,
) -> Vec<usize> {
    use fipe::hir::Type;
    let mut pending = vec![callable];
    let mut receiver_depths = Vec::new();
    while let Some(ty) = pending.pop() {
        match ty {
            Type::Function { parameter, result } => {
                pending.push(parameter);
                pending.push(result);
            }
            Type::Meaning { index, arguments }
                if tables.namespaces[tables.meanings[*index].namespace]
                    == "methods"
                    && tables.meanings[*index].label == "M"
                    && arguments.len() == 1 =>
            {
                let mut ty = &arguments[0];
                let mut actual_depth = 0;
                while let Type::Array { element, length } = ty {
                    if !matches!(length.as_ref(), Type::Number(_)) {
                        errors.push(format!(
                            "array length not concrete: {length:?}"
                        ));
                    }
                    actual_depth += 1;
                    ty = element;
                }
                if matches!(ty, Type::Meaning { index, arguments } if arguments.is_empty() && tables.namespaces[tables.meanings[*index].namespace] == "prelude" && tables.meanings[*index].label == "Integer")
                {
                    receiver_depths.push(actual_depth);
                }
            }
            _ => {}
        }
    }
    receiver_depths
}

fn observe_fold_copy_protocol(
    joined: &fipe::mir::Program,
    tables: &fipe::hir::Tables,
    function: &fipe::value::Closure,
    depth: usize,
    observed: &mut FoldCopyObservation,
) {
    use fipe::hir::Implementation;
    if let Some(context) = joined
        .receiver_contexts
        .get(function.body)
        .and_then(Option::as_ref)
    {
        if let Some(result) = &context.protocol_result {
            if let Some(callable) = function.meanings.get(result.meaning) {
                let receiver_depths = fold_copy_receiver_depths(
                    callable,
                    tables,
                    &mut observed.errors,
                );
                observed.protocol_seen = receiver_depths == [depth] && joined.receiver_adapters.iter().any(|adapter| adapter.body == function.body && matches!(&tables.dispatch[adapter.member].rows[adapter.row].target, Implementation::Declared(index) if tables.declarations[*index].label == "op" && tables.namespaces[tables.declarations[*index].namespace] == "methods"));
                println!("FOLD_COPY_PROTOCOL depth={depth} body={} context={context:?} receiver_depths={receiver_depths:?} C={callable:?}", function.body);
            }
        }
    }
    if !observed.protocol_seen {
        observed.errors.push("saved item lacks direct declared adapter/full C/nested receiver association".into());
    }
}

fn assert_fold_copy_reducer(
    machine: &Machine,
    entry: usize,
    test: usize,
    original: &std::rc::Rc<fipe::value::Closure>,
    reducer: &std::rc::Rc<fipe::value::Closure>,
    item: &std::rc::Rc<fipe::value::Closure>,
) {
    use fipe::hir::Predicate;
    assert!(original.guards.is_empty());
    assert!(item.guards.is_empty());
    assert_eq!(reducer.body, original.body);
    assert_eq!(reducer.captures, original.captures);
    assert_eq!(reducer.filled, original.filled);
    assert!(reducer.filled.is_empty());
    assert_eq!(machine.program().unwrap().bodies[reducer.body].arity, 2);
    assert!(!std::rc::Rc::ptr_eq(reducer, original));
    assert_eq!(reducer.guards.len(), 2);
    for (spot, guard) in reducer.guards.iter().enumerate() {
        assert_eq!((guard.spot, guard.entry), (spot, entry));
        assert_eq!(
            matches!(&guard.predicate, Predicate::Function { .. }),
            spot == 1
        );
        assert_eq!(bound_order_test_ids(&guard.predicate), [test]);
    }
    assert!(bound_order_test_ids(
        &machine.program().unwrap().tables.borrow().entries[entry].predicate
    )
    .contains(&test));
}

fn assert_fold_copy_result(
    entry: usize,
    test: usize,
    healthy: bool,
    result: Result<super::Value, fipe::vm::Fault>,
    observed: &mut FoldCopyObservation,
    item: &std::rc::Rc<fipe::value::Closure>,
    reducer: &std::rc::Rc<fipe::value::Closure>,
) {
    use fipe::{hir::Predicate, value::Value};
    let mut expected_calls =
        vec!["methods.hold", "host.recall", "host.saved", "host.arg"];
    if healthy {
        assert_eq!(result.unwrap(), Value::Int(7));
        assert!(observed.reducer_entered);
        assert_eq!(observed.test_entries, 2);
        expected_calls.push("methods.op");
        let guarded = observed
            .guarded_item
            .take()
            .expect("current transformed fn argument");
        assert!(!std::rc::Rc::ptr_eq(&guarded, item));
        assert_eq!(guarded.body, item.body);
        assert_eq!(guarded.captures, item.captures);
        assert_eq!(guarded.filled, item.filled);
        assert_eq!(guarded.guards.len(), 1);
        let guard = &guarded.guards[0];
        assert_eq!((guard.spot, guard.entry), (item.filled.len(), entry));
        assert_eq!(bound_order_test_ids(&guard.predicate), [test]);
        assert!(!matches!(&guard.predicate, Predicate::Function { .. }));
        assert!(std::rc::Rc::ptr_eq(
            &guard.witnesses,
            &reducer.guards[1].witnesses
        ));
    } else {
        let fault = result.unwrap_err();
        assert!(
            matches!(fault.reason, Reason::Failed { entry: actual, .. } if actual == entry),
            "earlier scalar Failed, not later copy Budget: {fault:?}"
        );
        assert_eq!(observed.test_entries, 1);
        assert!(!observed.reducer_entered);
        assert!(observed.guarded_item.is_none());
    }
    assert_eq!(observed.calls, expected_calls);
    assert!(observed.fold_seen && observed.protocol_seen);
    assert!(
        observed.errors.is_empty(),
        "metadata observations: {:?}",
        observed.errors
    );
}

fn fold_copy_program(source: &str) -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations.module("methods", FOLD_COPY_METHODS).unwrap();
    declarations.module("host", FOLD_COPY_HOST).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    check::program(&unit)
}

fn fold_copy_reply(
    machine: &Machine,
    declaration: usize,
    arguments: &[super::Value],
    depth: usize,
    healthy: bool,
    observed: &mut FoldCopyObservation,
) -> super::Value {
    use fipe::value::Value;
    let joined = machine.program().unwrap();
    let tables = joined.tables.borrow();
    let d = &tables.declarations[declaration];
    let namespace = tables.namespaces[d.namespace].as_str();
    let label = d.label.as_str();
    let reply = match (namespace, label) {
        ("methods", "hold") => {
            fold_copy_hold(&tables, declaration, arguments, observed)
        }
        ("host", "recall") => {
            assert_eq!(arguments, [Value::Unit]);
            observed.stored.as_ref().expect("actual hold input").clone()
        }
        ("host", "saved") => {
            let [Value::Function(function)] = arguments else {
                panic!("saved Function protocol")
            };
            observed.item = Some(function.clone());
            observe_fold_copy_protocol(
                joined, &tables, function, depth, observed,
            );
            Value::Int(7)
        }
        ("host", "arg") => {
            assert_eq!(arguments, [Value::Unit]);
            Value::Int(if healthy { 5 } else { 0 })
        }
        ("methods", "op") => {
            let [Value::Int(5), Value::Record(receiver)] = arguments else {
                panic!("op Integer/self protocol")
            };
            let mut value = receiver.fields.first().expect("M token");
            for _ in 0..depth {
                let Value::Seq(items) = value else {
                    panic!("nested token sequence")
                };
                assert_eq!(items.len(), 1);
                value = &items[0];
            }
            assert_eq!(*value, Value::Int(7));
            Value::Int(7)
        }
        _ => panic!("unexpected callback {namespace}.{label}"),
    };
    observed.calls.push(format!("{namespace}.{label}"));
    drop(tables);
    reply
}

fn fold_copy_receipt(
    machine: &Machine,
    budget: Option<u64>,
    before: Option<u64>,
    entry: usize,
) -> FoldCopyReceipt {
    if let Some(budget) = budget {
        assert_eq!(machine.charged(), budget);
    }
    FoldCopyReceipt {
        before: before.expect("source-linked fold boundary"),
        final_charge: machine.charged(),
        entry,
    }
}

fn fold_copy_case(
    depth: usize,
    healthy: bool,
    budget: Option<u64>,
) -> FoldCopyReceipt {
    use fipe::{
        embed::{Reply, Request},
        vm::Stop,
    };
    let source = if depth == 1 {
        FOLD_COPY_SHALLOW
    } else {
        FOLD_COPY_DEEP
    };
    let program = fold_copy_program(source);
    let mut machine = Machine::new(budget);
    machine.begin(&program);
    let mut observed = FoldCopyObservation::default();
    let (test, test_body) = fold_copy_test(&machine, &mut observed);
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        if matches!(&stop, Stop::Before(_)) {
            observe_fold_copy_entry(&machine, source, test_body, &mut observed);
            observe_fold_copy_original(&machine, source, &mut observed);
            observe_fold_copy_boundary(
                &machine,
                source,
                healthy,
                depth,
                budget,
                &mut observed,
            );
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let reply = fold_copy_reply(
                    &machine,
                    declaration,
                    &arguments,
                    depth,
                    healthy,
                    &mut observed,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Request(other) => panic!("unexpected request {other:?}"),
            Stop::Done(result) => {
                let (
                    before,
                    entry,
                    test_entries,
                    calls,
                    reducer_entered,
                    errors,
                ) = (
                    &observed.before,
                    &observed.entry,
                    observed.test_entries,
                    &observed.calls,
                    observed.reducer_entered,
                    &observed.errors,
                );
                println!("FOLD_COPY_TERMINAL depth={depth} healthy={healthy} budget={budget:?} before={before:?} charged={} entry={entry:?} test={test:?} tests={test_entries} calls={calls:?} reducer_entered={reducer_entered} result={result:?} errors={errors:?}", machine.charged());
                let entry = observed
                    .entry
                    .expect("actual selected hold input contract");
                let test = test.expect("actual Positive Test");
                let original = observed
                    .original
                    .take()
                    .expect("original pre-admission alias");
                let reducer =
                    observed.reducer.take().expect("actual held reducer");
                let item = observed.item.take().expect("actual saved adapter");
                assert_fold_copy_reducer(
                    &machine, entry, test, &original, &reducer, &item,
                );
                assert_fold_copy_result(
                    entry,
                    test,
                    healthy,
                    result,
                    &mut observed,
                    &item,
                    &reducer,
                );
                return fold_copy_receipt(
                    &machine,
                    budget,
                    observed.before,
                    entry,
                );
            }
        }
    }
    panic!("bounded Fold producer must finish");
}

#[test]
fn scalar_refusal_precedes_later_function_copy_in_fold_queue() {
    let shallow = fold_copy_case(1, false, None);
    let deep = fold_copy_case(60, false, None);
    let healthy = fold_copy_case(60, true, None);
    let scalar = shallow.final_charge.checked_sub(shallow.before).unwrap();
    assert_eq!(deep.final_charge.checked_sub(deep.before), Some(scalar));
    let allowance = deep.before.checked_add(scalar).unwrap();
    let cut = fold_copy_case(60, false, Some(allowance));
    assert_eq!(cut.entry, deep.entry);
    assert_eq!(healthy.entry, deep.entry);
    assert_eq!(cut.before, deep.before);
    assert_eq!(cut.final_charge, allowance);
}
