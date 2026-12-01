use super::super::*;
use crate::{
    admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};

#[test]
fn active_map_output_retains_the_actual_mapper_returned_callback() {
    active_map_output(false, false);
}

#[test]
fn active_map_keeps_distinct_nonprimitive_elements_and_callback_captures() {
    active_map_output(true, false);
}

#[test]
fn active_map_chain_preserves_each_prior_element_and_latest_container_owner() {
    active_map_output(true, true);
}

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn active_map_output(distinct: bool, chain: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub echo: Integer -> Integer\npub other: Integer -> Integer",
        )
        .unwrap();
    let mut source = crate::admission::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let text = if chain {
        "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\nmapper: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\nintermediate: [() -> Integer; 2] = [left, right] | map mapper\nmapper2: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\nmapped: [() -> Integer; 2] = intermediate | map mapper2\n(mapped, (mapped | { [a, b] => (a (), b ()), _ => (0, 0) }))"
    } else if distinct {
        "use host\nleft: () -> Integer = _ => host.echo 7\nright: () -> Integer = _ => host.other 9\nmapper: (() -> Integer) -> (() -> Integer) = callback => (_ => callback ())\nmapped: [() -> Integer; 2] = [left, right] | map mapper\n(mapped, (mapped | { [a, b] => (a (), b ()), _ => (0, 0) }))"
    } else {
        "use host\nmapper: Integer -> (() -> Integer) = value => (_ => host.echo value)\nmapped: [() -> Integer; 1] = [7] | map mapper\n(mapped, (mapped | { [callback] => callback (), _ => 0 }))"
    };
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let definition = |name: &str| {
        code.0
            .program
            .tables
            .borrow()
            .definitions
            .iter()
            .position(|definition| definition.label == name)
            .unwrap()
    };
    let mapper = definition(if chain { "mapper2" } else { "mapper" });
    let mapped_definition = definition("mapped");
    let mut control = Machine::new(None);
    let outcome = control.run(&code.0.program);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("original downstream mapped callback: {outcome:?}");
    };
    assert_eq!(
        code.0.program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    assert_eq!(arguments, [Value::Int(7)]);
    let mut outcome = control.reply(
        &code.0.program,
        crate::embed::Reply::Value(Ok(Value::Int(7))),
    );
    if distinct {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original second element callback: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            "other"
        );
        assert_eq!(arguments, [Value::Int(9)]);
        outcome = control.reply(
            &code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(9))),
        );
    }
    let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
        panic!("original callback completion");
    };
    if distinct {
        assert!(
            matches!(&values[1], Value::Tuple(values) if values.as_slice() == [Value::Int(7), Value::Int(9)])
        );
    } else {
        assert_eq!(values[1], Value::Int(7));
    }
    let Value::Seq(returned) = &values[0] else {
        panic!("actual mapped sequence");
    };
    let Value::Seq(stored) = control
        .globals()
        .find(|(index, _)| *index == mapped_definition)
        .unwrap()
        .1
    else {
        panic!("actual stored mapped sequence");
    };
    assert!(Rc::ptr_eq(returned, stored));
    assert_eq!(returned.len(), if distinct { 2 } else { 1 });
    let Value::Function(callback) = &returned[0] else {
        panic!("actual mapped closure");
    };
    let original = control.program().unwrap();
    for (index, value) in returned.iter().enumerate() {
        let Value::Function(value) = value else {
            panic!("actual mapped closure");
        };
        assert_eq!(value.body, callback.body);
        assert!(value.filled.is_empty());
        if distinct {
            let target = original.definitions
                [definition(if index == 0 { "left" } else { "right" })]
            .unwrap();
            let [Value::Function(captured)] = value.captures.as_slice() else {
                panic!("original input capture");
            };
            if chain {
                assert!(
                    matches!(captured.captures.as_slice(), [Value::Function(leaf)] if leaf.body == target)
                );
            } else {
                assert_eq!(captured.body, target);
            }
            if index == 1 {
                assert!(!Rc::ptr_eq(value, callback));
            }
        } else {
            assert!(matches!(value.captures.as_slice(), [Value::Int(7)]));
        }
    }
    let mapper_body = original.definitions[mapper].unwrap();
    assert!(original.bodies[mapper_body].blocks.iter().any(|block|
        block.statements.iter().any(|statement| matches!(statement,
            crate::mir::Statement::Assign(_, crate::mir::Rvalue::Closure {body, captures, ..})
                if *body == callback.body && captures.as_slice() == [crate::mir::Operand::Local(1)]))),
        "the mapper emits the exact callback with its original parameter capture");
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    assert_eq!(program.definitions[mapper], Some(mapper_body));
    assert_eq!(
        program.bodies[callback.body].node,
        original.bodies[callback.body].node
    );
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let mut trace = roots
        .calls_prepared(&prepared, &references, &machine, &meter)
        .unwrap();
    let native = trace.calls.iter().rposition(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == "map")).unwrap();
    assert!(trace.calls[native].complete);
    assert!(trace.calls[native]
        .targets
        .iter()
        .any(|target| trace.contexts[*target].body == mapper_body));
    assert!(
        trace
            .call_preserves_global(
                program,
                &references,
                native,
                mapped_definition,
                &meter
            )
            .unwrap(),
        "known Map executes only its actual nonwriting mapper targets"
    );
    trace.calls[native].complete = false;
    assert!(!trace
        .call_preserves_global(
            program,
            &references,
            native,
            mapped_definition,
            &meter
        )
        .unwrap());
    trace.calls[native].complete = true;
    {
        let mut writer = program.clone();
        writer.bodies[mapper_body].blocks[0].statements.push(
            crate::mir::Statement::Store {
                definition: mapped_definition,
                value: crate::mir::Operand::Local(1),
            },
        );
        assert!(!trace.call_preserves_global(&writer, &references, native, mapped_definition, &meter).unwrap(),
            "mechanical Store in the actual active Map target blocks preservation");
    }
    assert!(trace.contexts.iter().any(|context| context.body == callback.body && context.entered_by.is_some()),
        "downstream sequence extraction enters the actual mapper-returned callback");
    if distinct {
        let output = trace.calls[native]
            .results
            .iter()
            .find_map(|result| {
                if let CallResult::MappedOutput(index) = result {
                    Some(*index)
                } else {
                    None
                }
            })
            .unwrap();
        assert!(matches!(
            trace.mapped_outputs[output].layout,
            MapLayout::Sequence(2)
        ));
        assert!(trace.preflight_source(ValueSource::MappedOutput(output), program, &references, &meter).unwrap(),
            "the actual mapped node preflights original input and returned callback sources");
        if chain {
            let ValueSource::MappedOutput(prior) =
                trace.mapped_outputs[output].source
            else {
                panic!(
                    "the second Map retains its prior container/result source"
                );
            };
            assert_ne!(
                trace.mapped_outputs[prior].call,
                trace.mapped_outputs[output].call
            );
        }
        assert_eq!(
            trace.mapped_outputs[output]
                .elements
                .iter()
                .map(|element| element.index)
                .collect::<Vec<_>>(),
            [Some(0), Some(1)]
        );
        for field in 0..2 {
            let projected = trace
                .source_work(
                    program,
                    &references,
                    SourceWork::Emit {
                        source: ValueSource::MappedOutput(output),
                        fields: alloc::vec![field],
                        goal: 0,
                    },
                    &meter,
                )
                .unwrap();
            assert!(projected.complete && !projected.values.is_empty());
            let expected = program.definitions
                [definition(if field == 0 { "left" } else { "right" })]
            .unwrap();
            for source in projected.values {
                let view = trace
                    .view_state(source, program, prepared.shapes(), &meter)
                    .unwrap()
                    .unwrap();
                let ValueSource::Closure {
                    context,
                    block,
                    statement,
                } = view.source
                else {
                    panic!("actual mapper-created callback source");
                };
                let creator = trace.contexts[context].body;
                let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { captures, .. },
                ) = &program.bodies[creator].blocks[block].statements
                    [statement]
                else {
                    unreachable!()
                };
                let (captures, ready) = trace
                    .sources(
                        program,
                        &references,
                        OperandUse {
                            default: None,
                            context,
                            block,
                            before: statement,
                            operand: captures[0],
                            fields: Vec::new(),
                        },
                        &meter,
                    )
                    .unwrap();
                assert!(ready && !captures.is_empty());
                for capture in captures {
                    let view = trace
                        .view_state(capture, program, prepared.shapes(), &meter)
                        .unwrap()
                        .unwrap();
                    if chain {
                        let ValueSource::Closure {
                            context,
                            block,
                            statement,
                        } = view.source
                        else {
                            panic!("original prior mapper result source");
                        };
                        let creator = trace.contexts[context].body;
                        let crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Closure { captures, .. },
                        ) = &program.bodies[creator].blocks[block].statements
                            [statement]
                        else {
                            unreachable!()
                        };
                        let (leaves, ready) = trace
                            .sources(
                                program,
                                &references,
                                OperandUse {
                                    default: None,
                                    context,
                                    block,
                                    before: statement,
                                    operand: captures[0],
                                    fields: Vec::new(),
                                },
                                &meter,
                            )
                            .unwrap();
                        assert!(ready && !leaves.is_empty());
                        for leaf in leaves {
                            let view = trace
                                .view_state(
                                    leaf,
                                    program,
                                    prepared.shapes(),
                                    &meter,
                                )
                                .unwrap()
                                .unwrap();
                            assert_eq!(trace.view_body(&view, program).unwrap(), expected,
                                "each mapped chain projection retains its own original callback");
                        }
                    } else {
                        assert_eq!(trace.view_body(&view, program).unwrap(), expected,
                            "element projection preserves its own original callback capture");
                    }
                }
            }
        }
    }
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (returned, complete) = trace
        .return_fields(program, &references, main, &[0], &meter)
        .unwrap();
    assert!(complete && !returned.is_empty(), "known mapped collection result is ready independently of its later Host reply");
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn active_map_repeat_shares_proof_authority_without_sharing_runtime_closures() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let code = Executable::check_source(
        "use host\ntype Input { items: [Maybe<Integer>; 2] }\nmapper: Maybe<Integer> -> (() -> Integer) = value => (_ => { value | { Just n => host.echo n, Nothing => host.echo 7 } })\ninput = Input\nmapped: [() -> Integer; 2] = input.items | map mapper\n(mapped, (mapped | { [a, b] => (a (), b ()), _ => (0, 0) }))",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let mut control = Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    for _ in 0..2 {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("each actual repeated callback executes: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            "echo"
        );
        assert_eq!(arguments, [Value::Int(7)]);
        outcome = control.reply(
            &code.0.program,
            crate::embed::Reply::Value(Ok(Value::Int(7))),
        );
    }
    let Outcome::Done(Ok(Value::Tuple(values))) = outcome else {
        panic!("original repeated completion");
    };
    assert!(
        matches!(&values[1], Value::Tuple(values) if values.as_slice() == [Value::Int(7), Value::Int(7)])
    );
    let Value::Seq(values) = &values[0] else {
        panic!("actual mapped sequence");
    };
    let [Value::Function(left), Value::Function(right)] = values.as_slice()
    else {
        panic!("two actual mapped callbacks");
    };
    assert_eq!(left.body, right.body);
    assert!(
        !Rc::ptr_eq(left, right),
        "two invocations construct distinct original runtime closures"
    );
    for callback in [left, right] {
        assert!(
            matches!(callback.captures.as_slice(), [Value::Record(value)] if value.constructor == 1 && value.fields.is_empty())
        );
    }
    let original = control.program().unwrap();
    assert!(
        original
            .bodies
            .iter()
            .flat_map(|body| &body.blocks)
            .flat_map(|block| &block.statements)
            .any(|statement| matches!(
                statement,
                crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Repeat {
                        length: crate::mir::Length::Fixed(2),
                        ..
                    }
                )
            )),
        "the original input is an actual emitted positive Repeat"
    );
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    assert_eq!(
        program.bodies[left.body].node,
        original.bodies[left.body].node
    );
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    let native = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == "map")).unwrap();
    let (default, evidence) = trace
        .calls
        .iter()
        .enumerate()
        .find_map(|(index, call)| {
            call.results.iter().find_map(|result| {
                if let CallResult::DefaultLeaf(source) = result {
                    Some((index, source.evidence))
                } else {
                    None
                }
            })
        })
        .expect("actual Derived Default call-owned leaf");
    let default = &trace.calls[default];
    let meanings = &trace.contexts[default.context].meanings.0;
    let proof = Rc::new(RunMeter::new(RunLimits::default()));
    assert_eq!(
        crate::admission::machine::default_leaf_output(
            program,
            prepared.shapes(),
            (default.site, meanings),
            &default.shape,
            prepared.prelude(),
            &proof,
            Some(&prepared)
        )
        .unwrap(),
        Some(evidence)
    );
    let used = proof.charges();
    assert!(used.nodes > 0 && used.edges > 0 && used.work > 0);
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    let fuel = control.charged();
    let physical =
        core::ptr::from_ref::<crate::mir::Program>(control.program().unwrap());
    let globals = control
        .globals()
        .map(|(index, value)| (index, core::ptr::from_ref::<Value>(value)))
        .collect::<Vec<_>>();
    for (bound, zero) in [
        (None, false),
        (Some(RunBound::Nodes), true),
        (Some(RunBound::Edges), true),
        (Some(RunBound::Work), true),
        (Some(RunBound::Nodes), false),
        (Some(RunBound::Edges), false),
        (Some(RunBound::Work), false),
    ] {
        let mut limits = exact;
        match bound {
            Some(RunBound::Nodes) => {
                limits.nodes = if zero { 0 } else { used.nodes - 1 }
            }
            Some(RunBound::Edges) => {
                limits.edges = if zero { 0 } else { used.edges - 1 }
            }
            Some(RunBound::Work) => {
                limits.work = if zero { 0 } else { used.work - 1 }
            }
            _ => (),
        }
        let attempt = Rc::new(RunMeter::new(limits));
        let result = crate::admission::machine::default_leaf_output(
            program,
            prepared.shapes(),
            (default.site, meanings),
            &default.shape,
            prepared.prelude(),
            &attempt,
            Some(&prepared),
        );
        if let Some(expected) = bound {
            assert!(
                matches!(result, Err(RunError::LimitExceeded {bound, ..}) if bound == expected)
            );
        } else {
            assert_eq!(result.unwrap(), Some(evidence));
            assert_eq!(attempt.charges(), used);
        }
        assert_eq!(control.charged(), fuel);
        assert!(core::ptr::eq(control.program().unwrap(), physical));
        assert_eq!(
            control
                .globals()
                .map(|(index, value)| (
                    index,
                    core::ptr::from_ref::<Value>(value)
                ))
                .collect::<Vec<_>>(),
            globals
        );
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }
    assert!(trace.calls[native].complete);
    let output = trace.calls[native]
        .results
        .iter()
        .find_map(|result| {
            if let CallResult::MappedOutput(index) = result {
                Some(*index)
            } else {
                None
            }
        })
        .unwrap();
    assert!(matches!(
        trace.mapped_outputs[output].layout,
        MapLayout::Sequence(2)
    ));
    assert_eq!(trace.mapped_outputs[output].elements.len(), 1);
    assert_eq!(trace.mapped_outputs[output].elements[0].index, None);
    for field in 0..2 {
        let sources = trace
            .source_work(
                program,
                &references,
                SourceWork::Emit {
                    source: ValueSource::MappedOutput(output),
                    fields: alloc::vec![field],
                    goal: 0,
                },
                &meter,
            )
            .unwrap();
        assert!(sources.complete && !sources.values.is_empty());
        for source in sources.values {
            let view = trace
                .view_state(source, program, prepared.shapes(), &meter)
                .unwrap()
                .unwrap();
            assert_eq!(trace.view_body(&view, program).unwrap(), left.body);
        }
    }
    let main = trace
        .contexts
        .iter()
        .position(|context| context.body == program.main)
        .unwrap();
    let (sources, ready) = trace
        .return_fields(program, &references, main, &[0], &meter)
        .unwrap();
    assert!(ready && !sources.is_empty());
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn receiver_preflight_follows_an_actual_closure_capture_into_mapped_results() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    declarations.module("methods", "pub type M { pub saved: () -> [() -> Integer; 1] }\nimpl M { op: (self: Self) -> Integer }").unwrap();
    let code = Executable::check_source(
        "use host\nuse methods\nwrapper = _ => {\nmapper: Integer -> (() -> Integer) = value => (_ => host.echo value)\nmapped: [() -> Integer; 1] = [7] | map mapper\nsaved = _ => mapped\nreceiver = methods.M saved\n(saved, receiver.op)\n}\nwrapper ()",
        declarations, Vec::new(), crate::check::Options::default(),
        Limits::default(), ProducerLimits::default()).unwrap();
    let mut control = Machine::new(None);
    let outcome = control.run(&code.0.program);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("original receiver invocation: {outcome:?}");
    };
    assert_eq!(
        code.0.program.tables.borrow().declarations[declaration].label,
        "op"
    );
    let [Value::Record(receiver)] = arguments.as_slice() else {
        panic!("original declared receiver");
    };
    let [Value::Function(saved)] = receiver.fields.as_slice() else {
        panic!("actual saved callable field");
    };
    let [Value::Seq(mapped)] = saved.captures.as_slice() else {
        panic!("actual whole mapped collection capture");
    };
    let [Value::Function(callback)] = mapped.as_slice() else {
        panic!("actual mapped callback");
    };
    assert!(matches!(callback.captures.as_slice(), [Value::Int(7)]));
    let saved = Rc::clone(saved);
    let original_node = control.program().unwrap().bodies[saved.body].node;
    let Outcome::Done(Ok(Value::Tuple(values))) = control.reply(
        &code.0.program,
        crate::embed::Reply::Value(Ok(Value::Int(7))),
    ) else {
        panic!("original receiver completion");
    };
    assert_eq!(values[1], Value::Int(7));
    assert!(
        matches!(&values[0], Value::Function(value) if Rc::ptr_eq(value, &saved))
    );
    let machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &meter,
    )
    .unwrap();
    let program = prepared.program();
    assert_eq!(program.bodies[saved.body].node, original_node);
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &meter,
    )
    .unwrap();
    let mut trace = InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &machine, &meter)
    .unwrap();
    assert!(trace.calls.iter().any(|call| call.complete
        && trace.contexts[call.context].entered_by.is_some()
        && matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                if program.tables.borrow().declarations[index].label == "op")),
        "actual full receiver admission reaches its original declared operation");
    let mut found = false;
    for context in 0..trace.contexts.len() {
        let body = trace.contexts[context].body;
        for (block, value) in program.bodies[body].blocks.iter().enumerate() {
            for (statement, value) in value.statements.iter().enumerate() {
                let crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { body, captures, .. },
                ) = value
                else {
                    continue;
                };
                if *body != saved.body {
                    continue;
                }
                assert_eq!(captures.len(), 1);
                let (sources, ready) = trace
                    .sources(
                        program,
                        &references,
                        OperandUse {
                            default: None,
                            context,
                            block,
                            before: statement,
                            operand: captures[0],
                            fields: Vec::new(),
                        },
                        &meter,
                    )
                    .unwrap();
                assert!(ready && !sources.is_empty());
                assert!(sources.iter().all(|source| matches!(
                    source,
                    ValueSource::MappedOutput(_)
                )));
                assert!(trace.preflight_source(ValueSource::Closure {context, block, statement},
                    program, &references, &meter).unwrap(),
                    "the original callable capture is traversed through mapped element results");
                found = true;
            }
        }
    }
    assert!(found);
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}
