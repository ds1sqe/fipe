use super::super::*;
use crate::{
    admission::{producer::Executable, Limits, ProducerLimits, RunLimits},
    embed::Outcome,
    vm::Machine,
};

#[test]
fn prepared_result_tuple_retains_the_actual_emitted_callback_graph() {
    prepared_result_callback(0);
}

#[test]
fn prepared_result_record_retains_the_actual_emitted_callback_graph() {
    prepared_result_callback(1);
}

#[test]
fn prepared_result_variants_keep_correlated_callback_field_types() {
    prepared_result_callback(2);
}

#[test]
fn prepared_result_recursive_constructor_sources_retain_known_callbacks() {
    prepared_result_callback(3);
}

#[test]
fn prepared_result_array_retains_actual_callback_elements() {
    prepared_result_callback(4);
}

#[test]
fn prepared_result_vector_uses_actual_unknown_length_elements() {
    prepared_result_callback(5);
}

#[test]
fn prepared_result_packed_retains_actual_callback_payload() {
    prepared_result_callback(6);
}

#[test]
fn prepared_result_outcome_wrap_retains_actual_callback_field() {
    prepared_result_callback(7);
}

fn prepared_result_callback(layout: usize) {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let mut source = crate::admission::producer::CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let tail = match layout {
        0 => "(callback, ())",
        1 => "type Holder<T> { callback: T }\n(Holder callback, ())",
        2 => "type Choice { Pick(callback: () -> Integer), Other(n: Integer) }\nwrap: Bool -> Choice = flag => if flag { Pick callback } else { Other 7 }\n((True | wrap), (False | wrap), ())",
        3 => "type Node { End(callback: () -> Integer), Next(child: Node) }\nmake: Bool -> Node = flag => if flag { End callback } else { Next (True | make) }\n((False | make), ())",
        4 => "([callback], ())",
        5 => "make: () -> Vec<() -> Integer> = _ => [callback]\n((make ()), ())",
        6 => "inject: ((() -> Integer) | ()) -> ((() -> Integer) | ()) = value => value\n((inject callback), ())",
        7 => "((Just () |: (_ => callback)), ())",
        _ => unreachable!(),
    };
    let text = alloc::format!(
        "use host\ncallback: () -> Integer = _ => host.echo 7\n{tail}"
    );
    let Outcome::Done(report) = source.line(&text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let mut control = Machine::new(None);
    let Outcome::Done(Ok(Value::Tuple(values))) = control.run(&code.0.program)
    else {
        panic!("original main returns a callback without calling host code");
    };
    assert!(matches!(values.last(), Some(Value::Unit)));
    if layout == 2 {
        assert!(
            matches!((&values[0], &values[1]), (Value::Record(left), Value::Record(right))
            if left.meaning == right.meaning && left.constructor != right.constructor
                && matches!(left.fields.as_slice(), [Value::Function(_)])
                && matches!(right.fields.as_slice(), [Value::Int(7)])),
            "original variant constructors have distinct actual field domains"
        );
    }
    if layout == 4 || layout == 5 {
        assert!(
            matches!(&values[0], Value::Seq(elements)
            if matches!(elements.as_slice(), [Value::Function(_)])),
            "original sequence has one actual callable element"
        );
    }
    if layout == 6 {
        assert!(matches!(&values[0], Value::Packed(packed)
            if matches!(packed.source_type(), hir::Type::Function {..})
                && matches!(packed.value(), Value::Function(_))),
            "original immutable Packed schema describes its actual callable payload");
    }
    let machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    let definition = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "callback")
        .unwrap();
    let body = program.definitions[definition].unwrap();
    let mut actual = 0;
    crate::vm::retained::visit_values(
        &Value::Tuple(Rc::clone(&values)),
        &setup,
        |value| {
            if let Value::Function(callback) = value {
                if control.program().unwrap().bodies[callback.body].node
                    == program.bodies[body].node
                {
                    actual += 1;
                }
            }
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(
        actual, 1,
        "original returned structure actually contains this callback body"
    );
    assert!(matches!(&program.bodies[program.main].locals[0].ty,
        hir::Type::Tuple(parts) if parts.len() == (if layout == 2 {3} else {2})
            && matches!(parts.last(), Some(hir::Type::Unit))));
    if layout == 1 {
        assert!(
            matches!(&program.bodies[program.main].locals[0].ty,
            hir::Type::Tuple(parts) if matches!(&parts[0], hir::Type::Meaning {arguments, ..}
                if matches!(arguments.as_slice(), [hir::Type::Function {..}]))),
            "generic type argument is not itself a runtime field"
        );
    }
    if layout == 4 {
        assert!(matches!(&program.bodies[program.main].locals[0].ty,
            hir::Type::Tuple(parts) if matches!(&parts[0], hir::Type::Array {element, ..}
                if matches!(&**element, hir::Type::Function {..}))));
    }
    if layout == 5 {
        assert!(
            matches!(&program.bodies[program.main].locals[0].ty,
            hir::Type::Tuple(parts) if matches!(&parts[0], hir::Type::Meaning {index, arguments}
                if Some(*index) == prepared.prelude().vec && matches!(arguments.as_slice(), [hir::Type::Function {..}]))),
            "vector type gives an element schema, not an instance count"
        );
    }
    if layout == 7 {
        assert!(program.bodies.iter().any(|body| body.blocks.iter().any(|block|
            block.statements.iter().any(|statement| matches!(statement,
                crate::mir::Statement::Assign(_, crate::mir::Rvalue::Wrap {meaning, constructor: 0, ..})
                    if Some(*meaning) == prepared.prelude().maybe)))),
            "original outcome rebuild emits the one-field Wrap route");
    }
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    assert!(references.iter().any(|(current, _)| *current == body));
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let proof = Rc::new(RunMeter::new(RunLimits::default()));
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &proof)
        .unwrap();
    assert!(trace.contexts.iter().any(|context| context.body == body),
        "typed returned structure retains its actual emitted callback as a code root");
    assert!(
        trace
            .contexts
            .iter()
            .filter(|context| context.body == body)
            .all(|context| context.entered_by.is_none()),
        "returning a callable retains requirements without entering its body"
    );
    assert!(trace
        .calls
        .iter()
        .any(|call| call.site.0 == body && call.complete));
    let used = proof.charges();
    drop(trace);
    for limits in [
        RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        },
        RunLimits {
            nodes: 0,
            ..RunLimits::default()
        },
        RunLimits {
            edges: 0,
            ..RunLimits::default()
        },
        RunLimits {
            work: 0,
            ..RunLimits::default()
        },
        RunLimits {
            nodes: used.nodes - 1,
            ..RunLimits::default()
        },
        RunLimits {
            edges: used.edges - 1,
            ..RunLimits::default()
        },
        RunLimits {
            work: used.work - 1,
            ..RunLimits::default()
        },
    ] {
        let exact = limits.nodes == used.nodes
            && limits.edges == used.edges
            && limits.work == used.work;
        let result = roots.calls_prepared(
            &prepared,
            &references,
            &machine,
            &Rc::new(RunMeter::new(limits)),
        );
        if exact {
            assert!(result.is_ok());
        } else {
            assert!(matches!(result, Err(RunError::LimitExceeded { .. })));
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn emitted_nested_packs_preserve_links_and_reject_wrong_known_layers() {
    let text = "make: a -> () -> (a | ()) = value => { saved: (a | ()) = value\n_ => saved }\n((make 7), (make \"s\"))";
    let code = Executable::check_source(
        text,
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut control = Machine::new(None);
    let Outcome::Done(Ok(Value::Tuple(values))) = control.run(&code.0.program)
    else {
        panic!("original factory values");
    };
    let mut payloads = Vec::new();
    for value in values.iter() {
        let Value::Function(closure) = value else {
            panic!("actual retained factory function");
        };
        let packed = closure
            .captures
            .iter()
            .find_map(|value| {
                if let Value::Packed(packed) = value {
                    Some(packed)
                } else {
                    None
                }
            })
            .expect("original saved Packed capture");
        payloads.push(packed);
    }
    assert_eq!(payloads.len(), 2);
    let machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &setup)
        .unwrap();
    let mut layers = Vec::new();
    for (context, parent) in trace.contexts.iter().enumerate() {
        for (block, body) in
            program.bodies[parent.body].blocks.iter().enumerate()
        {
            for (statement, value) in body.statements.iter().enumerate() {
                if !matches!(
                    value,
                    crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Pack { .. }
                    )
                ) {
                    continue;
                }
                layers.push(ValueSource::Aggregate {
                    kind: AggregateKind::Pack,
                    context,
                    block,
                    statement,
                });
            }
        }
    }
    let wrong = Value::Unit;
    for (index, payload) in payloads.iter().enumerate() {
        let source = payload.target_type();
        assert!(trace
            .packed_payload_link(
                program,
                source,
                ValueSource::Value(&Value::Packed(Rc::clone(payload))),
                true,
                &setup
            )
            .unwrap());
        let wrong_layer = &payloads[1 - index];
        assert!(!trace
            .packed_payload_link(
                program,
                source,
                ValueSource::Value(&Value::Packed(Rc::clone(wrong_layer))),
                true,
                &setup
            )
            .unwrap());
        assert!(!trace
            .packed_payload_link(
                program,
                source,
                ValueSource::Value(&wrong),
                true,
                &setup
            )
            .unwrap());
        assert!(
            layers.iter().any(|layer| trace
                .packed_payload_link(program, source, *layer, true, &setup)
                .unwrap()),
            "an actual emitted target links to this source schema"
        );
        assert!(
            layers.iter().any(|layer| !trace
                .packed_payload_link(program, source, *layer, true, &setup)
                .unwrap()),
            "another genuine creator schema cannot substitute for this layer"
        );
    }
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn emitted_pack_switch_keys_keep_unresolved_creator_tags_pending() {
    for applied in [false, true] {
        let tail = if applied { "make 7" } else { "(make, ())" };
        let text = alloc::format!("make: a -> () -> (a | ()) = value => {{ saved: (a | ()) = value\n_ => saved }}\n{tail}");
        let code = Executable::check_source(
            &text,
            crate::decl::Declarations::new(),
            Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut control = Machine::new(None);
        let original = control.run(&code.0.program);
        assert!(
            matches!(
                original,
                Outcome::Done(Ok(Value::Function(_) | Value::Tuple(_)))
            ),
            "original generic factory result applied={applied}: {original:?}"
        );
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::admission::machine::prepare_program(
            &machine,
            &code,
            &[],
            None,
            true,
            &setup,
        )
        .unwrap();
        let program = prepared.program();
        let references =
            crate::admission::machine::program_generation_references(
                program,
                prepared.shapes(),
                &[program.main],
                crate::admission::machine::ReferenceOrigins::Bodies(
                    prepared.owners(),
                ),
                &code.0.catalog,
                &setup,
            )
            .unwrap();
        let roots = InputRoots {
            callables: Vec::new(),
        };
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, &setup)
            .unwrap();
        let mut observed = false;
        for context in &trace.contexts {
            for (block, current) in
                program.bodies[context.body].blocks.iter().enumerate()
            {
                for (statement, value) in current.statements.iter().enumerate()
                {
                    if !matches!(
                        value,
                        crate::mir::Statement::Assign(
                            _,
                            crate::mir::Rvalue::Pack {
                                tag: hir::Type::Parameter(_),
                                ..
                            }
                        )
                    ) {
                        continue;
                    }
                    let key = crate::admission::machine::switch_aggregate_key(
                        program,
                        prepared.shapes(),
                        (context.body, block, statement),
                        &context.meanings.0,
                        &setup,
                    )
                    .unwrap();
                    if applied {
                        let integer = prepared.prelude().integer.expect("the actual Integer literal has its checked Prelude meaning");
                        if key == Some(integer) {
                            observed = true;
                        }
                    } else {
                        assert!(key.is_none(), "an unresolved creator tag can still become a nominal source");
                        observed = true;
                    }
                }
            }
        }
        assert!(observed, "actual emitted generic Pack creator context");
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }
}

#[test]
fn prepared_zero_repeat_keeps_function_schema_free_of_phantom_code() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub echo: Integer -> Integer")
        .unwrap();
    let text = "use host\ntype Empty { callbacks: [Maybe<() -> Integer>; 0] }\n(Empty, ())";
    let code = Executable::check_source(
        text,
        declarations,
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut control = Machine::new(None);
    let Outcome::Done(Ok(Value::Tuple(values))) = control.run(&code.0.program)
    else {
        panic!("original zero-repeat result");
    };
    assert!(
        matches!(&values[0], Value::Record(record) if matches!(record.fields.as_slice(),
        [Value::Seq(elements)] if elements.is_empty())),
        "the original stored result has no function values"
    );
    let machine = Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = crate::admission::machine::prepare_program(
        &machine,
        &code,
        &[],
        None,
        true,
        &setup,
    )
    .unwrap();
    let program = prepared.program();
    assert!(
        program
            .bodies
            .iter()
            .any(|body| body.blocks.iter().any(|block| block
                .statements
                .iter()
                .any(|statement| matches!(
                    statement,
                    crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Repeat {
                            length: crate::mir::Length::Fixed(0),
                            ..
                        }
                    )
                )))),
        "actual compiler-emitted zero-repeat route"
    );
    let references = crate::admission::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admission::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let roots = InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &machine, &setup)
        .unwrap();
    assert!(!trace.calls.iter().any(|call| matches!(&program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(_), ..})),
        "a function element schema and zero repetitions do not identify callback code");
    assert!(machine.program().is_none());
    assert_eq!(machine.charged(), 0);
}

#[test]
fn prepared_return_roots_preserve_partial_and_excess_completion() {
    for partial in [true, false] {
        let text = if partial {
            "hold: Integer -> Integer -> Integer = left right => right\napply: (Integer -> Integer -> Integer) -> Integer -> (Integer -> Integer) = fn x => fn x\nwrapper: () -> (Integer -> Integer) = _ => apply hold 7\nwrapper ()"
        } else {
            "k: U8 -> U8 -> U8 = x => (y => y)\napply2 = g a b => g a b\nwrapper: U8 -> U8 = n => apply2 k 1 n\nwrapper 7"
        };
        let code = Executable::check_source(
            text,
            crate::decl::Declarations::new(),
            Vec::new(),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut control = Machine::new(None);
        let Outcome::Done(Ok(value)) = control.run(&code.0.program) else {
            panic!("original pure application control");
        };
        if partial {
            let Value::Function(value) = value else {
                panic!("original dynamic partial returns a callable");
            };
            assert_eq!(control.program().unwrap().bodies[value.body].arity, 2);
            assert!(matches!(value.filled.as_slice(), [Value::Int(7)]));
        } else {
            assert!(matches!(value, Value::Int(7)));
        }
        let machine = Machine::new(None);
        let setup = Rc::new(RunMeter::new(RunLimits::default()));
        let prepared = crate::admission::machine::prepare_program(
            &machine,
            &code,
            &[],
            None,
            true,
            &setup,
        )
        .unwrap();
        let program = prepared.program();
        let definition = |name| {
            program
                .tables
                .borrow()
                .definitions
                .iter()
                .position(|definition| definition.label == name)
                .and_then(|index| program.definitions[index])
                .unwrap()
        };
        let apply = definition(if partial { "apply" } else { "apply2" });
        let first = definition(if partial { "hold" } else { "k" });
        let references =
            crate::admission::machine::program_generation_references(
                program,
                prepared.shapes(),
                &[program.main],
                crate::admission::machine::ReferenceOrigins::Bodies(
                    prepared.owners(),
                ),
                &code.0.catalog,
                &setup,
            )
            .unwrap();
        let roots = InputRoots {
            callables: Vec::new(),
        };
        let trace = roots
            .calls_prepared(&prepared, &references, &machine, &setup)
            .unwrap();
        let call = trace
            .calls
            .iter()
            .find(|call| {
                call.site.0 == apply
                    && matches!(
                        program.bodies[call.site.0].blocks[call.site.1]
                            .terminator,
                        crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Value(_),
                            ..
                        }
                    )
            })
            .expect("original dynamic application site");
        assert!(call.complete);
        assert!(!call.results.is_empty());
        if partial {
            assert!(
                call.targets.is_empty(),
                "retaining partial code is not executing its raw body"
            );
            assert!(call.results.iter().all(|result| matches!(result, CallResult::View(index)
                if trace.views[*index].supplied == 1 && trace.view_body(&trace.views[*index], program).unwrap() == first)));
            assert!(
                trace.contexts.iter().any(|context| context.body == first),
                "retained code remains a requirement"
            );
        } else {
            assert!(call
                .targets
                .iter()
                .any(|target| trace.contexts[*target].body == first));
            assert!(call.results.iter().all(|result| matches!(result,
                CallResult::Body(target) if trace.contexts[*target].body != first)),
                "the intermediate callable return is not the completed excess-call result");
        }
        assert!(machine.program().is_none());
        assert_eq!(machine.charged(), 0);
    }
}
