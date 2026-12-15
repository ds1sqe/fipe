//! Monomorphic guards on partials with empty captures.
use super::*;

const EMPTY_CAPTURE_SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Integer -> Sorted<Integer> -> Integer = n xs => host.after ()\napply_one = fn x y => {\n partial = fn x\n next = host.relay partial\n next y\n}\ngo = xs => apply_one keep 7 xs\ngo (host.items ())\n";
fn empty_capture_bodies(program: &fipe::mir::Program) -> (usize, usize, usize) {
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
            || EMPTY_CAPTURE_SOURCE.get(site.span.start..site.span.end)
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

fn empty_capture_test_meanings(
    predicate: &fipe::hir::Predicate,
    test: usize,
) -> Option<&[fipe::hir::Type]> {
    use fipe::hir::Predicate;
    let mut pending = vec![predicate];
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
                return Some(meanings)
            }
            Predicate::Nonzero { .. } | Predicate::Test { .. } => {}
        }
    }
    None
}

fn observe_empty_capture_operand(
    machine: &Machine,
    apply: usize,
    call_node: usize,
    test: usize,
) -> Option<(usize, fipe::value::Guard)> {
    use fipe::{hir, mir, value::Value, vm::Frame};
    let Some(Frame::Body(frame)) = machine.frames().last() else {
        return None;
    };
    if frame.body != apply {
        return None;
    }
    let program = machine.program().unwrap();
    let block = &program.bodies[apply].blocks[frame.block];
    if frame.statement != block.statements.len()
        || block.nodes.last() != Some(&call_node)
    {
        return None;
    }
    let mir::Terminator::Call {
        callee: mir::Callee::Value(mir::Operand::Local(local)),
        args,
        ..
    } = &block.terminator
    else {
        panic!("actual closed local function call")
    };
    assert_eq!(args.len(), 1);
    let Value::Function(function) = &frame.locals[*local] else {
        panic!("actual function operand")
    };
    assert_eq!(program.bodies[function.body].arity, 2);
    assert!(function.filled.is_empty());
    let guard = function
        .guards
        .iter()
        .find(|guard| {
            empty_capture_test_meanings(&guard.predicate, test).is_some()
        })
        .expect(
            "nonempty semantic Sorted Guard even though its context is empty",
        );
    assert_eq!(guard.spot, 1);
    assert!(
        guard.witnesses.is_empty(),
        "monomorphic guard must not capture phantom witness IDs"
    );
    let meanings = empty_capture_test_meanings(&guard.predicate, test).unwrap();
    assert!(
        !meanings.is_empty(),
        "the real Test still has a concrete type argument"
    );
    let tables = program.tables.borrow();
    for meaning in meanings {
        let hir::Type::Meaning { index, arguments } = meaning else {
            panic!("concrete Integer, not a captured Parameter: {meaning:?}")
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

fn empty_capture_reply(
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
        panic!("actual declared request")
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
            let before = before
                .as_ref()
                .expect("observe actual empty-context Guard before partial");
            let [value @ Value::Function(partial)] = arguments.as_slice()
            else {
                panic!("actual dynamic partial")
            };
            assert_eq!(partial.body, before.0);
            assert_eq!(partial.filled, [Value::Int(7)]);
            let guard = partial
                .guards
                .iter()
                .find(|guard| {
                    guard.entry == before.1.entry
                        && guard.spot == 1
                        && empty_capture_test_meanings(&guard.predicate, test)
                            .is_some()
                })
                .expect("same semantic guard after partial");
            assert!(guard.witnesses.is_empty());
            assert!(
                std::rc::Rc::ptr_eq(&guard.witnesses, &before.1.witnesses),
                "same empty association allocation across partial"
            );
            value.clone()
        }
        "after" => {
            assert!(sorted);
            assert_eq!(requests.as_slice(), ["items", "relay", "after"]);
            assert_eq!(arguments, &[Value::Unit]);
            Value::Int(7)
        }
        _ => panic!("unexpected effect {label}"),
    }
}

fn empty_capture_guard_case(sorted: bool) {
    use fipe::{embed::Reply, value::Value, vm::Stop};
    let mut declarations = Declarations::new();
    declarations
        .module("host", FULLY_APPLIED_PARTIAL_HOST)
        .unwrap();
    let module = parse(lex(EMPTY_CAPTURE_SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("public monomorphic semantic Guard producer");
    let program = check::program(&unit);
    let mut machine = Machine::new(None);
    machine.begin(&program);
    let joined = machine.program().unwrap();
    let (test, test_body) =
        sorted_runtime_test_identity(joined, EMPTY_CAPTURE_SOURCE);
    let (apply, _, call_node) = empty_capture_bodies(joined);
    let mut before = None;
    let mut tested = std::collections::BTreeSet::new();
    let mut requests = Vec::new();
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_sorted_integer_witnesses(&machine, test_body, &mut tested);
        if matches!(&stop, Stop::Before(_)) {
            if let Some(observed) =
                observe_empty_capture_operand(&machine, apply, call_node, test)
            {
                assert!(before.replace(observed).is_none());
            }
        }
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let reply = empty_capture_reply(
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
                    before.is_some() && !tested.is_empty(),
                    "real guarded partial and concrete Integer test execute"
                );
                if sorted {
                    assert_eq!(result, Ok(Value::Int(7)));
                    assert_eq!(requests, ["items", "relay", "after"]);
                } else {
                    assert_sorted_runtime_failure(
                        machine.program().unwrap(),
                        &result.unwrap_err(),
                        test,
                    );
                    assert_eq!(requests, ["items", "relay"]);
                }
                return;
            }
        }
    }
    panic!("bounded empty-context semantic Guard run finishes")
}

#[test]
fn monomorphic_guard_empty_context_preserves_sorted_partial() {
    empty_capture_guard_case(true);
}

#[test]
fn monomorphic_guard_empty_context_refuses_unsorted_partial() {
    empty_capture_guard_case(false);
}
