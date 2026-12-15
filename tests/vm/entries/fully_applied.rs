//! Creator witnesses on fully applied partial functions.
use super::*;

const FULLY_APPLIED_PARTIAL_SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\napply_one = fn x y => {\n partial = fn x\n next = host.relay partial\n next y\n}\ngo = xs => apply_one keep 7 xs\ngo (host.items ())\n";

fn fully_applied_partial_bodies(
    program: &fipe::mir::Program,
) -> (usize, usize, usize) {
    use fipe::{hir, mir};
    let tables = program.tables.borrow();
    let main = tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .unwrap();
    let body = |name| {
        let definition = tables
            .definitions
            .iter()
            .position(|definition| {
                definition.namespace == main && definition.label == name
            })
            .unwrap();
        program.definitions[definition].expect("actual source body")
    };
    let apply = body("apply_one");
    let go = body("go");
    assert_eq!(program.bodies[apply].arity, 3);
    assert!(
        !program.bodies[apply]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
                statement,
                mir::Statement::Assign(_, mir::Rvalue::Closure { .. })
            )),
        "the helper must not construct a compile-time open-call wrapper"
    );
    let mut calls = Vec::new();
    for block in &program.bodies[apply].blocks {
        let Some(node) = block.nodes.last().copied() else {
            continue;
        };
        let site = &tables.nodes[node];
        if site.namespace != main
            || FULLY_APPLIED_PARTIAL_SOURCE.get(site.span.start..site.span.end)
                != Some("fn x")
        {
            continue;
        }
        let mir::Terminator::Call {
            callee: mir::Callee::Value(_),
            args,
            dest,
            ..
        } = &block.terminator
        else {
            panic!("exact fn x must emit the actual dynamic Value call")
        };
        assert_eq!(args.len(), 1);
        assert!(
            matches!(
                program.bodies[apply].locals[*dest].ty,
                hir::Type::Function { .. }
            ),
            "later next y constrains the final destination to Function: {:?}",
            program.bodies[apply].locals[*dest].ty
        );
        let hir::Kind::Call { open, .. } = &site.kind else {
            panic!("actual closed IR call behind exact fn x")
        };
        assert!(
            open.is_empty(),
            "recorded call stays closed despite final Function result"
        );
        calls.push(node);
    }
    assert_eq!(calls.len(), 1, "one exact dynamic underarity producer");
    (apply, go, calls[0])
}

fn observe_fully_applied_partial_operand(
    machine: &Machine,
    apply: usize,
    go: usize,
    test: usize,
    partial_node: usize,
) -> Option<(usize, fipe::value::Guard)> {
    use fipe::{hir, mir, value::Value, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return None;
    };
    if frame.body != apply {
        return None;
    }
    let program = machine.program().unwrap();
    let body = &program.bodies[apply];
    let block = &body.blocks[frame.block];
    if frame.statement != block.statements.len()
        || block.nodes.last() != Some(&partial_node)
    {
        return None;
    }
    let mir::Terminator::Call {
        callee: mir::Callee::Value(mir::Operand::Local(local)),
        args,
        ..
    } = &block.terminator
    else {
        return None;
    };
    assert_eq!(args.len(), 1);
    let Value::Function(function) = &frame.locals[*local] else {
        panic!("actual runtime function operand")
    };
    assert_eq!(program.bodies[function.body].arity, 2);
    assert!(function.filled.is_empty());
    let guard = function.guards.iter().find(|guard| {
        fully_applied_partial_test_parameters(&guard.predicate, test).is_some()
    }).unwrap_or_else(|| panic!("semantic Sorted guard must exist BEFORE runtime partial; actual guards={:?}", function.guards));
    assert_eq!(guard.spot, 1);
    assert!(!guard.witnesses.is_empty());
    let parameters =
        fully_applied_partial_test_parameters(&guard.predicate, test).unwrap();
    assert!(!parameters.is_empty());
    assert!(
        !body.hidden.is_empty(),
        "actual caller hidden={:?}, meanings={:?}",
        body.hidden,
        frame.meanings
    );
    assert_eq!(body.hidden.len(), frame.meanings.len());
    assert!(
        body.hidden.iter().all(|id| !parameters.contains(id)),
        "invoking IDs {:?} must differ from creator IDs {parameters:?}",
        body.hidden
    );
    let tables = program.tables.borrow();
    for parameter in parameters {
        assert!(
            program.bodies[go].hidden.contains(&parameter),
            "actual creator owns Test ID"
        );
        let (_, meaning) = guard
            .witnesses
            .iter()
            .find(|(id, _)| *id == parameter)
            .unwrap();
        let hir::Type::Meaning { index, arguments } = meaning.as_type() else {
            panic!("actual creator Integer witness: {meaning:?}")
        };
        assert_eq!(tables.meanings[*index].label, "Integer");
        assert_eq!(
            tables.namespaces[tables.meanings[*index].namespace],
            "prelude"
        );
        assert!(arguments.is_empty());
    }
    Some((function.body, guard.clone()))
}

fn assert_fully_applied_partial_result(
    program: &fipe::mir::Program,
    arguments: &[fipe::value::Value],
    before: &(usize, fipe::value::Guard),
    test: usize,
) -> fipe::value::Value {
    use fipe::value::Value;
    let [value @ Value::Function(partial)] = arguments else {
        panic!("relay receives the actual dynamic partial result")
    };
    assert_eq!(partial.body, before.0, "runtime partial retains raw body");
    assert_eq!(program.bodies[partial.body].arity, 2);
    assert_eq!(partial.filled, [Value::Int(7)]);
    let guard = partial
        .guards
        .iter()
        .find(|guard| {
            guard.entry == before.1.entry
                && guard.spot == before.1.spot
                && fully_applied_partial_test_parameters(&guard.predicate, test)
                    .is_some()
        })
        .expect("same semantic Sorted guard after underarity");
    assert!(
        std::rc::Rc::ptr_eq(&guard.witnesses, &before.1.witnesses),
        "same association allocation, not only equal types"
    );
    value.clone()
}

fn fully_applied_partial_reply(
    machine: &Machine,
    request: &fipe::embed::Request,
    sorted: bool,
    before: Option<&(usize, fipe::value::Guard)>,
    test: usize,
    requests: &mut Vec<String>,
) -> fipe::value::Value {
    use fipe::{embed::Request, value::Value};
    let Request::Call {
        declaration,
        arguments,
        ..
    } = request
    else {
        panic!("actual declared host call: {request:?}")
    };
    let program = machine.program().unwrap();
    let label = program.tables.borrow().declarations[*declaration]
        .label
        .clone();
    requests.push(label.clone());
    match label.as_str() {
        "items" => {
            assert_eq!(requests.as_slice(), ["items"]);
            assert_eq!(arguments, &[Value::Unit]);
            Value::seq(if sorted {
                vec![Value::Int(1), Value::Int(2)]
            } else {
                vec![Value::Int(2), Value::Int(1)]
            })
        }
        "relay" => {
            assert_eq!(requests.as_slice(), ["items", "relay"]);
            assert_fully_applied_partial_result(
                program,
                arguments,
                before.expect("observe guard BEFORE partial"),
                test,
            )
        }
        "after" => {
            assert!(sorted, "unsorted refuses before after");
            assert_eq!(requests.as_slice(), ["items", "relay", "after"]);
            assert_eq!(arguments, &[Value::Unit]);
            Value::Int(7)
        }
        _ => panic!("unexpected effect {label}"),
    }
}

fn fully_applied_partial_guard_case(sorted: bool) {
    use fipe::{embed::Reply, value::Value, vm::Stop};
    let mut declarations = Declarations::new();
    declarations
        .module("host", FULLY_APPLIED_PARTIAL_HOST)
        .unwrap();
    let module = parse(lex(FULLY_APPLIED_PARTIAL_SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("public higher-order dynamic partial producer");
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let joined = machine.program().unwrap();
    let (test, test_body) =
        sorted_runtime_test_identity(joined, FULLY_APPLIED_PARTIAL_SOURCE);
    let (apply, go, partial_node) = fully_applied_partial_bodies(joined);
    let mut before = None;
    let mut tested = std::collections::BTreeSet::new();
    let mut requests = Vec::new();
    let mut finished = false;
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_sorted_integer_witnesses(&machine, test_body, &mut tested);
        if matches!(&stop, Stop::Before(_)) {
            if let Some(observed) = observe_fully_applied_partial_operand(
                &machine,
                apply,
                go,
                test,
                partial_node,
            ) {
                assert!(
                    before.is_none(),
                    "one observed runtime partial transition"
                );
                before = Some(observed);
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = fully_applied_partial_reply(
                    &machine,
                    &request,
                    sorted,
                    before.as_ref(),
                    test,
                    &mut requests,
                );
                machine.answer(Reply::Value(Ok(reply)));
            }
            Stop::Done(result) => {
                assert!(
                    before.is_some(),
                    "actual guarded operand before underarity"
                );
                assert!(
                    !tested.is_empty(),
                    "actual Sorted test executes with creator Integer"
                );
                if sorted {
                    assert_eq!(result, Ok(Value::Int(7)));
                    assert_eq!(requests, ["items", "relay", "after"]);
                } else {
                    let fault = result.unwrap_err();
                    assert_sorted_runtime_failure(
                        machine.program().unwrap(),
                        &fault,
                        test,
                    );
                    assert_eq!(requests, ["items", "relay"]);
                }
                finished = true;
                break;
            }
        }
    }
    assert!(finished, "bounded actual dynamic partial proof finishes");
}

#[test]
fn fully_applied_partial_sorted_guard_shares_creator_witnesses() {
    fully_applied_partial_guard_case(true);
}

#[test]
fn fully_applied_partial_unsorted_guard_refuses_with_shared_creator_witnesses()
{
    fully_applied_partial_guard_case(false);
}
