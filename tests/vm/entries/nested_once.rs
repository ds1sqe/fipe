//! Predicate execution and alias guards across nested wrappers.
use super::*;

const NESTED_ONCE_METHODS: &str = "pub type Checked: Integer where self < 10\npub type M { pub n: Integer }\nimpl M { op: (enabled: Bool) -> (a: Integer) -> (b: Integer) -> (n: Checked) -> (self: Self) -> Integer }\n";
const NESTED_ONCE_HOST: &str = "pub arg: () -> Integer\npub again: () -> Integer\npub seen: (Bool -> Integer -> Integer) -> Integer\npub saved: (Bool -> Integer) -> Integer\n";
const NESTED_ONCE_MAIN: &str = "use host\nuse methods\nget = m => m.op\nf = get (methods.M 7)\ng = f 2\nh = g 3\nseen = host.seen h\np = h (host.arg ())\nsaved_p = host.saved p\nfirst = True | p\nq = h (host.again ())\nsaved_q = host.saved q\nfirst + (True | q)\n";

fn nested_once_path(
    program: &fipe::mir::Program,
    root: &std::rc::Rc<fipe::value::Closure>,
) -> Vec<std::rc::Rc<fipe::value::Closure>> {
    use fipe::value::Value;
    let mut path = vec![root.clone()];
    for _ in 0..8 {
        let current = path.last().unwrap();
        let Some(binding) = &program.bodies[current.body].binding else {
            return path;
        };
        assert_eq!(program.bodies[current.body].arity, binding.open.len());
        let Some(Value::Function(child)) =
            current.captures.get(binding.callee_capture)
        else {
            panic!("actual generated wrapper captures its callable")
        };
        path.push(child.clone());
    }
    panic!("bounded source wrapper path must terminate")
}

fn nested_once_original(
    program: &fipe::mir::Program,
    path: &[std::rc::Rc<fipe::value::Closure>],
) -> (usize, usize) {
    use fipe::value::Value;
    assert_eq!(path.len(), 3, "h must have two actual open-wrapper edges");
    assert!(path[..2].iter().all(|closure| closure.filled.is_empty()));
    let h = program.bodies[path[0].body].binding.as_ref().unwrap();
    let g = program.bodies[path[1].body].binding.as_ref().unwrap();
    assert_eq!(h.open, [0, 2]);
    assert_eq!(g.open, [0, 2, 3]);
    let position = g.open[h.open[1]] + path[2].filled.len();
    assert_eq!(position, 4, "positional n must map through both wrappers");
    let leaf = &path[2];
    assert_eq!(program.bodies[leaf.body].arity, 5);
    assert_eq!(leaf.filled.len(), 1);
    assert!(
        matches!(&leaf.filled[0], Value::Record(receiver) if receiver.fields == [Value::Int(7)])
    );
    let context = program.receiver_contexts[leaf.body].as_ref().unwrap();
    let entry = context
        .input_contract
        .expect("selected declared row contract");
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "methods"
                && NESTED_ONCE_METHODS.get(test.span.start..test.span.end)
                    == Some("self < 10"))
            .then_some(index)
        })
        .collect();
    assert_eq!(tests.len(), 1, "actual source-linked pure Test");
    let guard: Vec<_> = leaf
        .guards
        .iter()
        .filter(|guard| guard.entry == entry && guard.spot == position)
        .collect();
    assert_eq!(guard.len(), 1, "actual refined leaf guard before binding");
    assert!(bound_order_test_ids(&guard[0].predicate).contains(&tests[0]));
    assert!(bound_order_test_ids(&tables.entries[entry].predicate)
        .contains(&tests[0]));
    (entry, position)
}

fn nested_once_private(
    program: &fipe::mir::Program,
    original: &[std::rc::Rc<fipe::value::Closure>],
    partial: &std::rc::Rc<fipe::value::Closure>,
    entry: usize,
    position: usize,
) {
    use std::rc::Rc;
    let private = nested_once_path(program, partial);
    assert_eq!(
        private.len(),
        4,
        "p/q adds one wrapper above private h path"
    );
    assert_eq!(
        program.bodies[private[0].body]
            .binding
            .as_ref()
            .unwrap()
            .open,
        [0]
    );
    for (old, new) in original.iter().zip(&private[1..]) {
        assert_eq!(old.body, new.body);
        assert!(
            !Rc::ptr_eq(old, new),
            "each captured edge must be copied privately"
        );
        assert_eq!(old.filled, new.filled);
        let capture = program.bodies[old.body]
            .binding
            .as_ref()
            .map(|binding| binding.callee_capture);
        for (index, (a, b)) in
            old.captures.iter().zip(&new.captures).enumerate()
        {
            if Some(index) != capture {
                assert_eq!(a, b);
            }
        }
        for guard in &new.guards {
            let same = old
                .guards
                .iter()
                .find(|prior| {
                    prior.entry == guard.entry && prior.spot == guard.spot
                })
                .unwrap();
            assert!(Rc::ptr_eq(&same.witnesses, &guard.witnesses));
        }
    }
    assert!(
        original[2]
            .guards
            .iter()
            .any(|guard| guard.entry == entry && guard.spot == position),
        "original alias still owns its guard"
    );
    assert!(
        !private[3]
            .guards
            .iter()
            .any(|guard| guard.entry == entry && guard.spot == position),
        "successful early guard is discharged only in private leaf"
    );
}

fn nested_once_test_position(program: &fipe::mir::Program) -> (usize, usize) {
    use fipe::mir::{Statement, Terminator};
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "methods"
                && NESTED_ONCE_METHODS.get(test.span.start..test.span.end)
                    == Some("self < 10"))
            .then_some(index)
        })
        .collect();
    assert_eq!(tests.len(), 1, "unique actual pure source Test");
    let body = program.tests[tests[0]].expect("actual compiled pure Test body");
    let blocks = &program.bodies[body].blocks;
    for block in blocks {
        let edges = match &block.terminator {
            Terminator::Goto(target) | Terminator::Call { target, .. } => {
                vec![*target]
            }
            Terminator::Switch {
                cases, otherwise, ..
            } => cases
                .iter()
                .map(|(_, target)| *target)
                .chain(otherwise.iter().copied())
                .collect(),
            Terminator::Test { pass, fail, .. } => vec![*pass, *fail],
            Terminator::Return | Terminator::Unreachable => vec![],
        };
        assert!(
            !edges.contains(&0),
            "simple source Test must not jump back to entry"
        );
    }
    let first = blocks[0]
        .statements
        .iter()
        .position(|statement| !matches!(statement, Statement::Charge(_)))
        .unwrap_or(blocks[0].statements.len());
    assert!(
        blocks[0].nodes.get(first).is_some(),
        "actual first announced entry position"
    );
    (body, first)
}

fn nested_once_program() -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations
        .module("methods", NESTED_ONCE_METHODS)
        .expect("stage 1 methods declaration admission");
    declarations
        .module("host", NESTED_ONCE_HOST)
        .expect("stage 1 host declaration admission");
    let module =
        parse(lex(NESTED_ONCE_MAIN)).expect("stage 1 checked public syntax");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("stage 2 positional Bool-hole source admission");
    check::program(&unit)
}

fn nested_once_operation(
    joined: &fipe::mir::Program,
    arguments: &[super::Value],
) {
    use fipe::value::Value;
    let [Value::Record(boolean), Value::Int(2), Value::Int(3), Value::Int(3), Value::Record(receiver)] =
        arguments
    else {
        panic!("actual original raw row arguments")
    };
    let tables = joined.tables.borrow();
    assert_eq!(tables.meanings[boolean.meaning].label, "Bool");
    assert_eq!(
        tables.meanings[boolean.meaning].constructors[boolean.constructor]
            .label,
        "True"
    );
    assert!(boolean.fields.is_empty());
    assert_eq!(receiver.fields, [Value::Int(7)]);
}

fn nested_once_saved(
    joined: &fipe::mir::Program,
    arguments: &[super::Value],
    test_entries: usize,
    saved: usize,
    contract: (usize, usize),
    original: &[std::rc::Rc<fipe::value::Closure>],
) {
    use fipe::value::Value;
    assert_eq!(
        test_entries, saved,
        "exactly one predicate before each save"
    );
    let [Value::Function(partial)] = arguments else {
        panic!("actual saved Bool partial")
    };
    let (entry, position) = contract;
    nested_once_private(joined, original, partial, entry, position);
}

fn assert_nested_once_result(
    first: i64,
    second: i64,
    result: Result<super::Value, fipe::vm::Fault>,
    calls: &[String],
    contract: Option<(usize, usize)>,
) {
    use fipe::value::Value;
    if first < 10 && second < 10 {
        assert_eq!(result.unwrap(), Value::Int(14));
        assert_eq!(
            calls,
            ["seen", "arg", "saved", "op", "again", "saved", "op"]
        );
    } else {
        let fault = result.unwrap_err();
        let Reason::Failed { entry, value } = fault.reason else {
            panic!("actual Checked refusal: {fault:?}")
        };
        assert_eq!(Some(entry), contract.map(|(entry, _)| entry));
        assert_eq!(value, "300");
        if first >= 10 {
            assert_eq!(calls, ["seen", "arg",]);
        } else {
            assert_eq!(calls, ["seen", "arg", "saved", "op", "again",]);
        }
    }
}

fn nested_once_seen(
    joined: &fipe::mir::Program,
    arguments: &[super::Value],
    test_entries: usize,
) -> Vec<std::rc::Rc<fipe::value::Closure>> {
    use fipe::value::Value;
    assert_eq!(test_entries, 0, "no Test before checked input binding");
    let [Value::Function(function)] = arguments else {
        panic!("actual source h function")
    };
    nested_once_path(joined, function)
}

fn nested_once_test_entry(
    machine: &Machine,
    test_body: usize,
    first_position: usize,
) -> Option<(usize, usize, usize)> {
    if let Some(fipe::vm::Frame::Body(frame)) = machine.frames().last() {
        if frame.body == test_body
            && frame.block == 0
            && frame.statement == first_position
        {
            return Some((frame.body, frame.block, frame.statement));
        }
    }
    None
}

fn assert_nested_once_counts(
    first: i64,
    second: i64,
    test_entries: usize,
    saved: usize,
    operations: usize,
) {
    if first < 10 && second < 10 {
        assert_eq!((test_entries, saved, operations), (2, 2, 2));
    } else if first >= 10 {
        assert_eq!((test_entries, saved, operations), (1, 0, 0));
    } else {
        assert_eq!((test_entries, saved, operations), (2, 1, 1));
    }
}

fn nested_once_argument(
    label: &str,
    arguments: &[super::Value],
    original_present: bool,
    test_entries: usize,
    first: i64,
    second: i64,
) -> super::Value {
    use fipe::value::Value;
    assert_eq!(arguments, [Value::Unit]);
    assert!(
        original_present,
        "stage 3 nested maps observed before admission"
    );
    assert_eq!(
        test_entries,
        usize::from(label != "arg"),
        "Test count before source argument effect"
    );
    Value::Int(if label == "arg" { first } else { second })
}

fn nested_once_request_identity(
    joined: &fipe::mir::Program,
    declaration: usize,
) -> (String, String) {
    {
        let tables = joined.tables.borrow();
        let declaration = &tables.declarations[declaration];
        (
            tables.namespaces[declaration.namespace].clone(),
            declaration.label.clone(),
        )
    }
}

fn nested_once_case(first: i64, second: i64) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    let program = nested_once_program();
    let mut machine = Machine::new(Some(1 << 20));
    machine.begin(&program);
    let (test_body, first_position) =
        nested_once_test_position(machine.program().unwrap());
    let mut calls = Vec::new();
    let mut original = None;
    let mut contract = None;
    let mut test_entries = 0;
    let mut saved = 0;
    let mut operations = 0;
    for _ in 0..20_000 {
        match machine.next_stop() {
            fipe::vm::Stop::Before(node) => {
                if let Some((body, block, statement)) =
                    nested_once_test_entry(&machine, test_body, first_position)
                {
                    test_entries += 1;
                    println!("NESTED_ONCE_TEST_ENTER count={test_entries} body={body} block={block} statement={statement} node={node}");
                }
            }
            fipe::vm::Stop::After(..) => {}
            fipe::vm::Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let joined = machine.program().unwrap();
                let (namespace, label) =
                    nested_once_request_identity(joined, declaration);
                println!("NESTED_ONCE_REQUEST {namespace}.{label} args={arguments:?}");
                let reply = match (namespace.as_str(), label.as_str()) {
                    ("host", "seen") => {
                        let path =
                            nested_once_seen(joined, &arguments, test_entries);
                        contract = Some(nested_once_original(joined, &path));
                        original = Some(path);
                        Value::Int(0)
                    }
                    ("host", "arg" | "again") => nested_once_argument(
                        &label,
                        &arguments,
                        original.is_some(),
                        test_entries,
                        first,
                        second,
                    ),
                    ("host", "saved") => {
                        saved += 1;
                        nested_once_saved(
                            joined,
                            &arguments,
                            test_entries,
                            saved,
                            contract.unwrap(),
                            original.as_ref().unwrap(),
                        );
                        Value::Int(0)
                    }
                    ("methods", "op") => {
                        operations += 1;
                        assert_eq!(test_entries, operations, "final invocation must not replay admitted predicate");
                        nested_once_operation(joined, &arguments);
                        Value::Int(7)
                    }
                    _ => panic!("unexpected callback {namespace}.{label}"),
                };
                calls.push(label);
                machine.answer(Reply::Value(Ok(reply)));
            }
            fipe::vm::Stop::Done(result) => {
                println!("NESTED_ONCE_DONE result={result:?} calls={calls:?}");
                assert_nested_once_result(
                    first, second, result, &calls, contract,
                );
                assert_nested_once_counts(
                    first,
                    second,
                    test_entries,
                    saved,
                    operations,
                );
                return;
            }
            fipe::vm::Stop::Request(other) => {
                panic!("unexpected request {other:?}")
            }
        }
    }
    panic!("bounded nested/once driver must finish")
}

#[test]
fn declared_row_nested_wrappers_discharge_privately_and_run_predicate_once() {
    nested_once_case(3, 3);
}

#[test]
fn declared_row_nested_wrappers_refuse_before_first_escape() {
    nested_once_case(300, 3);
}

#[test]
fn declared_row_nested_wrappers_preserve_original_alias_guard() {
    nested_once_case(3, 300);
}
