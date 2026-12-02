use super::super::*;
use crate::{admission::RunLimits, embed::Outcome, vm::Machine};
use alloc::{boxed::Box, vec};

#[test]
fn genuine_generic_callable_contexts_keep_integer_and_string_calls_separate() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let module =
        crate::parse::parse(crate::lex::lex("f = x => echo x\n(f, 7, \"s\")"))
            .unwrap();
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
    let mut machine = Machine::new(None);
    let mut shapes = Vec::new();
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &compiled.program,
        |_, program, mapping| {
            shapes.resize_with(program.bodies.len(), || None);
            for (original, physical) in mapping.iter().enumerate() {
                if let Some(physical) = physical {
                    shapes[*physical] =
                        Some(Rc::clone(&compiled.shapes[original]));
                }
            }
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
        panic!("uninvoked stored generic callback")
    };
    let Value::Function(function) = &result[0] else {
        panic!("source function")
    };
    let [hir::Type::Parameter(original_witness)] = function.meanings.as_slice()
    else {
        panic!("actual original hidden fresh witness")
    };
    let original_witness = *original_witness;
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let scalar = |index| hir::Type::Meaning {
        index,
        arguments: Vec::new(),
    };
    let integer = prelude.integer.unwrap();
    let string = prelude.string.unwrap();
    let callable = |index| hir::Type::Function {
        parameter: Box::new(scalar(index)),
        result: Box::new(scalar(index)),
    };
    let expected = hir::Type::Tuple(vec![callable(integer), callable(string)]);
    let input =
        Value::Tuple(Rc::new(vec![result[0].clone(), result[0].clone()]));
    let mut roots = InputRoots::collect(
        &input,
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
    let references = crate::admission::machine::program_references(
        program,
        &shapes,
        &[function.body],
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let fuel = machine.charged();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let calls = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    assert_eq!(calls.calls.len(), 2);
    let mut actual = Vec::new();
    for call in &calls.calls {
        let crate::mir::Terminator::Call {
            callee: crate::mir::Callee::Host(declaration),
            ..
        } = &program.bodies[call.site.0].blocks[call.site.1].terminator
        else {
            panic!("actual original Host call")
        };
        assert_eq!(
            program.tables.borrow().declarations[*declaration].label,
            "echo"
        );
        let [hir::Type::Meaning { index, arguments }] = call.shape.parameters()
        else {
            let body = &program.bodies[call.site.0];
            let descriptor = shapes[call.site.0].as_ref().unwrap();
            let root=roots.callables.iter().find(|root|matches!(root.value,Value::Function(value) if value.body==call.site.0)).unwrap();
            panic!("one concrete parameter: actual={:?}, hidden={:?}, suffix={:?}, owner={:?}, context={:?}, callable={:?}",call.shape.parameters(),body.hidden,descriptor.parameters,descriptor.owner,root.meanings.as_ref().unwrap().0,descriptor.callable.0);
        };
        assert!(arguments.is_empty());
        assert!(
            matches!(call.shape.result(),hir::Type::Meaning {index:result,arguments} if result==index && arguments.is_empty())
        );
        assert!(
            matches!(call.shape.witnesses(),[hir::Type::Meaning {index:witness,arguments}] if witness==index && arguments.is_empty())
        );
        actual.push(*index);
    }
    assert!(actual.contains(&integer) && actual.contains(&string));
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    assert_eq!(
        roots
            .calls(
                program,
                &shapes,
                &references,
                &machine,
                &Rc::new(RunMeter::new(exact))
            )
            .unwrap()
            .calls
            .len(),
        2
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
            matches!(roots.calls(program,&shapes,&references,&machine,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
        );
    }
    assert_eq!(machine.charged(), fuel);
    assert!(
        matches!(function.meanings.as_slice(),[hir::Type::Parameter(actual)] if *actual==original_witness),
        "the stored polymorphic Rc retains its original existing prefix"
    );
}

#[test]
fn two_hop_body_calls_keep_distinct_inner_contexts_and_recursive_contexts_terminate(
) {
    for (source, recursive) in [
        (
            "inner = x => echo x\nouter = x => inner x\n(outer, 7, \"s\")",
            false,
        ),
        (
            "f = n => if n == 0 { n } else { f (n - 1) }\n(f, 7, \"s\")",
            true,
        ),
    ] {
        let mut declarations = crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a").unwrap();
        let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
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
        let mut machine = Machine::new(None);
        let mut shapes = Vec::new();
        let outcome = crate::vm::retained::evaluate_prepared(
            &mut machine,
            &compiled.program,
            |_, program, mapping| {
                shapes.resize_with(program.bodies.len(), || None);
                for (original, physical) in mapping.iter().enumerate() {
                    if let Some(physical) = physical {
                        shapes[*physical] =
                            Some(Rc::clone(&compiled.shapes[original]));
                    }
                }
                Ok::<_, crate::admission::PrepareError>(())
            },
        )
        .unwrap();
        let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
            panic!("genuine stored source functions")
        };
        let Value::Function(function) = &result[0] else {
            panic!("root function")
        };
        let program = machine.program().unwrap();
        let tables = program.tables.borrow();
        let prelude = Prelude::new(&tables);
        let integer = prelude.integer.unwrap();
        let string = prelude.string.unwrap();
        let scalar = |index| hir::Type::Meaning {
            index,
            arguments: Vec::new(),
        };
        let callable = |index| hir::Type::Function {
            parameter: Box::new(scalar(index)),
            result: Box::new(scalar(index)),
        };
        let input = if recursive {
            result[0].clone()
        } else {
            Value::Tuple(Rc::new(vec![result[0].clone(), result[0].clone()]))
        };
        let expected = if recursive {
            callable(integer)
        } else {
            hir::Type::Tuple(vec![callable(integer), callable(string)])
        };
        let mut roots = InputRoots::collect(
            &input,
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
        let references = crate::admission::machine::program_references(
            program,
            &shapes,
            &[function.body],
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let fuel = machine.charged();
        let trace = roots
            .calls(program, &shapes, &references, &machine, &meter)
            .unwrap();
        if recursive {
            // The generic scalar comparison and subtraction also enter
            // their selected rows; the recursive body keeps one context.
            assert_eq!(trace.contexts.iter().filter(|context| context.body == function.body).count(),1,"same recursive body/witness/provenance reaches the existing context");
            assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(target),..} if target==function.body)));
            assert!(trace.calls.iter().all(|call| call.context == 0
                || trace.contexts[call.context].body != function.body));
        } else {
            let host = trace
                .calls
                .iter()
                .filter(|call| {
                    matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Host(_),
                            ..
                        }
                    )
                })
                .collect::<Vec<_>>();
            assert_eq!(
                host.len(),
                2,
                "inner Host site under two outer invocations"
            );
            assert_eq!(host[0].site, host[1].site);
            assert_ne!(host[0].context, host[1].context);
            assert_eq!(
                trace.contexts[host[0].context].body,
                trace.contexts[host[1].context].body
            );
            let mut actual = Vec::new();
            for call in host {
                let [hir::Type::Meaning { index, .. }] =
                    call.shape.parameters()
                else {
                    panic!("concrete inner parameter")
                };
                assert!(
                    matches!(call.shape.result(),hir::Type::Meaning {index:result,..} if result==index)
                );
                assert!(
                    matches!(call.shape.witnesses(),[hir::Type::Meaning {index:witness,..}] if witness==index)
                );
                actual.push(*index);
            }
            assert!(actual.contains(&integer) && actual.contains(&string));
        }
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        assert_eq!(
            roots
                .calls(
                    program,
                    &shapes,
                    &references,
                    &machine,
                    &Rc::new(RunMeter::new(exact))
                )
                .unwrap()
                .contexts
                .len(),
            trace.contexts.len()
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
                matches!(roots.calls(program,&shapes,&references,&machine,&Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
        assert_eq!(machine.charged(), fuel);
    }
}

#[test]
fn original_generic_value_thunks_and_written_receiver_adapters_enter_static_contexts(
) {
    for (source,adapter) in [
        ("echoer = x => echo x\nalias = echoer\nouter = x => alias x\n(outer, 7, \"s\")",false),
        ("type Token<T>: Eq { unit: () }\nimpl Token<a>: Eq { eq = other self => { ignored = tick ()\nTrue } }\nx: Token<Integer> = Token ()\n(x.eq, 7, \"s\")",true),
    ] {
        let mut declarations=crate::decl::Declarations::new();
        declarations.commands("pub echo: a -> a\npub tick: () -> Integer").unwrap();
        let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
        let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
        let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default())), crate::capture::requirements).unwrap();
        let mut machine=Machine::new(None);let mut shapes=Vec::new();
        let outcome=crate::vm::retained::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
            shapes.resize_with(program.bodies.len(),||None);
            for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
            Ok::<_,crate::admission::PrepareError>(())
        }).unwrap();
        let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("original stored callable")};
        let Value::Function(function)=&result[0] else {panic!("actual function")};
        let program=machine.program().unwrap();let tables=program.tables.borrow();let prelude=Prelude::new(&tables);
        let integer=prelude.integer.unwrap();
        let parameter=if adapter {
            let token=tables.meanings.iter().position(|meaning|meaning.label=="Token").unwrap();
            hir::Type::Meaning {index:token,arguments:vec![hir::Type::Meaning {index:integer,arguments:Vec::new()}]}
        } else {hir::Type::Meaning {index:integer,arguments:Vec::new()}};
        let result_type=if adapter {prelude.bool.unwrap()} else {integer};
        let expected=hir::Type::Function {parameter:Box::new(parameter),result:Box::new(hir::Type::Meaning {index:result_type,arguments:Vec::new()})};
        let mut roots=InputRoots::collect(&result[0],&expected,&tables,&prelude,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap();drop(tables);
        roots.closure_parts(program,&shapes,&prelude,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let references=crate::admission::machine::program_references(program,&shapes,&[function.body],&Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let fuel=machine.charged();
        let trace=roots.calls(program,&shapes,&references,&machine,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
        let static_calls=trace.calls.iter().filter(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(_),..})).collect::<Vec<_>>();
        assert!(!static_calls.is_empty(),"fixture must reach original static producer");
        if adapter {
            assert!(static_calls.iter().any(|call|shapes[call.site.0].as_ref().unwrap().calls.iter().any(|original|original.block==call.site.1&&original.instantiation.is_none())),"written adapter has authentic absent direct-use evidence");
            assert!(trace.calls.iter().any(|call|matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[*index].label=="tick") && matches!(call.shape.parameters(),[hir::Type::Unit]) && matches!(call.shape.result(),hir::Type::Meaning {index,..} if *index==integer)));
        } else {
            assert!(static_calls.iter().any(|call|matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(target),args,..} if args.is_empty()&&program.bodies[*target].arity==0)),"generic alias uses the original zero-argument value thunk");
        }
        assert_eq!(machine.charged(),fuel);
    }
}

#[test]
fn original_open_wrapper_capture_enters_the_actual_callback_context() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let module=crate::parse::parse(crate::lex::lex("make = _ => { pair = a b => echo (a,b)\npair --b 2 }\n(make (), 7, \"s\")")).unwrap();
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
    let mut machine = Machine::new(None);
    let mut shapes = Vec::new();
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &compiled.program,
        |_, program, mapping| {
            shapes.resize_with(program.bodies.len(), || None);
            for (original, physical) in mapping.iter().enumerate() {
                if let Some(physical) = physical {
                    shapes[*physical] =
                        Some(Rc::clone(&compiled.shapes[original]));
                }
            }
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
        panic!("source open callback")
    };
    let Value::Function(wrapper) = &result[0] else {
        panic!("open wrapper")
    };
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let string = prelude.string.unwrap();
    let scalar = |index| hir::Type::Meaning {
        index,
        arguments: Vec::new(),
    };
    let original = wrapper.meanings.clone();
    let strong_refs = Rc::strong_count(wrapper);
    let fuel = machine.charged();
    for expected_first in [integer, string] {
        let expected = hir::Type::Function {
            parameter: Box::new(scalar(expected_first)),
            result: Box::new(hir::Type::Tuple(vec![
                scalar(expected_first),
                scalar(integer),
            ])),
        };
        let mut roots = InputRoots::collect(
            &result[0],
            &expected,
            &tables,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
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
        assert!(
            bodies.iter().any(|body| *body != wrapper.body),
            "actual captured callback is structurally validated"
        );
        let references = crate::admission::machine::program_references(
            program,
            &shapes,
            &bodies,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        // Start semantic execution at the requested outer callback only.
        // Its previously validated captured functions must be reached by edges.
        roots.callables.truncate(1);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let trace = roots
            .calls(program, &shapes, &references, &machine, &meter)
            .unwrap();
        assert!(
            trace.calls.iter().any(|call| call.site.0 == wrapper.body
                && matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Value(
                            crate::mir::Operand::Capture(_)
                        ),
                        ..
                    }
                )),
            "actual original wrapper captures its value callee"
        );
        let host = trace
            .calls
            .iter()
            .find(|call| {
                matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Host(_),
                        ..
                    }
                )
            })
            .expect("Value edge reaches inner Host code");
        assert_ne!(host.site.0, wrapper.body);
        let pair = |ty: &hir::Type| {
            assert!(
                matches!(ty,hir::Type::Tuple(parts) if matches!(parts.as_slice(),[hir::Type::Meaning {index:first,..},hir::Type::Meaning {index:second,..}] if *first==expected_first&&*second==integer))
            );
        };
        assert_eq!(host.shape.parameters().len(), 1);
        pair(&host.shape.parameters()[0]);
        pair(host.shape.result());
        assert_eq!(host.shape.witnesses().len(), 1);
        pair(&host.shape.witnesses()[0]);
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
        assert_eq!(wrapper.meanings, original);
        assert_eq!(Rc::strong_count(wrapper), strong_refs);
        assert_eq!(machine.charged(), fuel);
    }
}

#[test]
fn borrowed_local_sources_follow_reachable_branch_and_constructor_definitions()
{
    for (source,roots_count) in [
        ("make = callback => { flag => { v = if flag { Just callback } else { Nothing }\nv | { Just f => f, Nothing => callback } } }\n(make (x => echo x), 7, \"s\")",1),
        ("make = boxed callback => { _ => boxed | { Just f => f, Nothing => callback } }\ncallback = x => echo x\n(make (Just callback) callback, make Nothing callback, 7, \"s\")",2),
    ] {
    let mut declarations=crate::decl::Declarations::new();declarations.commands("pub echo: a -> a").unwrap();
    let module=crate::parse::parse(crate::lex::lex(source)).unwrap();
    let unit=crate::check::check(&module,&declarations,&[],crate::check::Options::default()).unwrap();
    let compiled=crate::compile::admission::compile(&unit,Rc::new(RunMeter::new(RunLimits::default())), crate::capture::requirements).unwrap();
    let mut machine=Machine::new(None);let mut shapes=Vec::new();
    let outcome=crate::vm::retained::evaluate_prepared(&mut machine,&compiled.program,|_,program,mapping| {
        shapes.resize_with(program.bodies.len(),||None);
        for (original,physical) in mapping.iter().enumerate() {if let Some(physical)=physical {shapes[*physical]=Some(Rc::clone(&compiled.shapes[original]));}}
        Ok::<_,crate::admission::PrepareError>(())
    }).unwrap();
    let Outcome::Done(Ok(Value::Tuple(result)))=outcome else {panic!("genuine captured branch function")};
    for value in result.iter().take(roots_count) {
    let Value::Function(wrapper)=value else {panic!("branch callback")};
    let mut callbacks=Vec::new();
    crate::vm::retained::visit_values(value,&Rc::new(RunMeter::new(RunLimits::default())),|value| {
        if let Value::Function(closure)=value {if !Rc::ptr_eq(closure,wrapper) {callbacks.push(closure);}}
        Ok(())
    }).unwrap();
    assert!(!callbacks.is_empty());
    let program=machine.program().unwrap();let body=&program.bodies[wrapper.body];
    let mut bodies=vec![wrapper.body];bodies.extend(callbacks.iter().map(|closure|closure.body));
    let references=crate::admission::machine::program_references(program,&shapes,&bodies,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
    assert!(body.blocks.iter().any(|block|block.statements.iter().any(|statement|matches!(statement,crate::mir::Statement::Assign(_,crate::mir::Rvalue::Field(..))))));
    let projection=body.blocks.iter().enumerate().find_map(|(block,current)|current.statements.iter().enumerate().find_map(|(statement,operation)| {
        let crate::mir::Statement::Assign(_,crate::mir::Rvalue::Admit {values,..})=operation else {return None};
        let crate::mir::Operand::Local(local)=values[1] else {return None};
        matches!(&body.locals[local].ty,hir::Type::Meaning {index,..} if program.tables.borrow().meanings[*index].label=="Maybe").then_some(((block,statement),values[1]))
    })).expect("original pattern-call supply has typed Maybe provenance");
    let (site,operand)=projection;
    let fuel=machine.charged();let strong=Rc::strong_count(wrapper);
    let meter=Rc::new(RunMeter::new(RunLimits::default()));
    let values=borrowed_values(program, wrapper.body, OperandUse { default: None, context: 0, block: site.0, before: site.1, operand, fields: vec![0] }, Some(value), &references, &meter).unwrap();
    let boxed=wrapper.captures.iter().find_map(|value|if let Value::Record(record)=value {Some(record)}else{None});
    if boxed.is_some_and(|record|record.fields.is_empty()) {assert!(values.is_empty(),"Nothing contributes no field source and is not an invalid reference");}
    else {
        assert!(!values.is_empty(),"Just constructor projects its actual captured callback");
        assert!(values.iter().all(|value|matches!(value,Value::Function(actual) if callbacks.iter().any(|callback|Rc::ptr_eq(actual,callback)))));
    }
        let used=meter.charges();let exact=RunLimits {nodes:used.nodes,edges:used.edges,members:used.members,work:used.work};
        borrowed_values(program, wrapper.body, OperandUse { default: None, context: 0, block: site.0, before: site.1, operand, fields: vec![0] }, Some(value), &references, &Rc::new(RunMeter::new(exact))).unwrap();
        for bound in [RunBound::Nodes,RunBound::Edges,RunBound::Work] {
            let mut limits=exact;match bound {RunBound::Nodes=>limits.nodes-=1,RunBound::Edges=>limits.edges-=1,RunBound::Work=>limits.work-=1,RunBound::Members=>unreachable!()}
            assert!(matches!(borrowed_values(program, wrapper.body, OperandUse { default: None, context: 0, block: site.0, before: site.1, operand, fields: vec![0] }, Some(value), &references, &Rc::new(RunMeter::new(limits))),Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound));
        }
    // The original Return-local query crosses a real Call.dest. Its full
    // result edge remains a separate requirement, not a borrowed alias.
    for (block,current) in body.blocks.iter().enumerate() {
        if matches!(current.terminator,crate::mir::Terminator::Return) {
            assert!(borrowed_values(program, wrapper.body, OperandUse { default: None, context: 0, block, before: current.statements.len(), operand: crate::mir::Operand::Local(0), fields: Vec::new() }, Some(value), &references, &Rc::new(RunMeter::new(RunLimits::default()))).unwrap().is_empty());
        }
    }
    if roots_count==1 {
        // Mechanical definition/CFG negatives, never compiled, admitted, or
        // executed. The genuine branch discovery assertions are above.
        use crate::mir::{Block,Operand,Rvalue,Statement,Terminator};
        let mut graph=program.clone();let node=body.node;
        let constant=graph.constants.iter().position(|value|matches!(value,Value::Int(7))).unwrap();
        let capture=wrapper.captures.iter().position(|value|matches!(value,Value::Function(_))).unwrap();
        let mut filled=wrapper.as_ref().clone();filled.filled=vec![Value::Function(Rc::clone(callbacks[0]))];
        let filled=Value::Function(Rc::new(filled));
        let reachable=[(wrapper.body,0),(wrapper.body,1)];
        for boundary in 0..4 {
            graph.bodies[wrapper.body].blocks=vec![
                Block {statements:vec![Statement::Assign(1,Rvalue::Use(Operand::Const(constant)))],nodes:vec![node;2],terminator:Terminator::Goto(1)},
                Block {statements:Vec::new(),nodes:vec![node],terminator:Terminator::Return},
                Block {statements:vec![Statement::Assign(1,Rvalue::Use(Operand::Capture(capture)))],nodes:vec![node;2],terminator:Terminator::Goto(1)},
            ];
            match boundary {
                0=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Assign(1,Rvalue::Use(Operand::Const(constant)))),
                1=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Enter {entry:usize::MAX,value:Operand::Local(1)}),
                2=>graph.bodies[wrapper.body].blocks[0].terminator=Terminator::Call {callee:crate::mir::Callee::Body(wrapper.body),args:Vec::new(),meanings:Vec::new(),dest:1,target:1},
                3=>graph.bodies[wrapper.body].blocks[1].statements.push(Statement::Assign(1,Rvalue::Admit {values:[Operand::Capture(capture),Operand::Const(constant)],spot:0})),
                _=>unreachable!(),
            }
            let before=graph.bodies[wrapper.body].blocks[1].statements.len();
            let sources=borrowed_values(&graph, wrapper.body, OperandUse { default: None, context: 0, block: 1, before, operand: Operand::Local(1), fields: Vec::new() }, Some(&filled), &reachable, &Rc::new(RunMeter::new(RunLimits::default())));
            if boundary==1 {assert!(matches!(sources,Err(RunError::InvalidReference {..})),"invalid Enter never resurrects a stale filled source");continue;}
            let sources=sources.unwrap();
            if boundary==0 {assert!(matches!(sources.as_slice(),[Value::Int(7)]),"last Assign replaces the initial filled source");}
            else {assert!(sources.is_empty(),"guard/call definitions and unreachable predecessors cannot resurrect a stale filled source: {boundary}");}
        }
    }
    assert_eq!(Rc::strong_count(wrapper),strong);assert_eq!(machine.charged(),fuel);
    }
    }
}

#[test]
fn created_admitted_returned_callables_reach_their_actual_host_context() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.commands("pub echo: a -> a").unwrap();
    let module=crate::parse::parse(crate::lex::lex("make = callback => { flag => { v = if flag { Just callback } else { Nothing }\nselected = v | { Just f => f, Nothing => callback }\nn: Integer = 7\nselected n } }\n(make (x => echo x), 7, \"s\")")).unwrap();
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
    let mut machine = Machine::new(None);
    let mut shapes = Vec::new();
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &compiled.program,
        |_, program, mapping| {
            shapes.resize_with(program.bodies.len(), || None);
            for (original, physical) in mapping.iter().enumerate() {
                if let Some(physical) = physical {
                    shapes[*physical] =
                        Some(Rc::clone(&compiled.shapes[original]));
                }
            }
            Ok::<_, crate::admission::PrepareError>(())
        },
    )
    .unwrap();
    let Outcome::Done(Ok(Value::Tuple(result))) = outcome else {
        panic!("original higher-order source")
    };
    let Value::Function(wrapper) = &result[0] else {
        panic!("actual source wrapper")
    };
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
        &result[0],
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
    let references = crate::admission::machine::program_references(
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
    let host = trace
        .calls
        .iter()
        .find(|call| {
            matches!(
                program.bodies[call.site.0].blocks[call.site.1].terminator,
                crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Host(_),
                    ..
                }
            )
        })
        .expect(
            "created/admitted/returned Value path reaches actual callback Host",
        );
    assert_ne!(host.site.0, wrapper.body);
    assert!(
        matches!(host.shape.parameters(),[hir::Type::Meaning {index,..}] if *index==integer)
    );
    assert!(
        matches!(host.shape.result(),hir::Type::Meaning {index,..} if *index==integer)
    );
    assert!(
        matches!(host.shape.witnesses(),[hir::Type::Meaning {index,..}] if *index==integer)
    );
    assert_eq!(machine.charged(), fuel);
}
