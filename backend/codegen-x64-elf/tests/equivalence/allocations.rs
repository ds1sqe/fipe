//! Aliasing and allocation charges when fitting host replies.

use super::*;

fn graph_echo_vm(
    program: &Program,
    reply: &Value,
    budget: Option<u64>,
) -> (Result<Value, Fault>, u64, Vec<(Request, Reply)>) {
    let mut machine = Machine::new(budget);
    let mut outcome = machine.run(program);
    let mut trace = Vec::new();
    loop {
        match outcome {
            Outcome::Done(result) => {
                if let Ok(value) = &result {
                    assert_eq!(
                        machine.lines(),
                        &[(program.bodies[program.main].node, value.clone())]
                    );
                } else {
                    assert!(machine.lines().is_empty());
                }
                return (result, machine.charged(), trace);
            }
            Outcome::Request(request @ Request::Call { .. }) => {
                assert!(machine.lines().is_empty());
                let answer = graph_echo_answer(program, &request, reply);
                trace.push((request, Reply::Value(Ok(answer.clone()))));
                outcome = machine.reply(program, Reply::Value(Ok(answer)));
            }
            other @ Outcome::Request(Request::File { .. }) => {
                panic!("unexpected graph protocol {other:?}")
            }
        }
    }
}

fn graph_echo_answer(
    program: &Program,
    request: &Request,
    reply: &Value,
) -> Value {
    let Request::Call {
        declaration,
        arguments,
        environment,
    } = request
    else {
        panic!("call")
    };
    assert!(environment.is_empty());
    match program.tables.borrow().declarations[*declaration]
        .label
        .as_str()
    {
        "number" => {
            assert!(arguments.is_empty());
            Value::Int(7)
        }
        "echo" => {
            assert!(matches!(arguments.as_slice(), [Value::Packed(_)]));
            reply.clone()
        }
        label => panic!("unexpected graph callback {label}"),
    }
}

fn graph_echo_native(
    executable: &Path,
    program: &Program,
    reply: &Value,
    budget: Option<u64>,
) -> (Result<Value, Fault>, u64, Vec<(Request, Reply)>) {
    let mut command = Command::new("sh");
    command
        .args(["-c", "exec \"$0\" 3>&1 4<&0 1>&2 0</dev/null"])
        .arg(executable)
        .env_remove("FIPE_BUDGET")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(budget) = budget {
        command.env("FIPE_BUDGET", budget.to_string());
    }
    let mut child = PipeChild::new(command.spawn().unwrap());
    let mut frames = child.stdout.take().unwrap();
    let mut replies = child.stdin.take().unwrap();
    let mut trace = Vec::new();
    let (result, charged) = loop {
        let mut length = [0; 8];
        frames.read_exact(&mut length).unwrap();
        let mut payload =
            vec![0; usize::try_from(u64::from_le_bytes(length)).unwrap()];
        frames.read_exact(&mut payload).unwrap();
        match Frame::decode(&payload).unwrap() {
            Frame::Call { request, lines } => {
                assert!(lines.is_empty());
                let answer = graph_echo_answer(program, &request, reply);
                if let Err(error) =
                    pipe_reply(&mut replies, &Ok(answer.clone()))
                {
                    drop(replies);
                    drop(frames);
                    drop(child);
                    panic!("graph reply failed before completion: {error}");
                }
                trace.push((request, Reply::Value(Ok(answer))));
            }
            Frame::Done {
                result,
                lines,
                charged,
            } => {
                if let Ok(value) = &result {
                    assert_eq!(
                        lines,
                        [(program.bodies[program.main].node, value.clone())]
                    );
                    let (Value::Tuple(a), Value::Tuple(b)) =
                        (value, &lines[0].1)
                    else {
                        panic!("returned graph")
                    };
                    assert!(
                        std::rc::Rc::ptr_eq(a, b),
                        "result/line root alias survives one frame"
                    );
                } else {
                    assert!(lines.is_empty());
                }
                break (result, charged);
            }
        }
    };
    drop(replies);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(i32::from(result.is_err())));
    (result, charged, trace)
}

#[test]
fn opaque_shared_data_echo_keeps_native_aliases_and_all_budget_observations() {
    let header = "pub type Key: Eq\npub number: Integer\npub echo: Key -> Key";
    let source = "use probe\ntype P: probe.Key { n: Integer }\nx: probe.Key = P probe.number\nprobe.echo x";
    let (unit, program) =
        Unit::new(source, vec![("probe".into(), header.into())], vec![])
            .unwrap();
    assert!(!program.tables.borrow().has_resources);
    let echo = program
        .tables
        .borrow()
        .declarations
        .iter()
        .find(|declaration| declaration.label == "echo")
        .unwrap()
        .ty
        .clone();
    let hir::Type::Function { parameter, result } = echo else {
        panic!("echo schema")
    };
    assert_eq!(parameter, result);
    let child = std::rc::Rc::new(vec![Value::Int(7)]);
    let shared = Value::Tuple(std::rc::Rc::new(vec![
        Value::Tuple(child.clone()),
        Value::Tuple(child),
    ]));
    let expanded = Value::Tuple(std::rc::Rc::new(vec![
        Value::Tuple(std::rc::Rc::new(vec![Value::Int(7)])),
        Value::Tuple(std::rc::Rc::new(vec![Value::Int(7)])),
    ]));
    assert_eq!(shared, expanded);
    let shared_bytes = codec::encode_reply(&Ok(shared.clone())).unwrap();
    let expanded_bytes = codec::encode_reply(&Ok(expanded.clone())).unwrap();
    assert_ne!(
        shared_bytes, expanded_bytes,
        "aliases are now explicit wire data"
    );
    let decoded = codec::decode_reply(&shared_bytes).unwrap().unwrap();
    let Value::Tuple(parts) = &decoded else {
        panic!("decoded tuple")
    };
    let (Value::Tuple(a), Value::Tuple(b)) = (&parts[0], &parts[1]) else {
        panic!("decoded children")
    };
    assert!(std::rc::Rc::ptr_eq(a, b));
    assert_eq!(decoded, shared);
    let executable =
        common::executable("opaque-shared-data-echo", &unit, &program);
    let mut whole = Vec::new();
    for reply in [&shared, &expanded] {
        let vm = graph_echo_vm(&program, reply, None);
        let native = graph_echo_native(&executable, &program, reply, None);
        assert!(vm.0.is_ok());
        assert_eq!(native, vm);
        assert_eq!(vm.2.len(), 2);
        whole.push(vm.1);
        for budget in [0, vm.1 / 2, vm.1 - 1, vm.1] {
            assert_eq!(
                graph_echo_native(&executable, &program, reply, Some(budget)),
                graph_echo_vm(&program, reply, Some(budget)),
                "budget {budget}"
            );
        }
    }
    // The data walk's visit and edge, and `host_built`'s visit, less the
    // comparison with the type that the shared child was fitted to before.
    assert_eq!(
        whole[1] - whole[0],
        2,
        "expanded control still has distinct allocation work"
    );
    assert_eq!(
        graph_echo_vm(&program, &decoded, None),
        graph_echo_vm(&program, &shared, None)
    );
}

/// The reply fit pays for the allocations it looks up, linearly and
/// alike on the VM and natively: each pair of a `Vec<Integer * Integer>`
/// reply costs one unit more, whatever the reply's size.
#[test]
fn a_reply_s_fit_costs_one_unit_per_allocation_as_on_the_vm() {
    let header = "pub rows: Integer -> Vec<Integer * Integer>";
    let source = "use probe\nlen (probe.rows 1)";
    let (unit, program) =
        Unit::new(source, vec![("probe".into(), header.into())], vec![])
            .unwrap();
    let executable = common::executable("reply-fit-scale", &unit, &program);
    let mut charged = Vec::new();
    for n in [0, 1, 16, 256, 4096] {
        let reply = |_: &Request| {
            Value::seq(
                (0..n)
                    .map(|i| {
                        Value::Tuple(std::rc::Rc::new(vec![
                            Value::Int(i),
                            Value::Int(i),
                        ]))
                    })
                    .collect(),
            )
        };
        let vm = host_run_vm(&program, None, reply);
        let native = host_run_native(&executable, None, reply);
        assert_eq!(vm.0, Ok(Value::Int(n)), "{n}");
        assert_eq!(native.0, vm.0, "{n}");
        assert_eq!(native.3, vm.3, "units at {n}");
        charged.push((n, vm.3));
    }
    let (_, base) = charged[0];
    for &(n, units) in &charged {
        assert_eq!(units, base + u64::try_from(n).unwrap(), "{charged:?}");
    }
}
