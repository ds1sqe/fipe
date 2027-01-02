use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, embed::Outcome, vm::Machine};
use alloc::boxed::Box;

#[test]
fn returned_partial_adapters_project_body_results_without_changing_stored_callables(
) {
    use crate::embed::{Reply, Request};
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host","pub type M { pub n: Integer }\npub save: a -> ()\nimpl M { op: Integer -> Integer -> (self: Self) -> a }").unwrap();
    let module=crate::parse::parse(crate::lex::lex("use host\npartial = m => m.op\n[f] = [partial (host.M 7)]\ng = f 3\nhost.save (f,g)\nx: Integer = g 4\nx")).unwrap();
    let unit = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let compiled = crate::compile::admission::compile(
        &unit,
        Rc::new(RunMeter::new(RunLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let mut fuel = None;
    for checked in [false, true] {
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::retained::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |machine, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                if checked {
                    crate::vm::retained::install_shapes(
                        machine,
                        program,
                        mapping,
                        &compiled.shapes,
                        &RunMeter::new(RunLimits::default()),
                    )?;
                    crate::vm::retained::install_meter(
                        machine,
                        Rc::new(RunMeter::new(RunLimits::default())),
                    );
                }
                Ok::<_, crate::admit::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("stored partial save request")
        };
        {
            let program = machine.program().unwrap();
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "save"
            );
            let [Value::Tuple(parts)] = arguments.as_slice() else {
                panic!("two actual returned/partial adapters")
            };
            for (value, filled) in parts.iter().zip([1, 2]) {
                let Value::Function(closure) = value else {
                    panic!("adapter")
                };
                assert_eq!(closure.filled.len(), filled);
                let result = program.receiver_contexts[closure.body]
                    .as_ref()
                    .unwrap()
                    .protocol_result
                    .as_ref()
                    .unwrap();
                let mut callable = &closure.meanings[result.meaning];
                for _ in 0..result.arity {
                    let hir::Type::Function { result, .. } = callable else {
                        panic!("original full caller callable")
                    };
                    callable = result;
                }
                assert!(matches!(
                    callable,
                    hir::Type::Meaning { .. } | hir::Type::Session(_)
                ));
            }
            if checked {
                for value in parts.iter() {
                    let Value::Function(closure) = value else {
                        unreachable!()
                    };
                    let meter = Rc::new(RunMeter::new(RunLimits::default()));
                    crate::admit::machine::closure_context(
                        program, &shapes, closure, None, &meter,
                    )
                    .unwrap();
                    let used = meter.charges();
                    let exact = RunLimits {
                        nodes: used.nodes,
                        edges: used.edges,
                        members: used.members,
                        work: used.work,
                    };
                    crate::admit::machine::closure_context(
                        program,
                        &shapes,
                        closure,
                        None,
                        &Rc::new(RunMeter::new(exact)),
                    )
                    .unwrap();
                    // With no callable specialization, the peel is the last
                    // allocating step: one less edge refuses its final layer.
                    assert!(matches!(
                        crate::admit::machine::closure_context(
                            program,
                            &shapes,
                            closure,
                            None,
                            &Rc::new(RunMeter::new(RunLimits {
                                edges: exact.edges - 1,
                                ..exact
                            }))
                        ),
                        Err(RunError::LimitExceeded {
                            bound: RunBound::Edges,
                            ..
                        })
                    ));
                }
                let (parameters, _, _) =
                    crate::admit::machine::pending_shape(&machine).unwrap();
                assert_eq!(parameters.len(), 1);
                let prelude = Prelude::new(&program.tables.borrow());
                let mut roots = InputRoots::collect(
                    &arguments[0],
                    &parameters[0],
                    &program.tables.borrow(),
                    &prelude,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
                let meter = Rc::new(RunMeter::new(RunLimits::default()));
                let before = machine.charged();
                roots
                    .closure_parts(program, &shapes, &prelude, &meter)
                    .unwrap();
                let used = meter.charges();
                let exact = RunLimits {
                    nodes: used.nodes,
                    edges: used.edges,
                    members: used.members,
                    work: used.work,
                };
                for bound in [
                    None,
                    Some(RunBound::Nodes),
                    Some(RunBound::Edges),
                    Some(RunBound::Work),
                ] {
                    let mut limits = exact;
                    match bound {
                        Some(RunBound::Nodes) => limits.nodes -= 1,
                        Some(RunBound::Edges) => limits.edges -= 1,
                        Some(RunBound::Work) => limits.work -= 1,
                        _ => (),
                    }
                    let mut trial = InputRoots::collect(
                        &arguments[0],
                        &parameters[0],
                        &program.tables.borrow(),
                        &prelude,
                        &Rc::new(RunMeter::new(RunLimits::default())),
                    )
                    .unwrap();
                    let result = trial.closure_parts(
                        program,
                        &shapes,
                        &prelude,
                        &Rc::new(RunMeter::new(limits)),
                    );
                    if let Some(bound) = bound {
                        assert!(
                            matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                        );
                    } else {
                        result.unwrap();
                    }
                    assert_eq!(machine.charged(), before);
                }
                assert_eq!(roots.callables.len(), 2);
                for root in &roots.callables {
                    let Value::Function(closure) = root.value else {
                        unreachable!()
                    };
                    let result = program.receiver_contexts[closure.body]
                        .as_ref()
                        .unwrap()
                        .protocol_result
                        .as_ref()
                        .unwrap();
                    assert!(
                        matches!(
                            closure.meanings[result.meaning],
                            hir::Type::Function { .. }
                        ),
                        "pure body projection never peels the stored callable"
                    );
                    assert!(
                        matches!(&root.meanings.as_ref().unwrap().0[result.meaning],hir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer && arguments.is_empty()),
                        "scratch uses the entered Integer result"
                    );
                }
                let bodies = roots
                    .callables
                    .iter()
                    .map(|root| {
                        if let Value::Function(closure) = root.value {
                            closure.body
                        } else {
                            unreachable!()
                        }
                    })
                    .collect::<Vec<_>>();
                let references = crate::admit::machine::program_references(
                    program,
                    &shapes,
                    &bodies,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap();
                let calls = roots
                    .calls(
                        program,
                        &shapes,
                        &references,
                        &machine,
                        &Rc::new(RunMeter::new(RunLimits::default())),
                    )
                    .unwrap();
                assert_eq!(calls.calls.len(), 2);
                for call in calls.calls {
                    assert_eq!(call.shape.parameters().len(), 3);
                    assert!(
                        matches!(call.shape.result(),hir::Type::Meaning {index,..} if Some(*index)==prelude.integer)
                    );
                    assert!(
                        matches!(call.shape.witnesses(),[hir::Type::Meaning {index,..}] if Some(*index)==prelude.integer),
                        "adapter witnesses: {:?}",
                        call.shape.witnesses()
                    );
                }
            }
        }
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.reply(&compiled.program, Reply::Value(Ok(Value::Unit)))
        else {
            panic!("full adapter invocation")
        };
        assert_eq!(
            machine.program().unwrap().tables.borrow().declarations
                [declaration]
                .label,
            "op"
        );
        assert!(matches!(
            arguments.as_slice(),
            [Value::Int(3), Value::Int(4), Value::Record(_)]
        ));
        if checked {
            let (parameters, result, witnesses) =
                crate::admit::machine::pending_shape(&machine).unwrap();
            let prelude =
                Prelude::new(&machine.program().unwrap().tables.borrow());
            assert_eq!(parameters.len(), 3);
            assert!(
                matches!(result,hir::Type::Meaning {index,..} if Some(*index)==prelude.integer)
            );
            assert!(
                matches!(witnesses,[hir::Type::Meaning {index,..}] if Some(*index)==prelude.integer)
            );
        }
        assert!(matches!(
            machine.reply(&compiled.program, Reply::Value(Ok(Value::Int(42)))),
            Outcome::Done(Ok(Value::Int(42)))
        ));
        if let Some(previous) = fuel {
            assert_eq!(
                machine.charged(),
                previous,
                "shared peel preserves original runtime fuel"
            );
        } else {
            fuel = Some(machine.charged());
        }
    }
}

#[test]
fn partial_views_preserve_consumed_scalar_witnesses() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub kind: a -> Integer")
        .unwrap();
    let source = "hold: a -> (() -> Integer) -> Integer = value callback => { _ = host.kind value\ncallback () }\napply_one: (a -> (() -> Integer) -> Integer) -> a -> (() -> Integer) -> Integer = fn value => fn value\nwrapper = _ => { left = apply_one hold 7\nright = apply_one hold \"s\"\n(left (_ => 7)) + (right (_ => 7)) }\n";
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
    let mut kinds = Vec::new();
    let mut partials = [false; 2];
    let mut done = false;
    for _ in 0..10_000 {
        let stop = control.next_stop();
        let joined = control.program().unwrap();
        for frame in control.frames() {
            let crate::vm::Frame::Body(frame) = frame else {
                continue;
            };
            for value in &frame.locals {
                let Value::Function(partial) = value else {
                    continue;
                };
                if partial.filled.len() != 1
                    || joined.bodies[partial.body].arity != 2
                {
                    continue;
                }
                let kind = match &partial.filled[0] {
                    Value::Int(7) => 0,
                    Value::Text(value) if value.as_str() == "s" => 1,
                    _ => continue,
                };
                let hir::Type::Parameter(parameter) =
                    joined.bodies[partial.body].locals[1].ty
                else {
                    panic!("consumed generic formal");
                };
                assert!(!joined.bodies[partial.body].hidden.contains(&parameter),
                    "ordinary Host argument use does not demand a runtime witness");
                assert!(partial.meanings.is_empty());
                partials[kind] = true;
            }
        }
        match stop {
            crate::vm::Stop::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                assert_eq!(
                    joined.tables.borrow().declarations[declaration].label,
                    "kind"
                );
                let kind = match arguments.as_slice() {
                    [Value::Int(7)] => 0,
                    [Value::Text(value)] if value.as_str() == "s" => 1,
                    _ => panic!("original consumed scalar input"),
                };
                kinds.push(kind);
                control.answer(crate::embed::Reply::Value(Ok(Value::Int(0))));
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(Value::Int(14))));
                done = true;
                break;
            }
            crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => (),
            crate::vm::Stop::Request(_) => {
                panic!("original consumed witness execution")
            }
        }
    }
    assert!(done && partials == [true, true]);
    assert_eq!(kinds, [0, 1]);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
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
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let fuel = machine.charged();
    let trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let mut projected = [false; 2];
    for call in &trace.calls {
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Value(_),
            args,
            dest,
            ..
        } = &program.bodies[call.site.0].blocks[call.site.1].terminator
        else {
            continue;
        };
        if args.len() != 1
            || !matches!(
                program.bodies[call.site.0].locals[*dest].ty,
                hir::Type::Function { .. }
            )
        {
            continue;
        }
        assert!(program.bodies[call.site.0]
            .blocks
            .iter()
            .flat_map(|block| &block.statements)
            .all(|statement| !matches!(
                statement,
                crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Closure { .. }
                )
            )));
        let tables = program.tables.borrow();
        let hir::Kind::Call {
            slots,
            supplies,
            open,
            ..
        } = &tables.nodes[*program.bodies[call.site.0].blocks[call.site.1]
            .nodes
            .last()
            .unwrap()]
        .kind
        else {
            panic!("original dynamic supply");
        };
        assert_eq!(slots.len(), 2);
        assert_eq!(supplies.len(), 1);
        assert_eq!(supplies[0].spot, 0);
        assert_eq!(
            open.as_slice(),
            &[1],
            "original contiguous-prefix partial supply"
        );
        assert!(call.complete && call.targets.is_empty());
        for result in &call.results {
            let CallResult::View(index) = result else {
                panic!("underapplication completes as a view");
            };
            let view = &trace.views[*index];
            assert_eq!(view.supplied, 1);
            let body = trace.view_body(view, program).unwrap();
            let hir::Type::Parameter(parameter) =
                program.bodies[body].locals[1].ty
            else {
                panic!("consumed generic formal");
            };
            let shape = shapes[body].as_ref().unwrap();
            let slot = program.bodies[body].hidden.iter().position(|hidden| *hidden == parameter)
                .unwrap_or_else(|| program.bodies[body].hidden.len()
                    + shape.parameters.iter().position(|formal| *formal == parameter)
                        .expect("consumed binder belongs to original shape suffix"));
            match &view.meanings.0[slot] {
                hir::Type::Meaning { index, arguments }
                    if arguments.is_empty()
                        && *index == prelude.integer.unwrap() =>
                {
                    projected[0] = true;
                }
                hir::Type::Meaning { index, arguments }
                    if arguments.is_empty()
                        && *index == prelude.string.unwrap() =>
                {
                    projected[1] = true;
                }
                other => panic!("lost consumed witness: {other:?}"),
            }
            assert!(
                matches!(&program.bodies[body].locals[2].ty, hir::Type::Function {parameter, result}
                if **parameter == hir::Type::Unit && matches!(**result, hir::Type::Meaning {index, ..} if index == prelude.integer.unwrap()))
            );
        }
    }
    let mut observed = [false; 2];
    for call in &trace.calls {
        if !matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(index), ..}
                if program.tables.borrow().declarations[*index].label == "kind")
        {
            continue;
        }
        match call.shape.parameters() {
            [hir::Type::Meaning {index, arguments}] if arguments.is_empty() && *index == prelude.integer.unwrap() => observed[0] = true,
            [hir::Type::Meaning {index, arguments}] if arguments.is_empty() && *index == prelude.string.unwrap() => observed[1] = true,
            other => panic!("consumed witness must project actual body Host input: {other:?}"),
        }
    }
    assert_eq!(observed, [true, true]);
    assert_eq!(projected, [true, true]);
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
fn borrowed_full_calls_keep_filled_and_new_callback_sources_distinct() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub left_host: Integer -> Integer\npub right_host: Integer -> Integer").unwrap();
    let (machine,values,shapes)=stored_callback_fixture("make = _ => { combine = left right n => { value = left n\nright value }\npartial = combine (x => left_host x)\nn => partial (x => right_host x) n }\n(make (), 7, \"s\")",&declarations);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let scalar = || hir::Type::Meaning {
        index: integer,
        arguments: Vec::new(),
    };
    let expected = hir::Type::Function {
        parameter: Box::new(scalar()),
        result: Box::new(scalar()),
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
    if let Err(error) = roots.closure_parts(
        program,
        &shapes,
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    ) {
        let detail = roots
            .callables
            .iter()
            .map(|root| {
                let Value::Function(closure) = root.value else {
                    unreachable!()
                };
                let shape = shapes[closure.body].as_ref().unwrap();
                (
                    closure.body,
                    closure.filled.len(),
                    closure.captures.len(),
                    &closure.meanings,
                    root.expected.as_ref().map(|types| &types.0),
                    shape.parameters.as_slice(),
                    &shape.callable.0,
                    &shape.captures.0,
                )
            })
            .collect::<Vec<_>>();
        panic!("{error:?}; original small fixture contexts={detail:?}");
    }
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
    let Value::Function(outer) = &values[0] else {
        panic!("original outer")
    };
    let partial = outer
        .captures
        .iter()
        .find_map(|value| match value {
            Value::Function(closure) if closure.filled.len() == 1 => {
                Some(closure)
            }
            _ => None,
        })
        .expect("original captured partial");
    assert_eq!(program.bodies[partial.body].arity, 3);
    let filled = &partial.filled[0];
    let context = trace
        .contexts
        .iter()
        .position(|context| {
            context.body == partial.body
                && context.only().arguments.get(1).is_some_and(Option::is_some)
        })
        .expect("actual full invocation has the new callback source");
    assert!(
        matches!(&trace.contexts[context].only().arguments[0],Some(ArgumentSource::Sources(sources)) if matches!(sources.as_slice(),[ValueSource::Value(value)] if core::ptr::eq(*value,filled)))
    );
    assert!(
        trace.contexts[context]
            .only()
            .arguments
            .get(1)
            .is_some_and(Option::is_some),
        "new callback has its own source"
    );
    for label in ["left_host", "right_host"] {
        assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label==label)),"{label}");
    }
    // An absent/replaced source may not fall back to the old filled alias.
    trace.contexts[context].only_mut().arguments[0] = None;
    let (sources, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context,
                block: 0,
                before: 0,
                operand: crate::mir::Operand::Local(1),
                fields: Vec::new(),
            },
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(sources.is_empty() && !complete);
    assert_eq!(machine.charged(), fuel);
}
