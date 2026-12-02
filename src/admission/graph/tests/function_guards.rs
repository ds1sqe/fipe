use super::super::*;
use super::support::*;
use crate::{
    admission::RunLimits, embed::Outcome, value::Closure, vm::Machine,
};
use alloc::boxed::Box;

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn repeated_function_guards_preserve_actual_bound_aliases_and_order() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("host", "pub arg: () -> Integer\npub recall: () -> a")
        .unwrap();
    declarations.module("methods", "pub type Positive: Integer where self > 0\npub type Small: Integer where self < 10\npub type M { pub n: Integer }\nimpl M { first: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer, second: (enabled: Bool) -> (callback: ((Small -> Integer) -> Integer)) -> (self: Self) -> Integer }").unwrap();
    let source = "use host\nuse methods\nget_first = m => m.first\nget_second = m => m.second\nfirst = get_first (methods.M 7)\nsecond = get_second (methods.M 7)\noriginal = fn => fn (host.arg ())\nid = value => value\nraw: (Integer -> Integer) -> Integer = id original\nfirst raw\nmiddle: (Integer -> Integer) -> Integer = host.recall ()\nwrapper = _ => { next = second middle\nTrue | next }\n";
    let factory = alloc::format!("{source}(wrapper, raw, middle, second)");
    let module = crate::parse::parse(crate::lex::lex(&factory)).unwrap();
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
    let mut outcome = crate::vm::retained::evaluate_prepared(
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
    let mut saved = None;
    let mut requests = Vec::new();
    let values = loop {
        match outcome {
            Outcome::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                let label =
                    machine.program().unwrap().tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                let reply = match label.as_str() {
                    "first" => {
                        let [Value::Function(value), _] = arguments.as_slice()
                        else {
                            panic!("original first argument");
                        };
                        assert_eq!(value.guards.len(), 1);
                        assert_eq!(value.guards[0].spot, 0);
                        saved = Some(Value::Function(Rc::clone(value)));
                        Value::Int(7)
                    }
                    "recall" => saved.as_ref().unwrap().clone(),
                    _ => panic!("factory only executes first/recall: {label}"),
                };
                requests.push(label);
                outcome = machine.reply(
                    &compiled.program,
                    crate::embed::Reply::Value(Ok(reply)),
                );
            }
            Outcome::Done(Ok(Value::Tuple(values))) => break values,
            other => panic!("original factory outcome: {other:?}"),
        }
    };
    assert_eq!(requests, ["first", "recall"]);
    let [Value::Function(wrapper), Value::Function(raw), Value::Function(middle), Value::Function(second)] =
        values.as_slice()
    else {
        panic!("original stored aliases");
    };
    let Value::Function(saved) = saved.as_ref().unwrap() else {
        unreachable!()
    };
    assert!(Rc::ptr_eq(saved, middle));
    assert!(!Rc::ptr_eq(raw, middle));
    assert_eq!(raw.body, middle.body);
    assert!(raw.guards.is_empty());
    assert_eq!(middle.guards.len(), 1);
    let program = machine.program().unwrap();
    assert_eq!(program.bodies[second.body].arity, 3);
    assert_eq!(second.filled.len(), 1);
    let selected = second
        .guards
        .iter()
        .filter(|guard| {
            guard.spot == 2
                && matches!(guard.predicate, hir::Predicate::Function { .. })
        })
        .collect::<Vec<_>>();
    assert_eq!(selected.len(), 1);
    let selected = selected[0];
    let raw_state = (raw.meanings.as_ptr(), raw.guards.as_ptr());
    let middle_state = (middle.meanings.as_ptr(), middle.guards.as_ptr());
    let second_state = (second.meanings.as_ptr(), second.guards.as_ptr());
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
    let mut first_copy = None;
    let mut captured = None;
    let mut published = None;
    let mut rebuilt = false;
    let mut order = Vec::new();
    let mut done = false;
    for _ in 0..10_000 {
        let stop = control.next_stop();
        let joined = control.program().unwrap();
        for frame in control.frames() {
            let crate::vm::Frame::Body(frame) = frame else {
                continue;
            };
            for value in &frame.locals {
                let Value::Function(binding) = value else {
                    continue;
                };
                let Some(layout) = &joined.bodies[binding.body].binding else {
                    continue;
                };
                if binding.captures.len() != 2 {
                    continue;
                }
                let Value::Function(private) =
                    &binding.captures[layout.callee_capture]
                else {
                    continue;
                };
                let Value::Function(argument) =
                    &binding.captures[1 - layout.callee_capture]
                else {
                    continue;
                };
                if argument.guards.len() == 2 && private.filled.len() == 1 {
                    let second = joined
                        .tables
                        .borrow()
                        .definitions
                        .iter()
                        .position(|definition| definition.label == "second")
                        .unwrap();
                    let (_, Value::Function(owner)) = control
                        .globals()
                        .find(|(index, _)| *index == second)
                        .unwrap()
                    else {
                        unreachable!()
                    };
                    if private.body != owner.body {
                        continue;
                    }
                    let remaining = owner
                        .guards
                        .iter()
                        .filter(|guard| {
                            guard.spot != 2
                                || !matches!(
                                    guard.predicate,
                                    hir::Predicate::Function { .. }
                                )
                        })
                        .collect::<Vec<_>>();
                    assert!(joined.bodies[frame.body].blocks.iter()
                        .flat_map(|block| &block.statements).any(|statement|
                            matches!(statement, crate::mir::Statement::Assign(_,
                                crate::mir::Rvalue::Closure {body, ..}) if *body == binding.body)),
                        "observe the actual wrapper's published binding and private call copy");
                    if private.guards.len() == remaining.len() {
                        for (guard, original) in
                            private.guards.iter().zip(remaining)
                        {
                            assert_eq!(guard.entry, original.entry);
                            assert_eq!(guard.spot, original.spot);
                            assert_eq!(guard.predicate, original.predicate);
                            assert!(Rc::ptr_eq(
                                &guard.witnesses,
                                &original.witnesses
                            ));
                        }
                        assert!(!Rc::ptr_eq(private, owner));
                        if published.is_none() {
                            published = Some(Rc::clone(binding));
                            captured = Some(Rc::clone(argument));
                        }
                    } else {
                        assert!(private.guards.is_empty());
                        let original: &Rc<Closure> = published.as_ref()
                            .expect("callback-only binding was published before Bool supply");
                        assert!(!Rc::ptr_eq(binding, original));
                        let Value::Function(previous) =
                            &original.captures[layout.callee_capture]
                        else {
                            unreachable!()
                        };
                        assert_eq!(previous.guards.len(), 1);
                        assert_eq!(previous.guards[0].spot, 1);
                        assert!(!Rc::ptr_eq(private, previous));
                        assert!(Rc::ptr_eq(
                            argument,
                            captured.as_ref().unwrap()
                        ));
                        rebuilt = true;
                    }
                }
            }
        }
        match stop {
            crate::vm::Stop::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                let label = joined.tables.borrow().declarations[declaration]
                    .label
                    .clone();
                let reply = match label.as_str() {
                    "first" => {
                        first_copy = Some(arguments[0].clone());
                        Value::Int(7)
                    }
                    "recall" => first_copy.as_ref().unwrap().clone(),
                    "second" => {
                        let [_, Value::Function(changed), _] =
                            arguments.as_slice()
                        else {
                            panic!("original second callback");
                        };
                        let Value::Function(previous) =
                            first_copy.as_ref().unwrap()
                        else {
                            unreachable!()
                        };
                        assert!(Rc::ptr_eq(
                            changed,
                            captured.as_ref().unwrap()
                        ));
                        assert!(!Rc::ptr_eq(changed, previous));
                        assert_eq!(previous.guards.len(), 1);
                        assert_eq!(changed.guards.len(), 2);
                        assert_eq!(
                            changed.guards[0].entry,
                            previous.guards[0].entry
                        );
                        assert_eq!(
                            changed.guards[0].predicate,
                            previous.guards[0].predicate
                        );
                        assert!(Rc::ptr_eq(
                            &changed.guards[0].witnesses,
                            &previous.guards[0].witnesses
                        ));
                        let second = joined
                            .tables
                            .borrow()
                            .definitions
                            .iter()
                            .position(|definition| definition.label == "second")
                            .unwrap();
                        let (_, Value::Function(owner)) = control
                            .globals()
                            .find(|(index, _)| *index == second)
                            .unwrap()
                        else {
                            unreachable!()
                        };
                        let selected = owner
                            .guards
                            .iter()
                            .find(|guard| {
                                guard.spot == 2
                                    && matches!(
                                        guard.predicate,
                                        hir::Predicate::Function { .. }
                                    )
                            })
                            .unwrap();
                        let hir::Predicate::Function { parameter, .. } =
                            &selected.predicate
                        else {
                            panic!("original Function contract");
                        };
                        assert_eq!(changed.guards[1].entry, selected.entry);
                        assert_eq!(&changed.guards[1].predicate, &**parameter);
                        assert!(Rc::ptr_eq(
                            &changed.guards[1].witnesses,
                            &selected.witnesses
                        ));
                        assert!(changed
                            .guards
                            .iter()
                            .all(|guard| guard.spot == 0));
                        Value::Int(7)
                    }
                    _ => panic!("no guarded callback is invoked: {label}"),
                };
                order.push(label);
                control.answer(crate::embed::Reply::Value(Ok(reply)));
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(Value::Int(7))));
                done = true;
                break;
            }
            crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => (),
            crate::vm::Stop::Request(_) => {
                panic!("original declared requests only")
            }
        }
    }
    assert!(done && published.is_some() && captured.is_some() && rebuilt);
    assert_eq!(order, ["first", "recall", "second"]);
    let fuel = machine.charged();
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
    let references = crate::admission::machine::program_references(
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
    let (body, capture) = program.bodies[wrapper.body]
        .blocks
        .iter()
        .find_map(|block| {
            block.statements.iter().enumerate().find_map(
                |(statement, value)| {
                    let crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Closure { body, captures, .. },
                    ) = value
                    else {
                        return None;
                    };
                    let binding = program.bodies[*body].binding.as_ref()?;
                    let (tuple, part) = admit_capture_projection(
                        block,
                        statement,
                        captures[binding.callee_capture],
                    )?;
                    assert_eq!(part, 0);
                    let capture = captures.iter().position(|capture| {
                        admit_capture_projection(block, statement, *capture)
                            == Some((tuple, 1))
                    })?;
                    Some((*body, capture))
                },
            )
        })
        .expect("actual nonprefix binding captures matching Admit Fields0/1");
    let context = trace
        .contexts
        .iter()
        .position(|context| context.body == body)
        .expect("actual binding entry");
    let (sources, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context,
                block: 0,
                before: 0,
                operand: crate::mir::Operand::Capture(capture),
                fields: Vec::new(),
            },
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(complete);
    let [ValueSource::View(index)] = sources.as_slice() else {
        panic!("actual rebuilt binding callback source");
    };
    let guarded = &trace.views[*index];
    assert!(
        matches!(guarded.source, ValueSource::Value(Value::Function(value))
        if Rc::ptr_eq(value, middle))
    );
    assert_eq!(guarded.guards.len(), 2);
    assert!(matches!(guarded.guards[0].root, GuardRoot::Retained(value)
        if core::ptr::eq(value, &raw const middle.guards[0])));
    assert!(guarded.guards[0].path.is_empty());
    assert_eq!(guarded.guards[0].spot, 0);
    assert!(matches!(guarded.guards[1].root, GuardRoot::Retained(value)
        if core::ptr::eq(value, selected)));
    assert_eq!(guarded.guards[1].path, [false]);
    assert_eq!(guarded.guards[1].spot, 0);
    for (guard, witness) in guarded
        .guards
        .iter()
        .zip([&middle.guards[0].witnesses, &selected.witnesses])
    {
        assert!(Rc::ptr_eq(
            &trace
                .guard_witnesses(
                    guard.root,
                    program,
                    &Rc::new(RunMeter::new(RunLimits::default()))
                )
                .unwrap(),
            witness
        ));
    }
    let binding = program.bodies[body].binding.as_ref().unwrap();
    let ValueSource::View(entered) = trace.contexts[context].origin.unwrap()
    else {
        panic!("actual rebuilt parent view");
    };
    let rebuilt = &trace.views[entered];
    assert_eq!(rebuilt.captures.len(), 1);
    assert_eq!(rebuilt.captures[0].0, binding.callee_capture);
    let ValueSource::Closure {
        context: creator,
        block,
        statement,
    } = rebuilt.source
    else {
        panic!("original emitted binding owner");
    };
    let crate::mir::Statement::Assign(
        _,
        crate::mir::Rvalue::Closure { captures, .. },
    ) = &program.bodies[trace.contexts[creator].body].blocks[block].statements
        [statement]
    else {
        unreachable!()
    };
    let original_callee = captures[binding.callee_capture];
    let original_argument = captures[capture];
    let query_meter = Rc::new(RunMeter::new(RunLimits::default()));
    let (before, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context: creator,
                block,
                before: statement,
                operand: original_callee,
                fields: Vec::new(),
            },
            &query_meter,
        )
        .unwrap();
    assert!(complete);
    let [ValueSource::View(before)] = before.as_slice() else {
        panic!("original private callee before Bool supply");
    };
    let original_guards = &trace.views[*before].guards;
    assert_eq!(original_guards.len(), 1);
    assert_eq!(original_guards[0].spot, 1);
    assert!(matches!(original_guards[0].root, GuardRoot::Retained(value)
        if core::ptr::eq(value, &raw const second.guards[0])));
    let (after, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context,
                block: 0,
                before: 0,
                operand: crate::mir::Operand::Capture(binding.callee_capture),
                fields: Vec::new(),
            },
            &query_meter,
        )
        .unwrap();
    assert!(complete);
    let [ValueSource::View(after)] = after.as_slice() else {
        panic!("rebuilt private callee after Bool supply");
    };
    assert_ne!(before, after);
    assert!(trace.views[*after].guards.is_empty());
    assert_eq!(trace.views[*before].guards.len(), 1);
    let (original, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context: creator,
                block,
                before: statement,
                operand: original_argument,
                fields: Vec::new(),
            },
            &query_meter,
        )
        .unwrap();
    assert!(complete);
    assert!(
        original == sources,
        "parent rebuild preserves transformed callback identity"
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
    assert_eq!((raw.meanings.as_ptr(), raw.guards.as_ptr()), raw_state);
    assert_eq!(
        (middle.meanings.as_ptr(), middle.guards.as_ptr()),
        middle_state
    );
    assert_eq!(
        (second.meanings.as_ptr(), second.guards.as_ptr()),
        second_state
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn emitted_unused_function_guards_validate_their_original_test_mapping() {
    emitted_guard_mapping(false);
}

#[test]
fn statically_resolved_unused_receiver_does_not_issue_a_guard() {
    emitted_guard_mapping(true);
}

fn emitted_guard_mapping(known_receiver: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("methods","pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }").unwrap();
    let source="use methods\nget = m => m.op\nwrapper = _ => { callable = get (methods.M 7)\ncallable (callback => 7) }\n";
    let source = if known_receiver {
        source.replace("get = m => m.op","get: methods.M -> ((methods.Positive -> Integer) -> Integer) -> Integer = m => m.op")
    } else {
        source.into()
    };
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
    let Value::Function(wrapper) = &values[0] else {
        unreachable!()
    };
    assert!(wrapper.guards.is_empty());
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
    let mut guarded = false;
    let mut tested = false;
    let mut done = false;
    let mut requests = 0;
    for _ in 0..10_000 {
        let stop = control.next_stop();
        let joined = control.program().unwrap();
        for frame in control.frames() {
            if let crate::vm::Frame::Body(frame) = frame {
                tested |= joined
                    .tests
                    .iter()
                    .flatten()
                    .any(|body| *body == frame.body);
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
                    "op"
                );
                guarded|=arguments.iter().any(|value|matches!(value,Value::Function(callback) if !callback.guards.is_empty()));
                requests += 1;
                control.answer(crate::embed::Reply::Value(Ok(Value::Int(7))));
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(Value::Int(7))));
                done = true;
                break;
            }
            crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
            crate::vm::Stop::Request(_) => {
                panic!("only op replies without invoking callback")
            }
        }
    }
    assert!(done&&guarded!=known_receiver&&!tested&&requests==1,"original unused callback: done={done} guarded={guarded} tested={tested} requests={requests}");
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
    let references = crate::admission::machine::program_references(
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
    if known_receiver {
        assert!(
            !trace.contexts.iter().any(|context| program
                .tests
                .iter()
                .flatten()
                .any(|body| *body == context.body)),
            "static proof does not execute the dormant predicate"
        );
        assert!(trace.calls.iter().any(|call|matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Host(index),..} if program.tables.borrow().declarations[index].label=="op")));
        assert_eq!(machine.charged(), fuel);
        return;
    }
    if !known_receiver {
        let call = trace
            .calls
            .iter()
            .find(|call| {
                matches!(
                    program.bodies[call.site.0].blocks[call.site.1].terminator,
                    crate::mir::Terminator::Call {
                        callee: crate::mir::Callee::Dispatch { .. },
                        ..
                    }
                )
            })
            .expect("actual dynamic get call");
        assert!(call.targets.is_empty());
        assert!(!call.results.is_empty()&&call.results.iter().all(|result|matches!(result,CallResult::View(index) if trace.views[*index].supplied==1)),"receiver-only supply completes a partial view, not a raw body return");
        let ready = call.complete;
        let context = call.context;
        let (returned, complete) = trace
            .return_sources(
                program,
                &references,
                context,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(!returned.is_empty());
        assert_eq!(complete,ready,"known get result must preserve unresolved receiver-source readiness");
        let full_call=trace.calls.iter().find(|call|call.site.0==wrapper.body&&call.targets.iter().any(|target|program.receiver_contexts.get(trace.contexts[*target].body).and_then(Option::as_ref).is_some_and(|context|context.input_contract.is_some()))).expect("known emitted callback is preflighted before full receiver entry");
        assert!(full_call
            .results
            .iter()
            .any(|result| matches!(result, CallResult::Body(_))));
        assert!(full_call.targets.iter().any(|target|trace.contexts[*target].arguments.iter().any(|argument|matches!(argument,Some(ArgumentSource::Sources(sources)) if sources.iter().any(|source|matches!(source,ValueSource::View(index) if !trace.views[*index].guards.is_empty()))))),"entered receiver retains the actual transformed callback source");
    }
    let tables = program.tables.borrow();
    let mut selected = None;
    for guard in trace.views.iter().flat_map(|view| &view.guards) {
        if !matches!(
            guard.root,
            GuardRoot::Receiver { .. } | GuardRoot::Dispatched { .. }
        ) {
            continue;
        }
        let predicate = Trace::guard_predicate(
            guard.root,
            &guard.path,
            &tables,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
        let witnesses = trace
            .guard_witnesses(
                guard.root,
                program,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        crate::admission::machine::test_contexts(
            program,
            &shapes,
            (Trace::guard_entry(guard.root), predicate, &witnesses),
            crate::admission::machine::TestReach::References,
            &Rc::new(RunMeter::new(RunLimits::default())),
            |body, _, _| {
                selected =
                    program.tests.iter().position(|test| *test == Some(body));
                Ok(())
            },
        )
        .unwrap();
    }
    let index=selected.unwrap_or_else(||{let get=tables.definitions.iter().position(|definition|definition.label=="get").and_then(|index|program.definitions[index]);let views=trace.views.iter().take(32).map(|view|(trace.view_body(view,program).unwrap(),view.supplied,view.guards.iter().map(|guard|(match guard.root {GuardRoot::Retained(_)=>"retained",GuardRoot::Entry {..}=>"entry",GuardRoot::Receiver {..}=>"receiver",GuardRoot::Dispatched {..}=>"dispatch"},guard.spot)).collect::<Vec<_>>())).collect::<Vec<_>>();panic!("emitted receiver missing known={known_receiver} get={:?} wrapper={:?} views(body,supplied,guards)={views:?}",get.map(|body|&program.bodies[body].blocks),program.bodies[wrapper.body].blocks)});
    assert!(!trace.contexts.iter().any(|context|program.tests[index]==Some(context.body)),"dormant Function template is reference-validated without executable Test reach");
    drop(tables);
    let mut malformed = program.clone();
    malformed.tests[index] = None;
    let mut trial = InputRoots::collect(
        &values[0],
        &expected,
        &malformed.tables.borrow(),
        &prelude,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    trial
        .closure_parts(
            &malformed,
            &shapes,
            &prelude,
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    trial.callables.truncate(1);
    let result = trial.calls(
        &malformed,
        &shapes,
        &references,
        &machine,
        &Rc::new(RunMeter::new(RunLimits::default())),
    );
    let outcome = result.as_ref().map(|trace| {
        (trace.contexts.len(), trace.calls.len(), trace.views.len())
    });
    assert!(matches!(&result,Err(RunError::InvalidInputReference {..})),"original emitted guard mapping must fail before execution; foreign Global reports InvalidReference; actual={outcome:?}");
    assert_eq!(machine.charged(), fuel);
}
