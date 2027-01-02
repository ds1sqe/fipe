use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, embed::Outcome, vm::Machine};
use alloc::{boxed::Box, vec};

#[test]
fn dynamic_partial_completed_result_is_a_view_before_the_host_reply() {
    completed_callable_result_before_host_reply(false);
}

#[test]
fn beyond_body_guards_follow_the_completed_returned_callable() {
    completed_callable_result_before_host_reply(true);
}

fn completed_callable_result_before_host_reply(beyond: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host","pub items: () -> Vec<Integer>\npub after: () -> Integer\npub relay: a -> a").unwrap();
    let source="use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\nkeep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()\napply_one = fn x y => {\n partial = fn x\n next = host.relay partial\n next y\n}\ngo = xs => apply_one keep 7 xs\n";
    let source = if beyond {
        source.replace("keep: Ord a => Integer -> Sorted<a> -> Integer = n xs => host.after ()","keep: Ord a => () -> Sorted<a> -> Integer = _ => { result = xs => host.after ()\nresult }").replace("apply_one keep 7 xs","apply_one keep () xs")
    } else {
        source.into()
    };
    let (machine,values,shapes)=stored_callback_fixture(&alloc::format!("{source}wrapper: Vec<Integer> -> Integer = xs => go xs\n(wrapper, 7, \"s\")"),&declarations);
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}go (host.items ())"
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
    let mut outcome = control.run(&executed);
    let mut order = Vec::new();
    loop {
        match outcome {
            Outcome::Request(crate::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) => {
                let label =
                    control.program().unwrap().tables.borrow().declarations
                        [declaration]
                        .label
                        .clone();
                order.push(label.clone());
                let value = match label.as_str() {
                    "items" => {
                        assert!(matches!(arguments.as_slice(), [Value::Unit]));
                        Value::Seq(Rc::new(vec![Value::Int(1), Value::Int(2)]))
                    }
                    "relay" => {
                        let [Value::Function(partial)] = arguments.as_slice()
                        else {
                            panic!("actual dynamic partial at relay")
                        };
                        assert_eq!(
                            control.program().unwrap().bodies[partial.body]
                                .arity,
                            if beyond { 1 } else { 2 }
                        );
                        if beyond {
                            assert!(partial.filled.is_empty());
                        } else {
                            assert!(matches!(
                                partial.filled.as_slice(),
                                [Value::Int(7)]
                            ));
                        }
                        assert!(partial
                            .guards
                            .iter()
                            .any(|guard| guard.spot == usize::from(!beyond)));
                        arguments[0].clone()
                    }
                    "after" => {
                        assert!(matches!(arguments.as_slice(), [Value::Unit]));
                        Value::Int(7)
                    }
                    _ => panic!("unexpected original host call"),
                };
                outcome = control
                    .reply(&executed, crate::embed::Reply::Value(Ok(value)));
            }
            Outcome::Done(result) => {
                assert!(matches!(result, Ok(Value::Int(7))));
                break;
            }
            Outcome::Request(_) => panic!("only declared source requests"),
        }
    }
    assert_eq!(order, ["items", "relay", "after"]);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let apply = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "apply_one")
        .unwrap();
    let apply = program.definitions[apply].unwrap();
    assert_eq!(program.bodies[apply].arity, 3);
    assert!(!program.bodies[apply]
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .any(|statement| matches!(
            statement,
            crate::mir::Statement::Assign(
                _,
                crate::mir::Rvalue::Closure { .. }
            )
        )));
    let (partial_block, _) = program.bodies[apply]
        .blocks
        .iter()
        .enumerate()
        .find(|(_, block)| {
            block.nodes.last().is_some_and(|node| {
                source.get(
                    tables.nodes[*node].span.start
                        ..tables.nodes[*node].span.end,
                ) == Some("fn x")
            })
        })
        .unwrap();
    let block = &program.bodies[apply].blocks[partial_block];
    let crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Value(_),
        args,
        dest,
        ..
    } = &block.terminator
    else {
        panic!("original dynamic fn x")
    };
    assert_eq!(args.len(), 1);
    assert!(matches!(
        program.bodies[apply].locals[*dest].ty,
        hir::Type::Function { .. }
    ));
    let hir::Kind::Call { open, .. } =
        &tables.nodes[*block.nodes.last().unwrap()].kind
    else {
        panic!("original closed supply")
    };
    assert!(open.is_empty());
    let expected = hir::Type::Function {
        parameter: Box::new(hir::Type::Meaning {
            index: prelude.vec.unwrap(),
            arguments: vec![hir::Type::Meaning {
                index: prelude.integer.unwrap(),
                arguments: Vec::new(),
            }],
        }),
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
    let call = trace
        .calls
        .iter()
        .find(|call| call.site == (apply, partial_block))
        .expect("actual supplied call context");
    assert_eq!(call.targets.is_empty(), !beyond);
    let partial_view = call
        .results
        .iter()
        .find_map(|result| {
            if let CallResult::View(index) = result {
                Some(*index)
            } else {
                None
            }
        })
        .expect("completed underapplication returns a view before relay reply");
    assert!(
        call.results
            .iter()
            .all(|result| matches!(result, CallResult::View(_))),
        "retained code reach must not manufacture an entered body's return"
    );
    let context = call.context;
    assert_eq!(trace.views[partial_view].supplied, usize::from(!beyond));
    assert_eq!(
        trace.views[partial_view].arguments.len(),
        usize::from(!beyond)
    );
    assert!(
        trace.views[partial_view]
            .guards
            .iter()
            .any(|guard| guard.spot == usize::from(!beyond)),
        "returned or partial callable retains its deferred argument guard"
    );
    let crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Value(callee),
        ..
    } = program.bodies[apply].blocks[partial_block].terminator
    else {
        unreachable!()
    };
    let (sources, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context,
                block: partial_block,
                before: program.bodies[apply].blocks[partial_block]
                    .statements
                    .len(),
                operand: callee,
                fields: Vec::new(),
            },
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(complete);
    let [ValueSource::View(before)] = sources.as_slice() else {
        panic!("one original guarded callable before supply")
    };
    assert_eq!(
        trace.views[*before].guards.len(),
        trace.views[partial_view].guards.len()
    );
    for (a, b) in trace.views[*before]
        .guards
        .iter()
        .zip(&trace.views[partial_view].guards)
    {
        let mut expected = a
            .copied(&Rc::new(RunMeter::new(RunLimits::default())))
            .unwrap();
        if beyond {
            expected.spot -= 1;
        }
        assert!(expected.same(b,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap(),"completed callable preserves ordered entry/path and witness owner, rebasing only beyond-body spots");
        let witnesses = trace
            .guard_witnesses(
                b.root,
                program,
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(witnesses.iter().any(|(_,meaning)|matches!(meaning.as_type(),hir::Type::Meaning {index,arguments} if Some(*index)==prelude.integer&&arguments.is_empty())),"original creator witness remains Integer after scalar supply");
    }
    trace
        .calls
        .iter_mut()
        .find(|call| {
            call.context == context && call.site == (apply, partial_block)
        })
        .unwrap()
        .complete = false;
    let crate::mir::Terminator::Call { dest, target, .. } =
        program.bodies[apply].blocks[partial_block].terminator
    else {
        unreachable!()
    };
    let (known, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context,
                block: target,
                before: 0,
                operand: crate::mir::Operand::Local(dest),
                fields: Vec::new(),
            },
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(!complete&&known.contains(&ValueSource::View(partial_view)),"known completed alternatives cannot erase an unresolved return or guard-transform obligation");
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn excess_application_exposes_only_the_final_body_result() {
    excess_application_result(false);
}

#[test]
fn filled_outer_and_returned_callables_keep_distinct_remainder_and_guard_offsets(
) {
    excess_application_result(true);
}

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn excess_application_result(filled: bool) {
    let source = if filled {
        "identity_tail: Integer -> U8 -> U8 = a b => b\npartial_inner: (Integer -> U8 -> U8) -> Integer -> U8 -> U8 = fn x => fn x\npartial_outer: (Integer -> () -> U8 -> U8) -> Integer -> () -> U8 -> U8 = fn x => fn x\nk: Integer -> () -> U8 -> U8 = seed _ => partial_inner identity_tail seed\nouter = partial_outer k 7\nid = x => x\napply2 = g a b => g a b\nwrapper = n => apply2 (id outer) () n\n"
    } else {
        "k: U8 -> U8 -> U8 = x => (y => y)\napply2 = g a b => g a b\nwrapper: U8 -> U8 = n => apply2 k 1 n\n"
    };
    let declarations = crate::decl::Declarations::new();
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{source}(wrapper, 7, \"s\")"),
        &declarations,
    );
    let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
        "{source}wrapper 7"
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
    assert!(matches!(
        control.run(&executed),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    if filled {
        let staged_source = source.replace(
            "apply2 = g a b => g a b",
            "apply2 = g a b => { returned = g a\nreturned b }",
        );
        let staged_module = crate::parse::parse(crate::lex::lex(
            &alloc::format!("{staged_source}wrapper 7"),
        ))
        .unwrap();
        let staged_unit = crate::check::check(
            &staged_module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let staged = crate::check::program(&staged_unit);
        let mut staged_control = Machine::new(None);
        assert!(matches!(
            staged_control.run(&staged),
            Outcome::Done(Ok(Value::Int(7)))
        ));
        let mut stepped = Machine::new(None);
        stepped.begin(&staged);
        let mut outer = false;
        let mut returned = false;
        let mut done = false;
        let mut observed = Vec::new();
        let mut outer_guard = None;
        for _ in 0..10_000 {
            let stop = stepped.next_stop();
            let joined = stepped.program().unwrap();
            let tables = joined.tables.borrow();
            let body = |name| {
                tables
                    .definitions
                    .iter()
                    .position(|definition| definition.label == name)
                    .and_then(|index| joined.definitions[index])
                    .unwrap()
            };
            let first = body("k");
            let last = body("identity_tail");
            let mut observe = |value: &Value| {
                if let Value::Function(closure) = value {
                    let layout = (
                        closure.body,
                        joined.bodies[closure.body].arity,
                        closure.filled.len(),
                        closure
                            .guards
                            .iter()
                            .map(|guard| (guard.entry, guard.spot))
                            .collect::<Vec<_>>(),
                    );
                    if observed.len() < 32 && !observed.contains(&layout) {
                        observed.push(layout);
                    }
                    if closure.body == first {
                        assert_eq!(joined.bodies[first].arity, 2);
                        if matches!(closure.filled.as_slice(), [Value::Int(7)])
                        {
                            if let Some(guard) = closure
                                .guards
                                .iter()
                                .find(|guard| guard.spot == 2)
                            {
                                outer = true;
                                outer_guard = Some(guard.clone());
                            }
                        }
                    }
                    if closure.body == last {
                        assert_eq!(joined.bodies[last].arity, 2);
                        if matches!(closure.filled.as_slice(), [Value::Int(7)])
                        {
                            if let (Some(before), Some(after)) =
                                (&outer_guard, closure.guards.last())
                            {
                                if after.entry == before.entry
                                    && after.spot == 1
                                    && Rc::ptr_eq(
                                        &after.witnesses,
                                        &before.witnesses,
                                    )
                                {
                                    returned = true;
                                }
                            }
                        }
                    }
                }
            };
            for frame in stepped.frames() {
                if let crate::vm::Frame::Body(frame) = frame {
                    for value in &frame.locals {
                        observe(value);
                    }
                }
            }
            if let crate::vm::Stop::After(_, value) = &stop {
                observe(value);
            }
            match stop {
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
                crate::vm::Stop::Request(_) => {
                    panic!("original pure offset source")
                }
            }
        }
        assert!(done&&outer&&returned,"original runtime independently filled layout: done={done} outer={outer} returned={returned} observed(body,arity,filled,guards)={observed:?}");
        assert_eq!(stepped.charged(), staged_control.charged());
    }
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let definition = |name| {
        tables
            .definitions
            .iter()
            .position(|definition| definition.label == name)
            .and_then(|index| program.definitions[index])
            .unwrap()
    };
    let apply = definition("apply2");
    let first = definition("k");
    assert_eq!(program.bodies[first].arity, if filled { 2 } else { 1 });
    if filled {
        let outer = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "outer")
            .unwrap();
        let (global, value) = machine
            .globals()
            .find(|(index, _)| *index == outer)
            .expect("original initialized outer global");
        assert_eq!(global, outer);
        let Value::Function(closure) = value else {
            panic!("original outer value")
        };
        assert_eq!(closure.body, first);
        assert!(matches!(closure.filled.as_slice(), [Value::Int(7)]));
        let lookup = Rc::new(RunMeter::new(RunLimits {
            work: 1,
            ..RunLimits::default()
        }));
        assert!(core::ptr::eq(
            crate::admit::machine::known_global(
                &machine, program, outer, &lookup
            )
            .unwrap()
            .unwrap(),
            value
        ));
        assert_eq!(lookup.charges().work, 1);
        assert!(matches!(
            crate::admit::machine::known_global(
                &machine,
                program,
                outer,
                &Rc::new(RunMeter::new(RunLimits {
                    work: 0,
                    ..RunLimits::default()
                }))
            ),
            Err(RunError::LimitExceeded {
                bound: RunBound::Work,
                ..
            })
        ));
        let unset = tables
            .definitions
            .iter()
            .position(|definition| definition.label == "k")
            .unwrap();
        assert!(crate::admit::machine::known_global(&machine,program,unset,&Rc::new(RunMeter::new(RunLimits::default()))).unwrap().is_none(),"a callable definition has no initialized stored global; do not run it");
        let other = program.clone();
        assert!(matches!(crate::admit::machine::known_global(&machine,&other,outer,&Rc::new(RunMeter::new(RunLimits::default()))),Err(RunError::InvalidReference {..})),"shared tables alone do not establish unchanged physical program provenance");
        let Value::Function(wrapper) = &values[0] else {
            unreachable!()
        };
        let identity = definition("id");
        let (dest, target) = program.bodies[wrapper.body]
            .blocks
            .iter()
            .find_map(|block| {
                let local = block.statements.iter().find_map(|statement| {
                    if let crate::mir::Statement::Assign(
                        local,
                        crate::mir::Rvalue::Use(crate::mir::Operand::Global(
                            index,
                        )),
                    ) = statement
                    {
                        (*index == outer).then_some(*local)
                    } else {
                        None
                    }
                })?;
                if let crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Body(body),
                    args,
                    dest,
                    target,
                    ..
                } = &block.terminator
                {
                    (*body == identity
                        && args.contains(&crate::mir::Operand::Local(local)))
                    .then_some((*dest, *target))
                } else {
                    None
                }
            })
            .expect("original outer Global -> assigned Local -> id Body call");
        let block = &program.bodies[wrapper.body].blocks[target];
        assert!(block.statements.iter().any(|statement|matches!(statement,crate::mir::Statement::Enter {entry,value:crate::mir::Operand::Local(local)} if *local==dest&&matches!(tables.entries[*entry].predicate,hir::Predicate::Function {..}))));
        assert!(
            matches!(&block.terminator,crate::mir::Terminator::Call {callee:crate::mir::Callee::Body(body),args,..} if *body==apply&&args.contains(&crate::mir::Operand::Local(dest))),
            "original id result -> Function Enter -> apply2 source chain"
        );
    }
    let block = program.bodies[apply]
        .blocks
        .iter()
        .position(|block| {
            block.nodes.last().is_some_and(|node| {
                source.get(
                    tables.nodes[*node].span.start
                        ..tables.nodes[*node].span.end,
                ) == Some("g a b")
            })
        })
        .unwrap();
    let crate::mir::Terminator::Call {
        callee: crate::mir::Callee::Value(_),
        args,
        ..
    } = &program.bodies[apply].blocks[block].terminator
    else {
        panic!("original dynamic excess application")
    };
    assert_eq!(args.len(), 2);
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
    let mut trace = roots
        .calls(program, &shapes, &references, &machine, &meter)
        .unwrap();
    let charged = meter.charges();
    let candidates = trace
        .calls
        .iter()
        .enumerate()
        .filter_map(|(index, call)| {
            (call.site == (apply, block)).then_some((index, call.context))
        })
        .collect::<Vec<_>>();
    let mut selected = None;
    let mut observed = Vec::new();
    for (index, context) in candidates {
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
        for source in sources {
            if let Some(view) = trace
                .view_state(
                    source,
                    program,
                    &shapes,
                    &Rc::new(RunMeter::new(RunLimits::default())),
                )
                .unwrap()
            {
                let body = trace.view_body(&view, program).unwrap();
                if observed.len() < 32 {
                    observed.push((
                        context,
                        body,
                        view.supplied,
                        view.guards
                            .iter()
                            .map(|guard| guard.spot)
                            .collect::<Vec<_>>(),
                        complete,
                    ));
                }
                if body == first
                    && (!filled
                        || view.supplied == 1
                            && view.guards.iter().any(|guard| guard.spot == 2))
                {
                    selected = Some(index);
                }
            }
        }
    }
    let call=&trace.calls[selected.unwrap_or_else(||panic!("actual dynamic callee missing; context/body/supplied/guards/complete={observed:?}"))];
    assert!(
        call.targets
            .iter()
            .any(|target| trace.contexts[*target].body == first),
        "selected actual callee has no entered target"
    );
    if filled {
        let owner = call
            .targets
            .iter()
            .find_map(|target| {
                let context = &trace.contexts[*target];
                if context.body == first {
                    if let Some(ValueSource::View(view)) = context.only().origin
                    {
                        Some(&trace.views[view])
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            owner.supplied, 1,
            "actual outer callable is already filled"
        );
        let returned = call
            .targets
            .iter()
            .find_map(|target| {
                let context = &trace.contexts[*target];
                if context.body == first {
                    None
                } else if let Some(ValueSource::View(view)) =
                    context.only().origin
                {
                    Some(&trace.views[view])
                } else {
                    None
                }
            })
            .unwrap();
        assert_eq!(
            returned.supplied, 1,
            "actual returned callable is independently already filled"
        );
        assert!(
            returned.guards.iter().any(|guard| guard.spot == 1),
            "outer spot2 subtracts raw arity2 then adds returned filled1"
        );
    }
    assert!(!call.results.is_empty());
    assert!(call.results.iter().all(|result|matches!(result,CallResult::Body(target) if trace.contexts[*target].body!=first)),"the intermediate callable return is not the completed excess-call result");
    check_graph_quotas(
        &roots,
        program,
        &shapes,
        &references,
        &machine,
        charged,
        trace.calls.len(),
    );
    assert_eq!(machine.charged(), fuel);
}
