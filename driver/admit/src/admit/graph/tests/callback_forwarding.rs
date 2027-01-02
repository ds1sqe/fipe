use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, embed::Outcome, vm::Machine};
use alloc::{boxed::Box, vec};

#[test]
fn callback_result_growth_preserves_both_early_and_later_invocation_sources() {
    callback_result_growth(false);
}

#[test]
fn stored_preflight_memo_keeps_later_callable_collection_sources() {
    callback_result_growth(true);
}

fn callback_result_growth(stored_collection: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub echo: Integer -> Integer\npub other: Integer -> Integer")
        .unwrap();
    let source="initial: Integer -> Integer = n => echo n\nprovide_other = _ => { callback: Integer -> Integer = n => other n\ncallback }\nchoose = flag => if flag { initial } else { provide_other () }\nrelay = callback => callback\ninvoke = callback => callback 7\nwrapper = flag => invoke (relay (flag | choose))\n";
    let collection_source = alloc::format!("{source}choices = [relay]\nwrapper = flag => invoke (choices.fold (flag | choose) (acc pick => pick acc))\n");
    let source = if stored_collection {
        collection_source.as_str()
    } else {
        source
    };
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}wrapper"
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
    for (flag, label) in [(true, "echo"), (false, "other")] {
        let mut control = Machine::new(None);
        let outcome = control
            .run_with_input(
                &executed,
                Prelude::new(&executed.tables.borrow()).bool(flag),
            )
            .unwrap();
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original chosen callback")
        };
        assert_eq!(
            control.program().unwrap().tables.borrow().declarations
                [declaration]
                .label,
            label
        );
        assert!(matches!(arguments.as_slice(), [Value::Int(7)]));
        assert!(matches!(
            control.reply(
                &executed,
                crate::embed::Reply::Value(Ok(Value::Int(7)))
            ),
            Outcome::Done(Ok(Value::Int(7)))
        ));
    }
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let body = |name| {
        tables
            .definitions
            .iter()
            .position(|definition| definition.label == name)
            .and_then(|index| program.definitions[index])
            .unwrap()
    };
    let choose = body("choose");
    let later = body("provide_other");
    let invoke = body("invoke");
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: prelude.bool.unwrap(),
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
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[wrapper.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    roots.callables.truncate(1);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    if stored_collection {
        assert!(trace.stored_roots.iter().any(|entry| matches!(entry.value, Value::Seq(parts) if parts.iter().any(|part| matches!(part, Value::Function(_))))), "the authentic stored callable collection was memoized");
    }
    let charged = meter.charges();
    let early=trace.calls.iter().position(|call|call.site.0==wrapper.body&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(body),..} if body==invoke)).unwrap();
    let late=trace.calls.iter().position(|call|call.site.0==choose&&matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(body),..} if body==later)).unwrap();
    assert!(early<late,"invoke source is queried before the later branch has any completed call fact");
    let context = trace
        .contexts
        .iter()
        .position(|context| context.body == choose)
        .unwrap();
    let (sources, complete) = trace
        .return_sources(
            program,
            &references,
            context,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(
        complete && sources.len() == 2,
        "later result must not freeze the earlier known callback subset"
    );
    assert!(trace.contexts.iter().any(|context|context.body==invoke&&matches!(context.only().arguments.first(),Some(Some(ArgumentSource::Sources(sources))) if sources.len()==2)),"a later canonical invoke context retains both callbacks");
    for label in ["echo", "other"] {
        assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label==label)));
    }
    check_graph_quotas(
        &roots,
        program,
        &shapes,
        &references,
        &machine,
        charged,
        trace.calls.len(),
    );
}

#[test]
fn projected_primitive_parameters_do_not_certify_missing_opaque_or_callable_sources(
) {
    let (machine,values,shapes)=stored_callback_fixture("probe: Integer -> a -> Vec<a> -> (Integer -> Integer) -> Integer = scalar opaque container callback => scalar\n(probe, 7, \"s\")",&crate::decl::Declarations::new());
    let Value::Function(probe) = &values[0] else {
        unreachable!()
    };
    let program = machine.program().unwrap();
    assert_eq!(program.bodies[probe.body].arity, 4);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let meanings = crate::admit::machine::closure_context(
        program, &shapes, probe, None, &meter,
    )
    .unwrap();
    let references = crate::admit::machine::program_references(
        program,
        &shapes,
        &[probe.body],
        &meter,
    )
    .unwrap();
    let mut trace = Trace {
        predecessors: None,
        program,
        contexts: vec![Context {
            entered_by: None,
            returned_complete: false,
            outcome_copies: core::cell::RefCell::default(),
            feasible: Rc::new(
                Feasible::build(
                    program,
                    &shapes,
                    &meanings.0,
                    probe.body,
                    None,
                    &meter,
                )
                .unwrap(),
            ),
            body: probe.body,
            meanings: Rc::new(meanings),
            entries: Entries::new(Entry {
                origin: None,
                arguments: Vec::new(),
            }),
            makers: Vec::new(),
            site: None,
            idle: false,
        }],
        calls: Vec::new(),
        views: Vec::new(),
        guard_entries: Vec::new(),
        outputs: Vec::new(),
        mapped_outputs: Vec::new(),
        defaults: Vec::new(),
        shapes: &shapes,
        machine: Some(&machine),
        prepared: None,
        facts: None,
        prelude: crate::admit::machine::checked_prelude(
            &program.tables.borrow(),
            &meter,
        )
        .unwrap(),
        input: None,
        input_complete: true,
        roots: Vec::new(),
        global_entries: Vec::new(),
        unmodeled: Vec::new(),
        unadmitted: Vec::new(),
        applied: Vec::new(),
        stored_reads: Vec::new(),
        packed: Vec::new(),
        preflight_values: Vec::new(),
        stored_roots: Vec::new(),
        visiting: None,
        block: None,
        joined: 0,
        joining: true,
    };
    for empty in [false, true] {
        trace.contexts[0].only_mut().arguments.clear();
        if empty {
            for _ in 0..4 {
                trace.contexts[0]
                    .only_mut()
                    .arguments
                    .push(Some(ArgumentSource::Sources(Vec::new())));
            }
        }
        for (local, expected) in [(1, true), (2, false), (3, false), (4, false)]
        {
            let (sources, complete) = trace
                .sources(
                    program,
                    &references,
                    OperandUse {
                        default: None,
                        context: 0,
                        block: 0,
                        before: 0,
                        operand: crate::mir::Operand::Local(local),
                        fields: Vec::new(),
                    },
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
            assert!(sources.is_empty());
            assert_eq!(complete,expected,"missing source is proven callback-free only for original projected Integer; local={local} empty={empty}");
        }
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse {
                    default: None,
                    context: 0,
                    block: 0,
                    before: 0,
                    operand: crate::mir::Operand::Local(1),
                    fields: vec![0],
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(
            sources.is_empty() && !complete,
            "whole scalar proof cannot certify a nonexistent field"
        );
    }
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn recursive_forwarding_canonicalizes_callback_sources_without_merging_distinct_callbacks(
) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub echo: Integer -> Integer\npub other: Integer -> Integer")
        .unwrap();
    let (machine,values,shapes)=stored_callback_fixture("forward = callback n => if n == 0 { callback n } else { forward callback (n - 1) }\na: Integer -> Integer = x => echo x\nb: Integer -> Integer = x => other x\n(forward a, forward b, 7, \"s\")",&declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let function = || hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        }),
        result: Box::new(hir::Type::Meaning {
            index: integer,
            arguments: Vec::new(),
        }),
    };
    let input =
        Value::Tuple(Rc::new(vec![values[0].clone(), values[1].clone()]));
    let expected = hir::Type::Tuple(vec![function(), function()]);
    let mut roots = InputRoots::collect(
        &input,
        &expected,
        &tables,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let definition = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "forward")
        .unwrap();
    let body = program.definitions[definition].unwrap();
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
    roots.callables.truncate(2);
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits {
        nodes: 10_000,
        edges: 40_000,
        members: 1000,
        work: 200_000,
    }));
    let trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    assert_eq!(
        trace
            .contexts
            .iter()
            .filter(|context| context.body == body)
            .count(),
        2,
        "one stable recursive context per distinct actual callback"
    );
    let labels = trace
        .calls
        .iter()
        .filter_map(|call| {
            if let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Host(index),
                ..
            } = program.bodies[call.site.0].blocks[call.site.1].terminator
            {
                Some(program.tables.borrow().declarations[index].label.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert!(
        labels.iter().any(|label| label == "echo")
            && labels.iter().any(|label| label == "other")
    );
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    roots
        .calls(
            program,
            &shapes,
            &references,
            &machine,
            &Rc::new(RunMeter::new(exact)),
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
            matches!(roots.calls(program,&shapes,&references,&machine,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
        );
    }
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn mixed_borrowed_and_constructed_containers_keep_both_callback_routes() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub echo: Integer -> Integer\npub other: Integer -> Integer")
        .unwrap();
    let (machine,values,shapes)=stored_callback_fixture("forward = container flag => { value = if flag { container } else { Just (x => other x) }\napply_value = v => v | { Just f => f 7, Nothing => 0 }\napply_value value }\n(forward (Just (x => echo x)), 7, \"s\")",&declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: prelude.bool.unwrap(),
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
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    assert!(trace.contexts.iter().any(|context|context.only().arguments.iter().any(|argument|matches!(argument,Some(ArgumentSource::Sources(sources)) if sources.iter().any(|source|matches!(source,ValueSource::Aggregate { kind: AggregateKind::Record,..}))&&sources.iter().any(|source|matches!(source,ValueSource::Value(Value::Record(_))))))),"canonical container sources retain both the original borrowed value and created branch");
    let labels = trace
        .calls
        .iter()
        .filter_map(|call| {
            if let crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Host(index),
                ..
            } = program.bodies[call.site.0].blocks[call.site.1].terminator
            {
                Some(program.tables.borrow().declarations[index].label.clone())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    assert!(
        labels.iter().any(|label| label == "echo")
            && labels.iter().any(|label| label == "other")
    );
    check_graph_quotas(
        &roots,
        program,
        &shapes,
        &references,
        &machine,
        meter.charges(),
        trace.calls.len(),
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn all_neutral_branched_callees_forward_the_original_function_argument() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .commands("pub echo: Integer -> Integer")
        .unwrap();
    let (machine,values,shapes)=stored_callback_fixture("choose = left right argument flag => { selected = if flag { left } else { right }\nselected argument }\n(choose (f => f 7) (f => f 8) (x => echo x), 7, \"s\")",&declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: prelude.bool.unwrap(),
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
    let definition = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "choose")
        .unwrap();
    let body = program.definitions[definition].unwrap();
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
    let context = trace
        .contexts
        .iter()
        .position(|context| context.body == body)
        .unwrap();
    let Some(ArgumentSource::Sources(argument)) = trace.contexts[context]
        .only()
        .arguments
        .get(2)
        .and_then(Option::as_ref)
    else {
        panic!("original actual callback argument")
    };
    let [ValueSource::Value(argument)] = argument.as_slice() else {
        panic!("one actual callback")
    };
    let argument = *argument;
    let (block, statement, tuple) = program.bodies[body]
        .blocks
        .iter()
        .enumerate()
        .find_map(|(block, current)| {
            current.statements.iter().enumerate().find_map(
                |(statement, operation)| {
                    if let crate::mir::Statement::Assign(
                        tuple,
                        crate::mir::Rvalue::Admit { .. },
                    ) = operation
                    {
                        Some((block, statement, *tuple))
                    } else {
                        None
                    }
                },
            )
        })
        .unwrap();
    let query = || OperandUse {
        default: None,
        context,
        block,
        before: statement + 1,
        operand: crate::mir::Operand::Local(tuple),
        fields: vec![1],
    };
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let (sources, complete) = trace
        .sources(program, &references, query(), &meter)
        .unwrap();
    assert!(complete);
    assert!(
        matches!(sources.as_slice(),[ValueSource::Value(value)] if core::ptr::eq(*value,argument))
    );
    assert!(
        trace.calls.iter().any(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {
                callee: crate::mir::Callee::Host(_),
                ..
            }
        )),
        "forwarded callback reaches its real Host call"
    );
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    assert!(
        trace
            .sources(
                program,
                &references,
                query(),
                &Rc::new(RunMeter::new(exact))
            )
            .unwrap()
            .1
    );
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let mut limits = exact;
        match bound {
            RunBound::Nodes => limits.nodes -= 1,
            RunBound::Edges => limits.edges -= 1,
            RunBound::Work => limits.work -= 1,
            RunBound::Members => unreachable!(),
        }
        assert!(
            matches!(trace.sources(program,&references,query(),&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
        );
    }
    assert_eq!(machine.charged(), fuel);
}
