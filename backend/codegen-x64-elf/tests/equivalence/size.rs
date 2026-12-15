//! Shared graph size preflight, bounded child execution and occurrence pricing.

use super::*;

fn shared_size_source(depth: usize) -> String {
    use core::fmt::Write as _;
    assert!(matches!(depth, 0 | 2 | 12 | 14));
    let mut source = String::from("use sys\ntype Tree: Eq & Show { Leaf(value: Integer), Branch(children: Vec<Tree>) }\nimpl Tree: Show { show = self => \"tree\" }\nrender = tree => show tree\nt0 = Leaf (sys.lookup ())\n");
    for level in 1..=depth {
        writeln!(source, "t{level} = Branch [t{}, t{}]", level - 1, level - 1)
            .unwrap();
    }
    write!(source, "render t{depth}").unwrap();
    source
}

fn assert_shared_size_dag(
    value: &Value,
    tables: &hir::Tables,
    depth: usize,
) -> (usize, usize) {
    let mut value = value;
    let mut records = std::collections::HashSet::new();
    let mut sequences = std::collections::HashSet::new();
    for _ in 0..depth {
        let Value::Record(record) = value else {
            panic!("real Tree Branch")
        };
        assert_eq!(tables.meanings[record.meaning].label, "Tree");
        assert_eq!(record.constructor, 1);
        assert!(
            records.insert(std::rc::Rc::as_ptr(record)),
            "distinct physical layer"
        );
        let [Value::Seq(children)] = record.fields.as_slice() else {
            panic!("Branch children")
        };
        assert!(sequences.insert(std::rc::Rc::as_ptr(children)));
        let [Value::Record(left), Value::Record(right)] = children.as_slice()
        else {
            panic!("two Tree children")
        };
        assert!(
            std::rc::Rc::ptr_eq(left, right),
            "actual script-created shared DAG at each layer"
        );
        value = &children[0];
    }
    let Value::Record(leaf) = value else {
        panic!("Leaf")
    };
    assert_eq!(leaf.constructor, 0);
    assert_eq!(leaf.fields, vec![Value::Int(7)]);
    assert!(records.insert(std::rc::Rc::as_ptr(leaf)));
    assert_eq!(records.len(), depth + 1);
    assert_eq!(sequences.len(), depth);
    (records.len(), sequences.len())
}

/// Observe the actual native Show argument without unfolding its shared children.
fn shared_size_setup(program: &Program, depth: usize) -> u64 {
    let mut machine = Machine::new(None);
    machine.begin(program);
    let mut seed_calls = 0;
    for _ in 0..10_000 {
        match machine.next_stop() {
            vm::Stop::Request(request) => {
                let Request::Call { declaration, .. } = &request else {
                    panic!("scalar seed call")
                };
                let joined = machine.program().expect("joined source");
                let tables = joined.tables.borrow();
                assert_eq!(
                    tables.namespaces
                        [tables.declarations[*declaration].namespace],
                    "sys"
                );
                assert_eq!(tables.declarations[*declaration].label, "lookup");
                let mut host = replies::Host::default();
                let value = host.answer(&tables, &request).unwrap();
                assert_eq!(value, Value::Int(7));
                seed_calls += 1;
                drop(tables);
                machine.answer(Reply::Value(Ok(value)));
            }
            vm::Stop::Before(_) => {
                let Some(vm::Frame::Body(frame)) = machine.frames().last()
                else {
                    continue;
                };
                let joined = machine.program().expect("joined body identity");
                let body = &joined.bodies[frame.body];
                let block = &body.blocks[frame.block];
                if frame.statement != block.statements.len() {
                    continue;
                }
                let mir::Terminator::Call {
                    callee: mir::Callee::Native(op),
                    args,
                    ..
                } = &block.terminator
                else {
                    continue;
                };
                let tables = joined.tables.borrow();
                let declaration = &tables.declarations[*op];
                if declaration.label != "show"
                    || tables.namespaces[declaration.namespace] != "prelude"
                {
                    continue;
                }
                let [mir::Operand::Local(local)] = args.as_slice() else {
                    panic!("actual native Show has a local argument")
                };
                let (record_count, sequence_count) = assert_shared_size_dag(
                    &frame.locals[*local],
                    &tables,
                    depth,
                );
                assert_eq!(seed_calls, 1);
                let charged = machine.charged();
                let predicted = 4_u64 * (1_u64 << depth) - 3;
                eprintln!("SIZE_REACHABLE depth={depth} physical_records={record_count} physical_sequences={sequence_count} predicted_descendant_occurrences={predicted} setup_charged={charged}");
                drop(tables);
                assert!(
                    machine.abandon(),
                    "active paused observer is abandoned"
                );
                return charged;
            }
            vm::Stop::After(_, _) => {}
            stop @ vm::Stop::Done(_) => {
                panic!("before actual Show: {stop:?}")
            }
        }
    }
    panic!("bounded observer never reached native Show")
}

fn shared_size_case(test_name: &str, depth: usize) {
    let source = shared_size_source(depth);
    let (unit, program) = Unit::new(
        &source,
        vec![("sys".into(), "pub lookup: () -> Integer".into())],
        vec![],
    )
    .expect("public recursive Tree with its written Show is admitted");
    if std::env::var("FIPE_SIZE_PROBE_CHILD").as_deref() != Ok(test_name) {
        // Build outside the execution deadline; the worker does not compile native code.
        // It and the native startup each check the program again, seconds in a debug build.
        let executable = common::executable(
            &format!("size-preflight-{depth}"),
            &unit,
            &program,
        );
        let output = Command::new("timeout")
            .arg("60")
            .arg(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture", "--test-threads=1"])
            .env("FIPE_SIZE_PROBE_CHILD", test_name)
            .env("FIPE_SIZE_PROBE_EXECUTABLE", executable)
            .stderr(std::process::Stdio::inherit())
            .output()
            .unwrap();
        let status = output.status;
        assert!(status.success(), "bounded execution worker exited {status}");
        // A selector that matches nothing runs zero tests and exits 0.
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.lines().any(|line| line == "running 1 test")
                && stdout
                    .lines()
                    .any(|line| line.starts_with("test result: ok. 1 passed;")),
            "child did not run exactly one test; its stdout:\n{stdout}"
        );
        return;
    }
    let start = std::time::Instant::now();
    let setup = shared_size_setup(&program, depth);
    let budget = setup.checked_add(4).unwrap();
    let sources = trace::Sources(
        unit.sources
            .iter()
            .chain(&unit.files)
            .map(|(name, text)| (name.as_str(), text.as_str()))
            .collect(),
    );
    let (mut vm, charged) = on_vm(&program, Some(budget), &sources);
    let fault = vm
        .result
        .as_ref()
        .expect_err("finite budget refuses at Show");
    assert_eq!(fault.reason, Reason::Budget);
    assert_eq!(&source[fault.span.start..fault.span.end], "show tree");
    assert_eq!(program.tables.borrow().namespaces[fault.namespace], "main");
    assert_eq!(charged, budget);
    assert_eq!(vm.trace.len(), 1, "only scalar seed crosses Host admission");
    vm.result = carried(vm.result);
    let executable = std::env::var_os("FIPE_SIZE_PROBE_EXECUTABLE").unwrap();
    let (observed, units, code) =
        native(Path::new(&executable), &program, Some(budget), &sources);
    assert_eq!(
        observed, vm,
        "same located terminal, trace, replies and lines"
    );
    assert_eq!(units, charged);
    assert_eq!(code, 1);
    eprintln!("SIZE_BOUNDED depth={depth} budget={budget} elapsed={:?}; occurrence count is source-derived, not an instrumented loop counter", start.elapsed());
}

#[test]
fn shared_dag_size_preflight_depth12_has_finite_budget_terminal() {
    shared_size_case(
        "size::shared_dag_size_preflight_depth12_has_finite_budget_terminal",
        12,
    );
}

#[test]
fn shared_dag_size_preflight_depth14_has_finite_budget_terminal() {
    shared_size_case(
        "size::shared_dag_size_preflight_depth14_has_finite_budget_terminal",
        14,
    );
}

#[test]
fn affordable_shared_dag_preserves_logical_occurrence_price() {
    let mut tail_price = None;
    for (depth, logical) in [(0, 1_u64), (2, 13_u64)] {
        let source = shared_size_source(depth);
        let (unit, program) = Unit::new(
            &source,
            vec![("sys".into(), "pub lookup: () -> Integer".into())],
            vec![],
        )
        .unwrap();
        let setup = shared_size_setup(&program, depth);
        let (observed, charged, code) = equal_prepared(
            &format!("affordable-shared-{depth}"),
            &source,
            &unit,
            &program,
        );
        assert_eq!(observed.result, Ok(Value::text("tree")));
        assert_eq!(code, 0);
        let rest = charged
            .checked_sub(setup + logical)
            .expect("logical descendant price is paid");
        if let Some(expected) = tail_price {
            assert_eq!(rest, expected, "same written Show and return path after the original logical price");
        }
        tail_price = Some(rest);
    }
}
