//! Raw calls and value reads with different argument prefixes.
use super::*;

const PREFIX_SEMANTICS_HOST: &str = "pub raw: () -> Integer\npub arg: () -> Integer\npub saved: (Integer -> Integer) -> Integer\npub saved2: (Integer -> Integer -> Integer) -> Integer\n";
const PREFIX_RAW_RETURN: &str = "use host\nouter: Integer -> Integer -> Integer = x => { ignored = host.raw ()\n y => x + y }\nid = f => f\nf = id outer\ng = f (host.arg ())\nhost.saved g\ng 9\n";
const PREFIX_ZERO_SUPPLY: &str = "use host\nouter: Integer -> Integer -> Integer = x => { ignored = host.raw ()\n y => x + y }\nkeep = f => f\ng = keep outer\nhost.saved2 g\ng 3 9\n";

fn prefix_semantics_program(source: &str) -> fipe::mir::Program {
    let mut declarations = Declarations::new();
    declarations.module("host", PREFIX_SEMANTICS_HOST).unwrap();
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    check::program(&unit)
}

fn prefix_semantics_run(
    program: &fipe::mir::Program,
    expected: &[&str],
    argument: i64,
    mut observe: impl FnMut(&Machine, &str, &[fipe::value::Value]),
) {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    let mut machine = Machine::new(Some(1 << 20));
    let mut outcome = machine.run(program);
    let mut calls = Vec::new();
    for _ in 0..8 {
        match outcome {
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                let label = {
                    let tables = machine.program().unwrap().tables.borrow();
                    let declaration = &tables.declarations[declaration];
                    assert_eq!(
                        tables.namespaces[declaration.namespace],
                        "host"
                    );
                    declaration.label.clone()
                };
                observe(&machine, &label, &arguments);
                let reply = match label.as_str() {
                    "arg" => {
                        assert_eq!(arguments, [Value::Unit]);
                        argument
                    }
                    "raw" => {
                        assert_eq!(arguments, [Value::Unit]);
                        7
                    }
                    "saved" | "saved2" => {
                        assert!(matches!(
                            arguments.as_slice(),
                            [Value::Function(_)]
                        ));
                        7
                    }
                    _ => panic!("unexpected callback {label}"),
                };
                calls.push(label);
                assert!(calls.len() <= expected.len());
                outcome =
                    machine.reply(program, Reply::Value(Ok(Value::Int(reply))));
            }
            Outcome::Done(result) => {
                assert_eq!(calls, expected);
                assert_eq!(result.unwrap(), Value::Int(12));
                return;
            }
            Outcome::Request(other) => {
                panic!("typed callbacks only: {other:?}")
            }
        }
    }
    panic!("bounded prefix effect sequence must finish");
}

fn prefix_semantics_calls_at(
    program: &fipe::mir::Program,
    source: &str,
    text: &str,
) -> Vec<usize> {
    let start = source.find(text).unwrap();
    let tables = program.tables.borrow();
    program
        .bodies
        .iter()
        .flat_map(|body| &body.blocks)
        .filter_map(|block| {
            let fipe::mir::Terminator::Call {
                callee: fipe::mir::Callee::Value(_),
                args,
                ..
            } = &block.terminator
            else {
                return None;
            };
            block
                .nodes
                .last()
                .is_some_and(|node| {
                    let node = &tables.nodes[*node];
                    tables.namespaces[node.namespace] == "main"
                        && node.span.start == start
                        && node.span.end == start + text.len()
                })
                .then_some(args.len())
        })
        .collect()
}

#[test]
fn a_positive_value_prefix_enters_raw_arity_one_before_saving_its_result() {
    use fipe::value::Value;
    let call = "f (host.arg ())";
    assert_eq!(PREFIX_RAW_RETURN.matches(call).count(), 1);
    let start = PREFIX_RAW_RETURN.find(call).unwrap();
    let stage = (start, start + call.len());
    let mut declarations = Declarations::new();
    declarations.module("host", PREFIX_SEMANTICS_HOST).unwrap();
    let module = parse(lex(PREFIX_RAW_RETURN)).unwrap();
    let resolved = fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed =
        fipe::infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let bound = typed
        .bound
        .get(&stage)
        .expect("actual concrete function-value call");
    assert_eq!(bound.spots.len(), 2);
    assert_eq!(bound.open, [1]);
    assert!(bound.defaults.is_empty());
    assert_eq!(bound.supplies.len(), 1);
    assert_eq!(bound.supplies[0].0, 0);
    let program = prefix_semantics_program(PREFIX_RAW_RETURN);
    assert_eq!(
        prefix_semantics_calls_at(&program, PREFIX_RAW_RETURN, call),
        [1]
    );
    let mut raw_body = None;
    prefix_semantics_run(
        &program,
        &["arg", "raw", "saved"],
        3,
        |machine, label, arguments| {
            let joined = machine.program().unwrap();
            if label == "raw" {
                let fipe::vm::Frame::Body(frame) =
                    machine.frames().last().unwrap()
                else {
                    panic!("actual raw body")
                };
                assert_eq!(joined.bodies[frame.body].arity, 1);
                raw_body = Some(frame.body);
            } else if label == "saved" {
                let [Value::Function(function)] = arguments else {
                    panic!("actual returned closure")
                };
                assert_ne!(Some(function.body), raw_body);
                assert!(raw_body.is_some(), "outer raw body already executed");
                assert_eq!(joined.bodies[function.body].arity, 1);
                assert!(function.filled.is_empty());
                assert_eq!(function.captures, [Value::Int(3)]);
            }
        },
    );
}

#[test]
fn a_zero_supply_value_read_does_not_synthesize_a_call() {
    use fipe::value::Value;
    let program = prefix_semantics_program(PREFIX_ZERO_SUPPLY);
    let start = PREFIX_ZERO_SUPPLY.find("keep = f => f").unwrap()
        + "keep = f => ".len();
    let tables = program.tables.borrow();
    assert!(!program.bodies.iter().flat_map(|body| &body.blocks).any(|block| {
        matches!(&block.terminator, fipe::mir::Terminator::Call { callee: fipe::mir::Callee::Value(_), args, .. } if args.is_empty())
            && block.nodes.last().is_some_and(|node| {
                let node = &tables.nodes[*node];
                tables.namespaces[node.namespace] == "main" && node.span.start == start && node.span.end == start + 1
            })
    }), "plain zero-supply read must not introduce Value Call0");
    drop(tables);
    let mut saved_body = None;
    prefix_semantics_run(
        &program,
        &["saved2", "raw"],
        3,
        |machine, label, arguments| {
            let joined = machine.program().unwrap();
            if label == "saved2" {
                let [Value::Function(function)] = arguments else {
                    panic!("unentered outer function")
                };
                assert_eq!(joined.bodies[function.body].arity, 1);
                assert!(function.filled.is_empty());
                assert!(function.captures.is_empty());
                saved_body = Some(function.body);
            } else if label == "raw" {
                let fipe::vm::Frame::Body(frame) =
                    machine.frames().last().unwrap()
                else {
                    panic!("actual raw body")
                };
                assert_eq!(Some(frame.body), saved_body);
            }
        },
    );
}
