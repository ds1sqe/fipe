use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, embed::Outcome, vm::Machine};
use alloc::boxed::Box;

#[test]
fn constructed_receiver_fields_preserve_the_original_callback_requirement() {
    constructed_callback_receiver(true);
}

#[test]
fn constructed_receiver_missing_field_source_stays_pending() {
    constructed_callback_receiver(false);
}

fn constructed_callback_receiver(known: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub echo: Integer -> Integer")
        .unwrap();
    let prefix="type M { callback: Integer -> Integer }\nimpl M { op = number text self => self.callback number }\ninvoke = receiver number text => receiver.op number text\n";
    let source = alloc::format!(
        "{prefix}{}",
        if known {
            "wrapper = _ => invoke (M (n => echo n)) 13 \"word\"\n"
        } else {
            "wrapper = callback => invoke (M callback) 13 \"word\"\n"
        }
    );
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}{}",
        if known {
            "wrapper ()"
        } else {
            "wrapper (n => echo n)"
        }
    )))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let executed = crate::check::program(&unit);
    let mut control = Machine::new(None);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = control.run(&executed)
    else {
        panic!("original field callback")
    };
    assert_eq!(
        control.program().unwrap().tables.borrow().declarations[declaration]
            .label,
        "echo"
    );
    assert!(matches!(arguments.as_slice(), [Value::Int(13)]));
    assert!(matches!(
        control.reply(&executed, crate::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}actual: Integer -> Integer = n => echo n\n(wrapper, actual, 7, \"s\")"),
        &declarations,
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = hir::Type::Meaning {
        index: prelude.integer.unwrap(),
        arguments: Vec::new(),
    };
    let parameter = if known {
        hir::Type::Unit
    } else {
        hir::Type::Function {
            parameter: Box::new(integer.clone()),
            result: Box::new(integer.clone()),
        }
    };
    let expected = hir::Type::Function {
        parameter: Box::new(parameter),
        result: Box::new(integer),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    assert!(program.bodies[wrapper.body].blocks.iter().flat_map(|block|&block.statements).any(|statement|matches!(statement,crate::mir::Statement::Assign(_,crate::mir::Rvalue::Construct {fields,..}) if fields.len()==1)));
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let context = trace
        .contexts
        .iter()
        .position(|context| context.body == wrapper.body)
        .unwrap();
    let (block, statement) = program.bodies[wrapper.body]
        .blocks
        .iter()
        .enumerate()
        .find_map(|(block, value)| {
            value.statements.iter().enumerate().find_map(
                |(statement, value)| {
                    matches!(
                        value,
                        crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Construct { .. }
                        )
                    )
                    .then_some((block, statement))
                },
            )
        })
        .unwrap();
    let ready = trace
        .preflight_source(
            ValueSource::Aggregate {
                kind: AggregateKind::Record,
                context,
                block,
                statement,
            },
            program,
            &references,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert_eq!(ready,known,"a future callback input must not be certified as current field provenance");
    let mut malformed = program.clone();
    let crate::mir::Statement::Assign(
        _,
        crate::mir::Rvalue::Construct { fields, .. },
    ) = &mut malformed.bodies[wrapper.body].blocks[block].statements[statement]
    else {
        unreachable!()
    };
    fields[0] = crate::mir::Operand::Const(usize::MAX);
    assert!(matches!(
        crate::admit::machine::program_references(
            &malformed,
            &shapes,
            &[wrapper.body],
            &Rc::new(RunMeter::new(RunLimits::default()))
        ),
        Err(RunError::InvalidReference { .. })
    ));
    if known {
        assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="echo")),"original callback field reaches its host call");
        let mut missing = program.clone();
        let crate::mir::Statement::Assign(
            _,
            crate::mir::Rvalue::Construct { fields, .. },
        ) = &missing.bodies[wrapper.body].blocks[block].statements[statement]
        else {
            unreachable!()
        };
        let crate::mir::Operand::Local(callback) = fields[0] else {
            panic!("actual emitted callback local")
        };
        let scalar = missing
            .constants
            .iter()
            .position(|value| matches!(value, Value::Int(_)))
            .unwrap();
        let prior=missing.bodies[wrapper.body].blocks[block].statements[..statement].iter_mut().find(|value|matches!(value,crate::mir::Statement::Assign(local,_) if *local==callback)).unwrap();
        *prior = crate::mir::Statement::Assign(
            callback,
            crate::mir::Rvalue::Field(
                crate::mir::Operand::Const(scalar),
                usize::MAX,
            ),
        );
        let missing_references = crate::admit::machine::program_references(
            &missing,
            &shapes,
            &[wrapper.body],
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let mut missing_trace = roots
            .calls(
                &missing,
                &shapes,
                &missing_references,
                &machine,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        let context = missing_trace
            .contexts
            .iter()
            .position(|context| context.body == wrapper.body)
            .unwrap();
        let (found, complete) = missing_trace
            .sources(
                &missing,
                &missing_references,
                OperandUse {
                    default: None,
                    context,
                    block,
                    before: statement,
                    operand: crate::mir::Operand::Local(callback),
                    fields: Vec::new(),
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(found.is_empty()&&!complete,"shared projection owner cannot certify a missing field source as complete-empty");
        assert!(!missing_trace.preflight_source(ValueSource::Aggregate { kind: AggregateKind::Record,context,block,statement},&missing,&missing_references,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap(),"impossible projected field has no source, not a primitive empty proof");
        assert!(trace.calls.iter().any(|call|call.targets.iter().any(|target|trace.contexts[*target].only().arguments.iter().any(|argument|matches!(argument,Some(ArgumentSource::Sources(sources)) if sources.iter().any(|source|matches!(source,ValueSource::Aggregate { kind: AggregateKind::Record,..})))))));
    }
    check_graph_quotas(
        &roots,
        program,
        &shapes,
        &references,
        &machine,
        meter.charges(),
        trace.calls.len(),
    );
    if !known {
        let hir::Type::Function { parameter, .. } = &expected else {
            unreachable!()
        };
        let mut admitted = InputRoots::typed(
            &values[1],
            parameter,
            &program.tables.borrow(),
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        admitted
            .closure_parts(
                program,
                &shapes,
                &prelude,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(!trace
            .preflight_source(
                ValueSource::Aggregate {
                    kind: AggregateKind::Record,
                    context,
                    block,
                    statement
                },
                program,
                &references,
                &Rc::new(RunMeter::new(RunLimits::default()))
            )
            .unwrap());
        trace.contexts[context]
            .only_mut()
            .arguments
            .resize_with(1, || None);
        trace.contexts[context].only_mut().arguments[0] =
            Some(ArgumentSource::Sources(alloc::vec![ValueSource::Value(
                &values[1]
            )]));
        assert!(
            trace
                .preflight_source(
                    ValueSource::Aggregate {
                        kind: AggregateKind::Record,
                        context,
                        block,
                        statement
                    },
                    program,
                    &references,
                    &Rc::new(RunMeter::new(RunLimits::default()))
                )
                .unwrap(),
            "a fresh query observes the newly validated callback source"
        );
    }
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn nonprefix_binding_fields_retain_actual_admit_projection_chains() {
    nonprefix_binding_chain(3, true);
}

#[test]
fn deep_nonprefix_admission_chains_use_the_source_worklist() {
    extern crate std;
    const CHILD: &str = "FIPE_ADMISSION_SOURCE_CHAIN_CHILD";
    if std::env::var_os(CHILD).is_some() {
        std::thread::Builder::new()
            .stack_size(512 * 1024)
            .spawn(|| nonprefix_binding_chain(32, false))
            .unwrap()
            .join()
            .unwrap();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "admit::graph::tests::binding_captures::deep_nonprefix_admission_chains_use_the_source_worklist", "--nocapture", "--test-threads=1"])
        .env(CHILD, "1").stderr(std::process::Stdio::inherit()).output().unwrap();
    let status = output.status;
    assert!(
        status.success(),
        "owned small-stack source-chain child: {status}"
    );
    // A selector that matches nothing runs zero tests and exits 0.
    let stdout = std::string::String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().any(|line| line == "running 1 test")
            && stdout
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed;")),
        "child did not run exactly one test; its stdout:\n{stdout}"
    );
}

fn nonprefix_binding_chain(depth: usize, full_quotas: bool) {
    extern crate std;
    use core::fmt::Write as _;
    std::eprintln!("SOURCE_CHAIN setup depth={depth}");
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub echo: Integer -> Integer")
        .unwrap();
    declarations.module("methods", "pub type Positive: Integer where self > 0\npub type M { pub callback: Bool -> Integer }\nimpl M { op: (enabled: Bool) -> (callback: Positive -> Integer) -> (self: Self) -> Integer }").unwrap();
    let mut source = alloc::string::String::from(
        "use methods\nget = receiver => receiver.op\nwrapper = _ => {\nm0 = methods.M (_ => 0)\n",
    );
    for index in 0..=depth {
        write!(
            source,
            "f{index} = get m{index}\ng{index} = f{index} (n => echo n)\n",
        )
        .unwrap();
        if index < depth {
            writeln!(source, "m{} = methods.M g{index}", index + 1).unwrap();
        }
    }
    write!(source, "True | g{depth}\n}}\n").unwrap();
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}wrapper ()"
    )))
    .unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let executed = crate::check::program(&unit);
    let mut control = Machine::new(None);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = control.run(&executed)
    else {
        panic!("original final operation");
    };
    assert_eq!(
        control.program().unwrap().tables.borrow().declarations[declaration]
            .label,
        "op"
    );
    let [_, Value::Function(callback), Value::Record(receiver)] =
        arguments.as_slice()
    else {
        panic!("original bound callback and receiver");
    };
    assert!(!callback.guards.is_empty());
    let mut receiver = receiver.as_ref();
    let joined = control.program().unwrap();
    for _ in 0..depth {
        let [Value::Function(binding)] = receiver.fields.as_slice() else {
            panic!("original nested binding field");
        };
        let layout = joined.bodies[binding.body].binding.as_ref().unwrap();
        let Value::Function(callee) = &binding.captures[layout.callee_capture]
        else {
            panic!("original private callee capture");
        };
        let [Value::Record(previous)] = callee.filled.as_slice() else {
            panic!("original filled receiver");
        };
        receiver = previous;
    }
    assert!(matches!(
        control.reply(&executed, crate::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));

    std::eprintln!("SOURCE_CHAIN original execution depth={depth}");
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
    let program = machine.program().unwrap();
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    let mut linked = 0;
    for block in &program.bodies[wrapper.body].blocks {
        for (statement, value) in block.statements.iter().enumerate() {
            let crate::mir::Statement::Assign(
                _,
                crate::mir::Rvalue::Closure { body, captures, .. },
            ) = value
            else {
                continue;
            };
            let Some(binding) = &program.bodies[*body].binding else {
                continue;
            };
            let Some((tuple, 0)) = admit_capture_projection(
                block,
                statement,
                captures[binding.callee_capture],
            ) else {
                continue;
            };
            assert!(captures.iter().any(|capture| admit_capture_projection(
                block, statement, *capture
            ) == Some((tuple, 1))));
            linked += 1;
        }
    }
    assert_eq!(
        linked,
        depth + 1,
        "nonprefix wrappers retain Admit Fields0/1 directly in captures"
    );
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let meaning = tables
        .meanings
        .iter()
        .position(|meaning| {
            meaning.label == "M"
                && tables.namespaces[meaning.namespace] == "methods"
        })
        .unwrap();
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Unit),
        result: Box::new(hir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        }),
    };
    let mut roots = InputRoots::collect(
        &values[0],
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    drop(tables);
    roots
        .closure_parts(
            program,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let limits = if full_quotas {
        RunLimits::default()
    } else {
        RunLimits {
            nodes: 8_000_000,
            edges: 32_000_000,
            work: 1_000_000_000,
            ..RunLimits::default()
        }
    };
    std::eprintln!("SOURCE_CHAIN MIR qualified depth={depth} links={linked}");
    let meter = Rc::new(RunMeter::new(limits));
    let trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let context = trace
        .contexts
        .iter()
        .position(|context| context.body == wrapper.body)
        .unwrap();
    let constructors = program.bodies[wrapper.body].blocks.iter().enumerate()
        .flat_map(|(block, value)| value.statements.iter().enumerate()
            .filter_map(move |(statement, value)| matches!(value,
                crate::mir::Statement::Assign(_, crate::mir::Rvalue::Construct {meaning: actual, ..}) if *actual == meaning)
                .then_some((block, statement)))).collect::<Vec<_>>();
    assert_eq!(constructors.len(), depth + 1);
    let (block, statement) = *constructors.last().unwrap();
    std::eprintln!("SOURCE_CHAIN graph ready depth={depth}");
    let source = ValueSource::Aggregate {
        kind: AggregateKind::Record,
        context,
        block,
        statement,
    };
    // Reset only proof owners; source program, values and VM remain shared.
    let snapshot = || {
        let setup = Rc::new(RunMeter::new(limits));
        setup.nodes(5).unwrap();
        let extent = trace.contexts.len()
            + trace.calls.len()
            + trace.views.len()
            + 2 * trace.guard_entries.len()
            + 3 * trace.outputs.len();
        setup.edges(extent).unwrap();
        setup.work(u64::try_from(extent).unwrap()).unwrap();
        for context in &trace.contexts {
            setup.nodes(1).unwrap();
            setup.edges(context.only().arguments.len()).unwrap();
            setup
                .work(u64::try_from(context.only().arguments.len()).unwrap())
                .unwrap();
        }
        setup.nodes(trace.outputs.len()).unwrap();
        for call in &trace.calls {
            setup.nodes(2).unwrap();
            let extent = call.targets.len() + call.results.len();
            setup.edges(extent).unwrap();
            setup.work(u64::try_from(extent).unwrap()).unwrap();
        }
        Trace {
            predecessors: None,
            program: trace.program,
            contexts: trace
                .contexts
                .iter()
                .map(|context| Context {
                    entered_by: context.entered_by,
                    returned_complete: context.returned_complete,
                    outcome_copies: context.outcome_copies.clone(),
                    feasible: Rc::clone(&context.feasible),
                    body: context.body,
                    meanings: Rc::clone(&context.meanings),
                    entries: Entries::new(Entry {
                        origin: context.only().origin,
                        arguments: context
                            .only()
                            .arguments
                            .iter()
                            .map(|source| {
                                source
                                    .as_ref()
                                    .map(|source| source.copied(&setup))
                                    .transpose()
                                    .unwrap()
                            })
                            .collect(),
                    }),
                    makers: context.makers.clone(),
                    site: context.site,
                    idle: context.idle,
                })
                .collect(),
            calls: trace
                .calls
                .iter()
                .map(|call| Call {
                    site: call.site,
                    context: call.context,
                    shape: Rc::clone(&call.shape),
                    targets: call.targets.clone(),
                    results: call.results.clone(),
                    complete: call.complete,
                    released: call.released,
                })
                .collect(),
            guard_entries: trace.guard_entries.clone(),
            outputs: trace.outputs.clone(),
            mapped_outputs: trace.mapped_snapshot(&setup).unwrap(),
            defaults: trace.default_snapshot(&setup).unwrap(),
            views: trace
                .views
                .iter()
                .map(|view| view.copied(&setup).unwrap())
                .collect(),
            shapes: trace.shapes,
            machine: trace.machine,
            prepared: trace.prepared,
            facts: trace.facts.clone(),
            prelude: Rc::clone(&trace.prelude),
            input: trace.input,
            input_complete: trace.input_complete,
            roots: trace.roots.clone(),
            global_entries: trace.global_entries.clone(),
            unmodeled: trace.unmodeled.clone(),
            unadmitted: trace.unadmitted.clone(),
            applied: trace.applied.clone(),
            stored_reads: trace.stored_reads.clone(),
            packed: trace.packed.clone(),
            preflight_values: Vec::new(),
            stored_roots: Vec::new(),
            visiting: trace.visiting,
            block: trace.block,
            joined: trace.joined,
            joining: trace.joining,
        }
    };
    let globals = machine
        .globals()
        .map(|(index, value)| (index, core::ptr::from_ref::<Value>(value)))
        .collect::<Vec<_>>();
    let strong = Rc::strong_count(wrapper);
    let proof = Rc::new(RunMeter::new(limits));
    let mut measured = snapshot();
    std::eprintln!("SOURCE_CHAIN snapshot ready depth={depth}");
    std::eprintln!("SOURCE_CHAIN direct start depth={depth}");
    assert!(measured
        .preflight_source(source, program, &references, &proof)
        .unwrap());
    let used = proof.charges();
    std::eprintln!("SOURCE_CHAIN direct finished depth={depth}");
    drop(measured);
    std::eprintln!("SOURCE_CHAIN measured snapshot dropped depth={depth}");
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    for (bound, zero) in [
        (None, false),
        (Some(RunBound::Nodes), true),
        (Some(RunBound::Edges), true),
        (Some(RunBound::Work), true),
        (Some(RunBound::Nodes), false),
        (Some(RunBound::Edges), false),
        (Some(RunBound::Work), false),
    ] {
        let mut limit = exact;
        match bound {
            Some(RunBound::Nodes) => {
                limit.nodes = if zero { 0 } else { limit.nodes - 1 }
            }
            Some(RunBound::Edges) => {
                limit.edges = if zero { 0 } else { limit.edges - 1 }
            }
            Some(RunBound::Work) => {
                limit.work = if zero { 0 } else { limit.work - 1 }
            }
            _ => (),
        }
        let mut trial = snapshot();
        let result = trial.preflight_source(
            source,
            program,
            &references,
            &Rc::new(RunMeter::new(limit)),
        );
        if let Some(expected) = bound {
            assert!(
                matches!(result, Err(RunError::LimitExceeded {bound, ..}) if bound == expected)
            );
        } else {
            assert!(result.unwrap());
        }
        drop(trial);
        assert_eq!(machine.charged(), fuel);
        assert_eq!(
            machine
                .globals()
                .map(|(index, value)| (
                    index,
                    core::ptr::from_ref::<Value>(value)
                ))
                .collect::<Vec<_>>(),
            globals
        );
        assert_eq!(Rc::strong_count(wrapper), strong);
    }
    std::eprintln!(
        "SOURCE_CHAIN direct traversal+refusal complete depth={depth}"
    );
    if full_quotas {
        check_graph_quotas(
            &roots,
            program,
            &shapes,
            &references,
            &machine,
            meter.charges(),
            trace.calls.len(),
        );
    }
    assert_eq!(machine.charged(), fuel);
}
