//! Packed wrappers, constants and opaque reply admission costs.

use super::*;

#[test]
fn packed_written_wrapper_ord_and_nested_layers_match_the_vm() {
    fn layers(value: &Value, program: &Program, same_alias: bool) {
        let Value::Tuple(parts) = value else {
            panic!("nested result tuple")
        };
        assert_eq!(parts[2], Value::Int(7));
        let [Value::Packed(child), Value::Packed(shape), _] = parts.as_slice()
        else {
            panic!("both actual wrappers")
        };
        let tables = program.tables.borrow();
        let named = |label: &str| hir::Type::Meaning {
            index: tables
                .meanings
                .iter()
                .position(|meaning| meaning.label == label)
                .unwrap(),
            arguments: vec![],
        };
        assert_eq!(child.source_type(), &named("P"));
        assert_eq!(child.target_type(), &named("Child"));
        assert_eq!(shape.source_type(), &named("Child"));
        assert_eq!(shape.target_type(), &named("Shape"));
        let Value::Packed(retained) = shape.value() else {
            panic!("outer wrapper retains Child")
        };
        assert_eq!(retained.source_type(), child.source_type());
        assert_eq!(retained.target_type(), child.target_type());
        if same_alias {
            assert!(std::rc::Rc::ptr_eq(retained, child));
        }
    }

    for (name, member, header, source, expected) in [
        ("packed_written_wrapper_ord_precedes_payload_order", "cmp", "pub type Key: Ord\nimpl Key: Ord { eq: Self -> (self: Self) -> Bool = other self => False, cmp: Self -> (self: Self) -> Ordering = other self => Greater }", "use probe\ntype P: probe.Key { n: Integer }\na: probe.Key = P 1\nb: probe.Key = P 2\na < b", "False"),
        ("packed_nested_written_wrapper_eq_precedes_payload_inequality", "eq", "pub type Key: Eq\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool = other self => True }", "use probe\ntype P: probe.Key { n: Integer }\nx: probe.Key = P 1\ny: probe.Key = P 2\n(x, 0) == (y, 0)", "True"),
        ("packed_nested_written_wrapper_show_preserves_argument_parentheses", "show", "pub type Key: Show\nimpl Key: Show { show: (self: Self) -> String = self => \"key word\" }", "use probe\ntype P: probe.Key { n: Integer }\ntype Holder: Show { item: probe.Key }\nx: probe.Key = P 7\nshow (x, Holder x)", "\"(key word, Holder (key word))\""),
    ] {
        let (unit, program) = Unit::new(source, vec![("probe".into(), header.into())], vec![]).unwrap();
        {
            let tables = program.tables.borrow();
            let key = tables.meanings.iter().position(|meaning| meaning.label == "Key" && tables.namespaces[meaning.namespace] == "probe").unwrap();
            assert!(tables.dispatch.iter().filter(|dispatch| dispatch.label == member).flat_map(|dispatch| &dispatch.rows).any(|row| {
                matches!(row.receiver, hir::Type::Meaning { index, .. } if index == key)
                    && matches!(row.target, hir::Implementation::Definition { index, .. } if program.definitions[index].is_some())
            }), "the actual wrapper owns a reached written body");
        }
        let (observed, _, code) = equal_prepared(name, source, &unit, &program);
        assert_eq!(code, 0);
        assert!(observed.trace.is_empty(), "written wrapper bodies require no Host callback");
        assert_eq!(value::structural::show(observed.result.as_ref().unwrap(), &program.tables.borrow()), expected);
    }

    let source = "type Shape where self.area: Integer\ntype Child: Shape & Show\ntype P: Child { n: Integer }\nimpl P: Shape { area = self => self.n }\nimpl P: Show { show = self => self.n.show }\nx: Child = P 7\ny: Shape = x\n(x, y, y.area)";
    let (unit, program) = unit(source);
    let Outcome::Done(Ok(value)) = Machine::new(None).run(&program) else {
        panic!("actual VM nested producer")
    };
    layers(&value, &program, true);
    let (observed, _, code) =
        equal_prepared("packed_nested_layers", source, &unit, &program);
    assert_eq!(code, 0);
    assert!(observed.trace.is_empty());
    layers(observed.result.as_ref().unwrap(), &program, false);
}

#[test]
fn packed_constant_targets_survive_compilation_and_codec() {
    let source = "type A: Eq & Show\ntype B: Eq & Show\ntype P: A & B { n: Integer }\nx: A = P 7\ny: B = P 7\nCompile (x, y)";
    let (observed, _, code) = equal("packed_constant_targets", source);
    assert_eq!(code, 0);
    let value = observed.result.unwrap();
    let Value::Tuple(parts) = &value else {
        panic!("constant tuple")
    };
    let [Value::Packed(a), Value::Packed(b)] = parts.as_slice() else {
        panic!("two constant packs")
    };
    assert_eq!(a.source_type(), b.source_type());
    assert_ne!(
        a.target_type(),
        b.target_type(),
        "constant interning must preserve each target"
    );
    assert_eq!(a, b, "targets do not affect language equality");
    let frame = Frame::Done {
        result: Ok(value.clone()),
        lines: vec![],
        charged: 0,
    };
    let Frame::Done {
        result: Ok(Value::Tuple(decoded)),
        ..
    } = Frame::decode(&frame.encode().unwrap()).unwrap()
    else {
        panic!("ordinary data-only constant codec")
    };
    let [Value::Packed(da), Value::Packed(db)] = decoded.as_slice() else {
        panic!("decoded packs")
    };
    assert_eq!(da.source_type(), a.source_type());
    assert_eq!(da.target_type(), a.target_type());
    assert_eq!(db.target_type(), b.target_type());
    assert_eq!(a, da);
    assert_eq!(da, b);
    assert_eq!(a, b, "descriptive constant equality must be transitive");

    let runtime = source.replace("Compile (x, y)", "(x, y)");
    let (_, program) = unit(&runtime);
    assert!(
        program
            .bodies
            .iter()
            .flat_map(|body| &body.blocks)
            .flat_map(|block| &block.statements)
            .filter(|statement| matches!(
                statement,
                mir::Statement::Assign(_, mir::Rvalue::Pack { .. })
            ))
            .count()
            >= 2,
        "ordinary producer must execute real Pack assignments"
    );
    let Outcome::Done(Ok(runtime_value @ Value::Tuple(_))) =
        Machine::new(None).run(&program)
    else {
        panic!("actual runtime packed producer")
    };
    let Value::Tuple(runtime_parts) = &runtime_value else {
        unreachable!()
    };
    let [Value::Packed(checked_a), Value::Packed(checked_b)] =
        runtime_parts.as_slice()
    else {
        panic!("runtime packs")
    };
    let frame = Frame::Done {
        result: Ok(runtime_value.clone()),
        lines: vec![],
        charged: 0,
    };
    let Frame::Done {
        result: Ok(Value::Tuple(decoded)),
        ..
    } = Frame::decode(&frame.encode().unwrap()).unwrap()
    else {
        panic!("runtime-to-descriptive codec")
    };
    let [Value::Packed(descriptive_a), Value::Packed(descriptive_b)] =
        decoded.as_slice()
    else {
        panic!("decoded runtime packs")
    };
    assert_ne!(checked_a.target_type(), checked_b.target_type());
    assert_eq!(descriptive_a.target_type(), checked_a.target_type());
    assert_eq!(descriptive_b.target_type(), checked_b.target_type());
    assert_eq!(checked_a, descriptive_a);
    assert_eq!(descriptive_a, checked_b);
    assert_eq!(
        checked_a, checked_b,
        "actual checked/descriptive equality must be transitive"
    );
}

fn admission_answer(
    program: &Program,
    declaration: usize,
    arguments: &[Value],
    descriptive: bool,
) -> Value {
    match program.tables.borrow().declarations[declaration]
        .label
        .as_str()
    {
        "number" => {
            assert!(arguments.is_empty());
            Value::Int(7)
        }
        "echo" => {
            let [Value::Packed(packed)] = arguments else {
                panic!("actual runtime Pack")
            };
            let hir::Type::Meaning { index, .. } = packed.target_type() else {
                panic!("nominal Key")
            };
            assert_eq!(program.tables.borrow().meanings[*index].label, "Key");
            if descriptive {
                Value::Packed(std::rc::Rc::new(
                    value::Packed::from_data(
                        packed.source_type().clone(),
                        packed.target_type().clone(),
                        packed.value(),
                    )
                    .unwrap(),
                ))
            } else {
                arguments[0].clone()
            }
        }
        label => panic!("unexpected admission callback {label}"),
    }
}

fn admission_vm(
    program: &Program,
    budget: Option<u64>,
    descriptive: bool,
) -> (Result<Value, Fault>, u64, Vec<String>, Option<u64>) {
    let mut machine = Machine::new(budget);
    let mut outcome = machine.run(program);
    let mut calls = Vec::new();
    let mut reply_work = None;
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
                return (result, machine.charged(), calls, reply_work);
            }
            Outcome::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert!(environment.is_empty());
                assert!(machine.lines().is_empty());
                let label = program.tables.borrow().declarations[declaration]
                    .label
                    .clone();
                let answer = admission_answer(
                    program,
                    declaration,
                    &arguments,
                    descriptive,
                );
                calls.push(label.clone());
                let before = machine.charged();
                outcome = machine.reply(program, Reply::Value(Ok(answer)));
                if label == "echo" {
                    reply_work = Some(machine.charged() - before);
                }
            }
            other @ Outcome::Request(Request::File { .. }) => {
                panic!("unexpected {other:?}")
            }
        }
    }
}

fn admission_native(
    executable: &Path,
    program: &Program,
    budget: Option<u64>,
) -> (Result<Value, Fault>, u64, Vec<String>) {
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
    let mut calls = Vec::new();
    let (result, charged) = loop {
        let mut length = [0; 8];
        frames.read_exact(&mut length).unwrap();
        let mut payload =
            vec![0; usize::try_from(u64::from_le_bytes(length)).unwrap()];
        frames.read_exact(&mut payload).unwrap();
        match Frame::decode(&payload).unwrap() {
            Frame::Call {
                request:
                    Request::Call {
                        declaration,
                        arguments,
                        environment,
                    },
                lines,
            } => {
                assert!(
                    environment.is_empty(),
                    "the admission fixture opens no environment"
                );
                assert!(
                    lines.is_empty(),
                    "no main value completes before these callbacks"
                );
                calls.push(
                    program.tables.borrow().declarations[declaration]
                        .label
                        .clone(),
                );
                let answer =
                    admission_answer(program, declaration, &arguments, false);
                if let Err(error) = pipe_reply(&mut replies, &Ok(answer)) {
                    drop(replies);
                    drop(frames);
                    drop(child);
                    panic!("admission reply failed before completion: {error}");
                }
            }
            Frame::Done {
                result,
                charged,
                lines,
            } => {
                if let Ok(value) = &result {
                    assert_eq!(
                        lines,
                        [(program.bodies[program.main].node, value.clone())]
                    );
                } else {
                    assert!(
                        lines.is_empty(),
                        "failed admission completes no line"
                    );
                }
                break (result, charged);
            }
            other @ Frame::Call {
                request: Request::File { .. },
                ..
            } => panic!("unexpected native admission protocol {other:?}"),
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
    (result, charged, calls)
}

#[test]
fn opaque_packed_reply_admission_work_is_independent_of_private_proof() {
    let header = "pub type Key: Eq\npub number: Integer\npub echo: Key -> Key";
    let source = "use probe\ntype P: probe.Key { n: Integer }\nx: probe.Key = P probe.number\nprobe.echo x";
    let (unit, program) =
        Unit::new(source, vec![("probe".into(), header.into())], vec![])
            .unwrap();
    assert!(!program.tables.borrow().has_resources);
    assert!(program
        .bodies
        .iter()
        .flat_map(|body| &body.blocks)
        .flat_map(|block| &block.statements)
        .any(|statement| matches!(
            statement,
            mir::Statement::Assign(_, mir::Rvalue::Pack { .. })
        )));
    let checked = admission_vm(&program, None, false);
    let descriptive = admission_vm(&program, None, true);
    assert!(checked.0.is_ok());
    assert_eq!(checked, descriptive);
    // With the fit's lookups of the pack and of its content, and
    // `host_built`'s visit of the pack.
    assert_eq!(checked.3, Some(7));
    assert_eq!(checked.2, ["number", "echo"]);
    let executable =
        common::executable("opaque-packed-reply-work", &unit, &program);
    let native = admission_native(&executable, &program, None);
    assert_eq!(native, (checked.0.clone(), checked.1, checked.2.clone()));
    for budget in [0, checked.1 - 1, checked.1] {
        let vm = admission_vm(&program, Some(budget), false);
        let descriptive = admission_vm(&program, Some(budget), true);
        assert_eq!(
            vm, descriptive,
            "private-proof independence under budget {budget}"
        );
        let native = admission_native(&executable, &program, Some(budget));
        assert_eq!(
            native,
            (vm.0.clone(), vm.1, vm.2.clone()),
            "budget {budget}"
        );
        assert_eq!(vm.1, budget);
        if budget == checked.1 {
            assert!(vm.0.is_ok());
        } else {
            assert!(matches!(
                vm.0,
                Err(Fault {
                    reason: Reason::Budget,
                    ..
                })
            ));
        }
        if budget == 0 {
            assert!(
                vm.2.is_empty(),
                "no Host effect before an unaffordable main"
            );
        } else {
            assert_eq!(
                vm.2,
                ["number", "echo"],
                "short budget reaches echo then faults during reply admission"
            );
        }
    }
}

/// A Host's reply of a script's record packed to a Prelude claim does
/// not fit its opaque `Src`: the VM and the executable Fault at the same
/// span with equal units, as for the bare record; a pack of an integer
/// still fits.
#[test]
fn a_script_record_packed_to_a_prelude_claim_is_no_host_opaque_reply() {
    let source = "type K: Show { n: Integer }\n\
                  impl K: Show { show = self => \"k\" }\n\
                  s: Src = \"x\"\n1";
    let (unit, program) = unit(source);
    let executable = common::executable("packed-launder", &unit, &program);
    let tables = program.tables.borrow();
    let prelude = value::Prelude::new(&tables);
    let named = |label: &str| hir::Type::Meaning {
        index: tables
            .meanings
            .iter()
            .position(|m| {
                m.label == label
                    && (label == "K"
                        || Some(m.namespace) == tables.prelude_namespace)
            })
            .unwrap(),
        arguments: vec![],
    };
    let k = Value::Record(std::rc::Rc::new(value::Record {
        meaning: tables.meanings.iter().position(|m| m.label == "K").unwrap(),
        constructor: 0,
        fields: vec![Value::Int(1)],
    }));
    let packed = |source, payload: &Value| {
        Value::Packed(std::rc::Rc::new(
            value::Packed::from_data(source, named("Show"), payload).unwrap(),
        ))
    };
    for (reply, fits) in [
        (packed(named("Integer"), &Value::Int(1)), true),
        (k.clone(), false),
        (packed(named("K"), &k), false),
    ] {
        let answer = |_: &Request| prelude.ok(reply.clone());
        let vm = host_run_vm(&program, None, answer);
        let native = host_run_native(&executable, None, answer);
        assert_eq!(native.0, vm.0, "{reply:?}");
        assert_eq!(native.3, vm.3, "units: {reply:?}");
        match &vm.0 {
            Ok(value) => {
                assert!(fits, "{reply:?}");
                assert_eq!(*value, Value::Int(1));
            }
            Err(fault) => {
                assert!(!fits, "{reply:?}");
                assert_eq!(
                    fault.reason,
                    Reason::Host(
                        "the reply is not a Result<Src, ParseError>".into()
                    )
                );
            }
        }
    }
}
