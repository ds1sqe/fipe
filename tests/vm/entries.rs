//! Entries at run time: a test runs when its value is bound and the
//! first failure Faults naming the place, the limit and the value.
use super::run::{budgeted, program, run, spanned};
use super::{check, lex, parse, Declarations, Machine, Outcome};
use super::{host, run, structural, Value};
use fipe::value::Reason;

// The original generic and concrete Sorted programs share this exact host.
const PREDICATE_WITNESS_HOST: &str =
    "pub items: () -> Vec<Integer>\npub after: () -> Integer\n";

fn sorted_runtime_test_identity(
    joined: &fipe::mir::Program,
    source: &str,
) -> (usize, usize) {
    let tables = joined.tables.borrow();
    let main = tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .expect("main source namespace");
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (test.namespace == main
                && source.get(test.span.start..test.span.end)
                    == Some("is_sorted self"))
            .then_some(index)
        })
        .collect();
    assert_eq!(tests.len(), 1, "one actual Sorted source test");
    let test = tests[0];
    (
        test,
        joined.tests[test].expect("actual lowered Sorted test body"),
    )
}

fn observe_sorted_integer_witnesses(
    machine: &Machine,
    sorted_body: usize,
    tested: &mut std::collections::BTreeSet<usize>,
) {
    use fipe::{hir, vm::Frame};
    if let Some(Frame::Body(frame)) = machine.frames().last() {
        let joined = machine.program().expect("active joined program");
        let tables = joined.tables.borrow();
        if frame.body == sorted_body {
            let body = &joined.bodies[frame.body];
            assert!(
                !body.hidden.is_empty(),
                "actual Sorted test has a generic witness"
            );
            assert_eq!(body.hidden.len(), frame.meanings.len());
            for meaning in &frame.meanings {
                let hir::Type::Meaning { index, arguments } = meaning else {
                    panic!("Sorted test received a template instead of Integer: {meaning:?}");
                };
                assert_eq!(tables.meanings[*index].label, "Integer");
                assert!(arguments.is_empty());
            }
            tested.insert(frame.body);
        }
    }
}

fn assert_sorted_runtime_failure(
    joined: &fipe::mir::Program,
    fault: &fipe::vm::Fault,
    sorted_test: usize,
) {
    use fipe::hir;
    let Reason::Failed { entry, .. } = &fault.reason else {
        panic!("{fault:?}")
    };
    let tables = joined.tables.borrow();
    let mut predicates = vec![&tables.entries[*entry].predicate];
    let mut names_sorted = false;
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
                names_sorted |= *index == sorted_test;
            }
            hir::Predicate::Nonzero { .. } => {}
        }
    }
    assert!(
        names_sorted,
        "failed entry names the same semantic Sorted test"
    );
}

fn original_sorted_witness_case(source: &str, sorted: bool) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
        vm::Stop,
    };
    use std::{collections::BTreeSet, rc::Rc};
    let mut declarations = Declarations::new();
    declarations.module("host", PREDICATE_WITNESS_HOST).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let (sorted_test, sorted_body) = sorted_runtime_test_identity(
        machine.program().expect("active joined program"),
        source,
    );
    let mut requests = Vec::new();
    let mut tested = BTreeSet::new();
    let mut finished = false;
    for _ in 0..100_000 {
        let stop = machine.next_stop();
        observe_sorted_integer_witnesses(&machine, sorted_body, &mut tested);
        match stop {
            Stop::Before(_) | Stop::After(..) => {}
            Stop::Request(request) => {
                let Request::Call { declaration, .. } = request else {
                    panic!("{request:?}")
                };
                let label =
                    machine.program().unwrap().tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                requests.push(label.clone());
                let value = match label.as_str() {
                    "items" => Value::Seq(Rc::new(if sorted {
                        vec![Value::Int(1), Value::Int(2)]
                    } else {
                        vec![Value::Int(2), Value::Int(1)]
                    })),
                    "after" => {
                        assert!(
                            sorted,
                            "after must not run after a failed Sorted test"
                        );
                        Value::Int(7)
                    }
                    _ => panic!("unexpected host request {label}"),
                };
                machine.answer(Reply::Value(Ok(value)));
            }
            Stop::Done(result) => {
                assert!(
                    !tested.is_empty(),
                    "the actual joined Sorted test body must execute"
                );
                if sorted {
                    assert_eq!(result.unwrap(), Value::Int(7));
                    assert_eq!(requests, ["items", "after"]);
                } else {
                    let fault = result.unwrap_err();
                    assert_sorted_runtime_failure(
                        machine.program().expect("joined fault program"),
                        &fault,
                        sorted_test,
                    );
                    assert_eq!(requests, ["items"]);
                }
                finished = true;
                break;
            }
        }
    }
    assert!(finished, "bounded stepped Sorted execution must finish");
}

const FULLY_APPLIED_PARTIAL_HOST: &str = "pub items: () -> Vec<Integer>\npub after: () -> Integer\npub relay: a -> a\n";

fn fully_applied_partial_test_parameters(
    predicate: &fipe::hir::Predicate,
    test: usize,
) -> Option<Vec<usize>> {
    use fipe::hir::{Predicate, Type};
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
                return Some(meanings.iter().map(|meaning| {
                    let Type::Parameter(parameter) = meaning else {
                        panic!("actual generic creator Test template: {meaning:?}")
                    };
                    *parameter
                }).collect());
            }
            Predicate::Nonzero { .. } | Predicate::Test { .. } => {}
        }
    }
    None
}

const BEYOND_RETURN_HOST: &str = "pub items: () -> Vec<Integer>\npub after: () -> Integer\npub relay: a -> a\npub made: () -> ()\n";
const BEYOND_RETURN_SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nfactory: Ord a => () -> Sorted<a> -> Integer = _ => {\n host.made ()\n result = xs => host.after ()\n result\n}\napply_return = fn x y => {\n returned = fn x\n next = host.relay returned\n next y\n}\ngo = xs => apply_return factory () xs\ngo (host.items ())\n";

fn beyond_return_bodies(program: &fipe::mir::Program) -> (usize, usize, usize) {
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
    let apply = body("apply_return");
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
            || BEYOND_RETURN_SOURCE.get(site.span.start..site.span.end)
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
    assert_eq!(
        calls.len(),
        1,
        "one exact dynamic saturated factory producer"
    );
    (apply, go, calls[0])
}

fn observe_beyond_return_operand(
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
    assert_eq!(program.bodies[function.body].arity, 1);
    assert!(function.filled.is_empty());
    let guard = function.guards.iter().find(|guard| {
        fully_applied_partial_test_parameters(&guard.predicate, test).is_some()
    }).unwrap_or_else(|| panic!("semantic Sorted guard must exist BEFORE saturated factory call; actual guards={:?}", function.guards));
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

fn assert_beyond_return_value(
    program: &fipe::mir::Program,
    arguments: &[fipe::value::Value],
    before: &(usize, fipe::value::Guard),
    test: usize,
) -> fipe::value::Value {
    use fipe::value::Value;
    let [value @ Value::Function(returned)] = arguments else {
        panic!("relay receives the actual factory return")
    };
    assert_ne!(
        returned.body, before.0,
        "returned inner function is distinct from factory"
    );
    assert_eq!(program.bodies[returned.body].arity, 1);
    assert!(returned.filled.is_empty());
    let tables = program.tables.borrow();
    let main = tables
        .namespaces
        .iter()
        .position(|name| name == "main")
        .unwrap();
    let factory = &tables.nodes[program.bodies[before.0].node];
    assert_eq!(factory.namespace, main);
    assert_eq!(
        BEYOND_RETURN_SOURCE.get(factory.span.start..factory.span.end),
        Some(
            "_ => {\n host.made ()\n result = xs => host.after ()\n result\n}"
        )
    );
    let inner = &tables.nodes[program.bodies[returned.body].node];
    assert_eq!(inner.namespace, main);
    assert_eq!(
        BEYOND_RETURN_SOURCE.get(inner.span.start..inner.span.end),
        Some("xs => host.after ()")
    );
    let guard = returned
        .guards
        .iter()
        .find(|guard| {
            guard.entry == before.1.entry
                && guard.spot == 0
                && fully_applied_partial_test_parameters(&guard.predicate, test)
                    .is_some()
        })
        .expect("factory spot1 propagated to actual returned function spot0");
    assert_eq!(before.1.spot, 1);
    assert!(
        std::rc::Rc::ptr_eq(&guard.witnesses, &before.1.witnesses),
        "beyond transfer retains same captured association Rc"
    );
    value.clone()
}

fn beyond_return_reply(
    machine: &Machine,
    request: &fipe::embed::Request,
    sorted: bool,
    before: Option<&(usize, fipe::value::Guard)>,
    factory_seen: bool,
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
        "made" => {
            assert_eq!(requests.as_slice(), ["items", "made"]);
            assert_eq!(arguments, &[Value::Unit]);
            assert!(
                factory_seen,
                "actual factory frame entered before its effect"
            );
            assert!(
                before.is_some(),
                "actual factory guard observed before its body"
            );
            Value::Unit
        }
        "relay" => {
            assert_eq!(requests.as_slice(), ["items", "made", "relay"]);
            assert!(factory_seen);
            assert_beyond_return_value(
                program,
                arguments,
                before.unwrap(),
                test,
            )
        }
        "after" => {
            assert!(sorted, "unsorted returned function refuses before after");
            assert_eq!(
                requests.as_slice(),
                ["items", "made", "relay", "after"]
            );
            assert_eq!(arguments, &[Value::Unit]);
            Value::Int(7)
        }
        _ => panic!("unexpected effect {label}"),
    }
}

const PROVIDER_METHODS: &str = "pub type M { pub n: Integer }\nimpl M { op: Self -> U8 -> U8 = self => (x => x) }\npub k: Integer -> U8 -> U8 = self => (x => x)\n";
const PROVIDER_CALLBACKS: &str =
    "pub after: () -> Integer\npub arg: () -> Integer\n";
const PROVIDER_MAIN: [&str; 3] = ["use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\nhost.after ()\nf (host.arg ())","use host\nuse methods\nf = (methods.M 7).op\nhost.after ()\nf (host.arg ())","use host\nuse methods\nget = m => methods.k m\nf = get 7\nhost.after ()\nf (host.arg ())"];
const PROVIDER_LINE_MAIN: [&str; 3] = [
    "use host\nget = m => m.op\nf = get (M 7)\nhost.after ()\nf (host.arg ())",
    "use host\nf = (M 7).op\nhost.after ()\nf (host.arg ())",
    "use host\nget = m => k m\nf = get 7\nhost.after ()\nf (host.arg ())",
];

fn assert_external_provider(
    typed: &fipe::typed::Typed,
    origin: &fipe::resolve::Origin,
    methods: &str,
) {
    let start = methods.find("op:").unwrap();
    let contracts: Vec<_> = typed.member_contracts.values().filter(|contract| {
        matches!(&contract.selected, fipe::typed::Selected::Value { origin: actual, site }
            if actual == origin && site.start == start && site.end == start + 2)
    }).collect();
    assert!(
        !contracts.is_empty(),
        "actual external written provider contract: {origin:?}"
    );
    for contract in contracts {
        assert_eq!(&contract.home, origin);
        assert!(
            contract.meanings.is_empty(),
            "monomorphic provider has no invented meanings"
        );
        assert!(
            !contract.reads.is_empty(),
            "actual generic member-read association"
        );
        let fipe::types::Type::Function { parameter, result } =
            &contract.callable
        else {
            panic!("returned callable boundary")
        };
        for ty in [parameter.as_ref(), result.as_ref()] {
            let fipe::types::Type::Limited { name, .. } = ty else {
                panic!("declared U8 place retained")
            };
            assert!(
                matches!(name.as_ref(), fipe::types::Type::Named { name, .. }
                if name.origin == fipe::resolve::Origin::Prelude && name.name == "U8")
            );
        }
    }
}

fn bound_order_test_ids(predicate: &fipe::hir::Predicate) -> Vec<usize> {
    use fipe::hir::Predicate;
    let mut pending = vec![predicate];
    let mut tests = Vec::new();
    while let Some(predicate) = pending.pop() {
        match predicate {
            Predicate::Test { index, .. } => {
                if !tests.contains(index) {
                    tests.push(*index);
                }
            }
            Predicate::All(parts) | Predicate::Any(parts) => {
                pending.extend(parts);
            }
            Predicate::Not(inner) => pending.push(inner),
            Predicate::Function { parameter, result } => {
                pending.push(result);
                pending.push(parameter);
            }
            Predicate::Nonzero { .. } => {}
        }
    }
    tests
}

fn owned_guard_operand(
    machine: &Machine,
    frame: &fipe::vm::BodyFrame,
    operand: fipe::mir::Operand,
) -> Option<fipe::value::Value> {
    use fipe::mir::Operand;
    match operand {
        Operand::Local(slot) => frame.locals.get(slot).cloned(),
        Operand::Capture(slot) => frame.captures.get(slot).cloned(),
        Operand::Global(definition) => {
            machine.globals().find_map(|(index, value)| {
                (index == definition).then(|| value.clone())
            })
        }
        Operand::Const(_) | Operand::Hidden(_) => None,
    }
}

#[path = "entries/beyond_return.rs"]
mod beyond_return;
#[path = "entries/bound_order.rs"]
mod bound_order;
#[path = "entries/compatibility.rs"]
mod compatibility;
#[path = "entries/declared_rows.rs"]
mod declared_rows;
#[path = "entries/empty_capture.rs"]
mod empty_capture;
#[path = "entries/external_members.rs"]
mod external_members;
#[path = "entries/fold_copy.rs"]
mod fold_copy;
#[path = "entries/fully_applied.rs"]
mod fully_applied;
#[path = "entries/guard_budget.rs"]
mod guard_budget;
#[path = "entries/guard_growth.rs"]
mod guard_growth;
#[path = "entries/member_contracts.rs"]
mod member_contracts;
#[path = "entries/nested_once.rs"]
mod nested_once;
#[path = "entries/nested_rows.rs"]
mod nested_rows;
#[path = "entries/owned_guards.rs"]
mod owned_guards;
#[path = "entries/plain.rs"]
mod plain;
#[path = "entries/prefix.rs"]
mod prefix;
#[path = "entries/projected_components.rs"]
mod projected_components;
#[path = "entries/public_deep.rs"]
mod public_deep;
#[path = "entries/raw_host.rs"]
mod raw_host;
#[path = "entries/same_spot.rs"]
mod same_spot;
#[path = "entries/saturated_receiver.rs"]
mod saturated_receiver;
#[path = "entries/sorted_witnesses.rs"]
mod sorted_witnesses;
#[path = "entries/two_level_rows.rs"]
mod two_level_rows;
