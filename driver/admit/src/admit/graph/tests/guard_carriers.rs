use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, vm::Machine};
use alloc::{boxed::Box, vec};

#[test]
fn retained_guard_predicates_reach_their_original_test_body() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host","pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }").unwrap();
    let (machine,values,shapes)=stored_callback_fixture("use host\nget_op = m => m.op\nguarded = get_op (host.M 7)\n(guarded, 7, \"s\")",&declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let scalar = || hir::Type::Meaning {
        index: integer,
        arguments: Vec::new(),
    };
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Function {
            parameter: Box::new(hir::Type::Function {
                parameter: Box::new(scalar()),
                result: Box::new(scalar()),
            }),
            result: Box::new(scalar()),
        }),
        result: Box::new(scalar()),
    };
    let Value::Function(guarded) = &values[0] else {
        panic!("actual guarded method")
    };
    assert!(
        !guarded.guards.is_empty(),
        "original indirect receiver adapter carries actual Guard jobs"
    );
    assert!(program.receiver_contexts[guarded.body]
        .as_ref()
        .is_some_and(|context| context.input_contract.is_some()));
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
    let bodies = roots
        .callables
        .iter()
        .map(|root| {
            let Value::Function(closure) = root.value else {
                unreachable!()
            };
            closure.body
        })
        .collect::<Vec<_>>();
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &bodies,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    for guard in &guarded.guards {
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let mut count = 0;
        crate::admit::machine::guard_test_contexts(
            program,
            &shapes,
            guard,
            crate::admit::machine::TestReach::References,
            &meter,
            |body, meanings, _direct| {
                assert!(program
                    .tests
                    .iter()
                    .flatten()
                    .any(|test| *test == body));
                assert_eq!(
                    meanings.0.len(),
                    program.bodies[body].hidden.len()
                        + shapes[body].as_ref().unwrap().parameters.len()
                );
                count += 1;
                Ok(())
            },
        )
        .unwrap();
        assert!(count > 0);
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        crate::admit::machine::guard_test_contexts(
            program,
            &shapes,
            guard,
            crate::admit::machine::TestReach::References,
            &Rc::new(RunMeter::new(exact)),
            |_, _, _| Ok(()),
        )
        .unwrap();
        for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => limits.nodes -= 1,
                RunBound::Edges => limits.edges -= 1,
                RunBound::Work => limits.work -= 1,
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(crate::admit::machine::guard_test_contexts(program,&shapes,guard,crate::admit::machine::TestReach::References,&Rc::new(RunMeter::new(limits)),|_,_,_|Ok(())),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
    }
    let fuel = machine.charged();
    let trace = roots
        .calls(
            program,
            &shapes,
            &references,
            &machine,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let predicate=trace.calls.iter().find(|call|program.tests.iter().flatten().any(|body|*body==call.site.0)&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Native(index),..} if program.tables.borrow().declarations[index].label=="cmp")).expect("retained actual guard reaches its original pure Test body and native comparison");
    assert!(
        matches!(predicate.shape.parameters(),[hir::Type::Meaning {index:a,..},hir::Type::Meaning {index:b,..}] if *a==integer&&*b==integer)
    );
    assert!(
        matches!(predicate.shape.result(),hir::Type::Meaning {index,..} if Some(*index)==prelude.ordering)
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn higher_order_guard_tests_keep_the_actual_supplied_carrier_as_self() {
    higher_order_guard_carrier(false);
}

#[test]
fn entry_created_guards_validate_terminal_tests_before_attachment() {
    higher_order_guard_carrier(true);
}

fn higher_order_guard_carrier(terminal_mapping: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub positive: Integer -> Bool")
        .unwrap();
    let source="type Box { callback: Integer -> Bool }\ntype CheckedBox: Box where self.callback 7\nf: CheckedBox -> U8 = box => 7\nid = x => x\nh2 = g x => g x\nk = box => h2 (id f) box\nwrapper = _ => k (Box (n => positive n))\n";
    let source = if terminal_mapping {
        source
            .replace("h2 = g x => g x", "h2: (a -> U8) -> a -> U8 = g x => g x")
    } else {
        source.into()
    };
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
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
    control.begin(&executed);
    let mut calls = 0;
    let mut carrier_seen = false;
    let mut guarded_seen = false;
    let mut done = false;
    for _ in 0..10_000 {
        let stop = control.next_stop();
        if let Some(joined) = control.program() {
            for frame in control.frames() {
                if let crate::vm::Frame::Body(frame) = frame {
                    carrier_seen |= joined
                        .tests
                        .iter()
                        .flatten()
                        .any(|body| *body == frame.body)
                        && matches!(frame.locals.get(1),Some(Value::Record(record)) if matches!(record.fields.as_slice(),[Value::Function(_)]));
                    guarded_seen|=frame.locals.iter().any(|value|matches!(value,Value::Function(closure) if !closure.guards.is_empty()));
                }
            }
        }
        match stop {
            crate::vm::Stop::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                let joined = control.program().unwrap();
                assert_eq!(
                    joined.tables.borrow().declarations[declaration].label,
                    "positive"
                );
                assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
                calls += 1;
                let reply = Prelude::new(&joined.tables.borrow()).bool(true);
                control.answer(crate::embed::Reply::Value(Ok(reply)));
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(Value::Int(7))));
                done = true;
                break;
            }
            crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
            crate::vm::Stop::Request(_) => {
                panic!("only original positive requests are allowed")
            }
        }
    }
    assert!(done, "finite original stepped qualifier");
    assert_eq!(calls, 1);
    assert!(carrier_seen, "original Test receives actual Box");
    assert!(
        guarded_seen,
        "original Function Enter guards an actual supplied callable"
    );
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let k = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "k")
        .unwrap();
    let k = program.definitions[k].unwrap();
    assert!(program.bodies[k].blocks.iter().flat_map(|block|&block.statements).any(|statement|matches!(statement,crate::mir::Statement::Enter {entry,..} if matches!(tables.entries[*entry].predicate,hir::Predicate::Function {..}))),"original reachable k body performs Function Enter");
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
    let bodies = roots
        .callables
        .iter()
        .map(|root| {
            let Value::Function(closure) = root.value else {
                unreachable!()
            };
            closure.body
        })
        .collect::<Vec<_>>();
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &bodies,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let mut trace = roots
        .calls(
            program,
            &shapes,
            &references,
            &machine,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let test = trace
        .contexts
        .iter()
        .position(|context| {
            program
                .tests
                .iter()
                .flatten()
                .any(|body| *body == context.body)
                && context
                    .only()
                    .arguments
                    .first()
                    .is_some_and(Option::is_some)
        })
        .expect(
            "actual higher-order Test context retains its supplied self source",
        );
    let (sources, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context: test,
                block: 0,
                before: 0,
                operand: crate::mir::Operand::Local(1),
                fields: vec![0],
            },
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(
        complete && !sources.is_empty(),
        "actual Test self field reaches its original callback source"
    );
    assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="positive")),"higher-order Test reaches actual carrier callback");
    // Entry propagation is checked separately from source collection: the
    // factory's retained root has not been invoked by graph construction.
    assert!(trace
        .contexts
        .iter()
        .all(|context| context.entered_by.is_none()));
    let Value::Function(root) = roots.callables[0].value else {
        unreachable!()
    };
    let root = trace
        .contexts
        .iter()
        .position(|context| context.body == root.body)
        .unwrap();
    let activation = Rc::new(RunMeter::new(RunLimits::default()));
    trace.enter(root, EnteredBy::Run, &activation).unwrap();
    loop {
        let mut progress = trace.enter_guard_targets(&activation).unwrap();
        for call in 0..trace.calls.len() {
            progress |= trace.enter_call_targets(call, &activation).unwrap();
        }
        if !progress {
            break;
        }
    }
    assert!(
        matches!(
            trace.contexts[test].entered_by,
            Some(EnteredBy::Predicate(_))
        ),
        "the original guard job, rather than mere retention, enters Test self"
    );
    assert!(trace.calls.iter().any(|call| trace.contexts[call.context].entered_by.is_some()
        && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                if program.tables.borrow().declarations[index].label == "positive")),
        "guard entry reaches the actual supplied callback's Host obligation");
    if terminal_mapping {
        let tables = program.tables.borrow();
        let proof = Rc::new(RunMeter::new(RunLimits::default()));
        let mut dormant = None;
        for (index, view) in trace.views.iter().enumerate() {
            for guard in &view.guards {
                let GuardRoot::Entry { context, entry } = guard.root else {
                    continue;
                };
                assert!(program.bodies[trace.contexts[context].body].blocks.iter()
                    .flat_map(|block| &block.statements).any(|statement|
                        matches!(statement, crate::mir::Statement::Enter {entry: original, ..}
                            if *original == entry)));
                let mut terminal = &tables.entries[entry].predicate;
                let mut functions = 0;
                while let hir::Predicate::Function { result, .. } = terminal {
                    terminal = result;
                    functions += 1;
                }
                if functions == 0 {
                    continue;
                }
                let witnesses =
                    trace.guard_witnesses(guard.root, program, &proof).unwrap();
                let mut terminal_tests = Vec::new();
                crate::admit::machine::test_contexts(
                    program,
                    &shapes,
                    (entry, terminal, &witnesses),
                    crate::admit::machine::TestReach::References,
                    &proof,
                    |body, _, _| {
                        terminal_tests.push(body);
                        Ok(())
                    },
                )
                .unwrap();
                let mut parameters = Vec::new();
                for job in &view.guards {
                    if job.root != guard.root {
                        continue;
                    }
                    let predicate = Trace::guard_predicate(
                        job.root, &job.path, &tables, &proof,
                    )
                    .unwrap();
                    crate::admit::machine::test_contexts(
                        program,
                        &shapes,
                        (entry, predicate, &witnesses),
                        crate::admit::machine::TestReach::References,
                        &proof,
                        |body, _, _| {
                            parameters.push(body);
                            Ok(())
                        },
                    )
                    .unwrap();
                }
                if let Some(body) = terminal_tests
                    .into_iter()
                    .find(|body| !parameters.contains(body))
                {
                    let test = program
                        .tests
                        .iter()
                        .position(|candidate| *candidate == Some(body))
                        .unwrap();
                    dormant = Some((index, guard.root, test));
                    break;
                }
            }
            if dormant.is_some() {
                break;
            }
        }
        let (index, root, dormant) = dormant.expect(
            "actual Function Enter retains a terminal result Test outside parameter jobs",
        );
        drop(tables);
        let contexts = trace.contexts.len();
        let mut attached = trace.views[index].copied(&proof).unwrap();
        attached.guards.clear();
        trace
            .append_guards(&mut attached, root, &[], program, &proof)
            .unwrap();
        assert_eq!(trace.contexts.len(), contexts,
            "attaching Entry guards validates terminal references without running a Test");
        assert!(!attached.guards.is_empty());
        let mut malformed = program.clone();
        malformed.tests[dormant] = None;
        let mut rejected = trace.views[index].copied(&proof).unwrap();
        rejected.guards.clear();
        assert!(matches!(trace.append_guards(&mut rejected, root, &[], &malformed,
            &Rc::new(RunMeter::new(RunLimits::default()))),
            Err(RunError::InvalidInputReference {..})),
            "dormant emitted Entry terminal mapping is checked before guard attachment");
        assert!(rejected.guards.is_empty());
    }
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn direct_guard_tests_keep_the_actual_filled_carrier_as_self() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub positive: Integer -> Bool")
        .unwrap();
    let (machine,values,shapes)=stored_callback_fixture("type Box { callback: Integer -> Bool }\ntype CheckedBox: Box where self.callback 7\nkeep: CheckedBox -> Integer -> Integer = box n => n\napply = consumer argument => consumer argument\ngo = argument => apply keep argument\n(go (Box (x => positive x)), 7, \"s\")",&declarations);
    let Value::Function(guarded) = &values[0] else {
        panic!("ordinary retained partial")
    };
    assert_eq!(guarded.filled.len(), 1);
    assert!(
        matches!(&guarded.filled[0],Value::Record(record) if matches!(record.fields.as_slice(),[Value::Function(_)]))
    );
    assert!(!guarded.guards.is_empty());
    let mut direct = false;
    for guard in &guarded.guards {
        let mut pending = vec![&guard.predicate];
        while let Some(predicate) = pending.pop() {
            match predicate {
                hir::Predicate::Test { .. } => direct = true,
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    pending.extend(parts);
                }
                hir::Predicate::Not(inner) => pending.push(inner),
                _ => (),
            }
        }
    }
    assert!(direct,"the predicate tests the filled carrier value, not only a future Function template");
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        }),
        result: Box::new(hir::Type::Meaning {
            index: integer,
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
    let bodies = roots
        .callables
        .iter()
        .map(|root| {
            let Value::Function(closure) = root.value else {
                unreachable!()
            };
            closure.body
        })
        .collect::<Vec<_>>();
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &bodies,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let fuel = machine.charged();
    let trace = roots
        .calls(
            program,
            &shapes,
            &references,
            &machine,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let called=trace.calls.iter().find(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="positive")).expect("original pure Test reaches the callback in its actual filled carrier");
    assert!(
        matches!(called.shape.parameters(),[hir::Type::Meaning {index,..}] if *index==integer)
    );
    assert!(
        matches!(called.shape.result(),hir::Type::Meaning {index,..} if Some(*index)==prelude.bool)
    );
    assert_eq!(machine.charged(), fuel);
}
