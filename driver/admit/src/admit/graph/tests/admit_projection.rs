use super::super::*;
use super::support::*;
use crate::{admit::RunLimits, value::Closure, vm::Machine};
use alloc::{boxed::Box, vec};

#[test]
fn neutral_admit_projection_keeps_exact_candidates_and_does_not_widen_arguments(
) {
    admit_projection(false);
}

#[test]
fn guarded_admit_keeps_the_original_selected_guard_and_argument_transform() {
    admit_projection(true);
}

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn admit_projection(guarded_supported: bool) {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host","pub type Positive: Integer where self > 0\npub type M { pub n: Integer }\nimpl M { op: ((Positive -> Integer) -> Integer) -> (self: Self) -> Integer }\npub echo: Integer -> Integer").unwrap();
    let prefix="use host\nget_op = m => m.op\nguarded = get_op (host.M 7)\nchoose = plain guarded argument flag => { selected = if flag { plain } else { guarded }\nselected argument }\n";
    let application = "choose (f => host.echo 7) guarded (x => host.echo 7)";
    let (machine, values, shapes) = stored_callback_fixture(
        &alloc::format!("{prefix}({application}, 7, \"s\")"),
        &declarations,
    );
    if guarded_supported {
        let module = crate::parse::parse(crate::lex::lex(&alloc::format!(
            "{prefix}{application}"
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
        control
            .begin_with_input(
                &executed,
                Prelude::new(&executed.tables.borrow()).bool(false),
            )
            .unwrap();
        let mut before = None;
        let mut transformed = false;
        let mut requests = 0;
        let mut done = false;
        for _ in 0..10_000 {
            let stop = control.next_stop();
            let joined = control.program().unwrap();
            for frame in control.frames() {
                if let crate::vm::Frame::Body(frame) = frame {
                    if let Some(crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Admit { values, spot },
                    )) = joined.bodies[frame.body].blocks[frame.block]
                        .statements
                        .get(frame.statement)
                    {
                        let read = |operand| match operand {
                            crate::mir::Operand::Local(index) => {
                                frame.locals.get(index)
                            }
                            crate::mir::Operand::Capture(index) => {
                                frame.captures.get(index)
                            }
                            crate::mir::Operand::Const(index) => {
                                joined.constants.get(index)
                            }
                            _ => None,
                        };
                        if let (
                            Some(Value::Function(callee)),
                            Some(Value::Function(argument)),
                        ) = (read(values[0]), read(values[1]))
                        {
                            if let Some(entry) = joined.receiver_contexts
                                [callee.body]
                                .as_ref()
                                .and_then(|context| context.input_contract)
                            {
                                let position = spot + callee.filled.len();
                                if callee.guards.iter().any(|guard| {
                                    guard.entry == entry
                                        && guard.spot == position
                                }) {
                                    before = Some((
                                        Rc::clone(callee),
                                        Rc::clone(argument),
                                        entry,
                                        position,
                                    ));
                                }
                            }
                        }
                    }
                    if let Some((callee, argument, entry, position)) = &before {
                        for value in &frame.locals {
                            let Value::Tuple(parts) = value else {
                                continue;
                            };
                            let [Value::Function(after), Value::Function(admitted)] =
                                parts.as_slice()
                            else {
                                continue;
                            };
                            if after.body != callee.body
                                || admitted.body != argument.body
                                || Rc::ptr_eq(after, callee)
                                || Rc::ptr_eq(admitted, argument)
                            {
                                continue;
                            }
                            let selected = callee
                                .guards
                                .iter()
                                .filter(|guard| {
                                    guard.entry == *entry
                                        && guard.spot == *position
                                })
                                .collect::<Vec<_>>();
                            if after.guards.len() + selected.len()
                                == callee.guards.len()
                                && after.guards.iter().all(|guard| {
                                    guard.entry != *entry
                                        || guard.spot != *position
                                })
                                && admitted.guards.len() > argument.guards.len()
                                && selected.iter().any(|original| {
                                    admitted.guards.last().is_some_and(
                                        |guard| {
                                            guard.entry == original.entry
                                                && Rc::ptr_eq(
                                                    &guard.witnesses,
                                                    &original.witnesses,
                                                )
                                        },
                                    )
                                })
                            {
                                transformed = true;
                            }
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
                    assert_eq!(
                        joined.tables.borrow().declarations[declaration].label,
                        "op"
                    );
                    assert!(arguments.iter().any(|value|matches!(value,Value::Function(closure) if !closure.guards.is_empty())));
                    requests += 1;
                    control
                        .answer(crate::embed::Reply::Value(Ok(Value::Int(7))));
                }
                crate::vm::Stop::Done(result) => {
                    assert!(matches!(result, Ok(Value::Int(7))));
                    done = true;
                    break;
                }
                crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
                crate::vm::Stop::Request(_) => {
                    panic!("only original declared op is requested")
                }
            }
        }
        assert!(done&&before.is_some()&&transformed,"original selected receiver guard must move from private callee to argument before op");
        assert_eq!(requests, 1);
    }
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
    let source = |index| {
        let Some(ArgumentSource::Sources(sources)) = trace.contexts[context]
            .only()
            .arguments
            .get(index)
            .and_then(Option::as_ref)
        else {
            panic!("canonical actual argument")
        };
        let [ValueSource::Value(value)] = sources.as_slice() else {
            panic!("one actual source")
        };
        *value
    };
    let plain = source(0);
    let guarded = source(1);
    let argument = source(2);
    let (
        Value::Function(plain_closure),
        Value::Function(guarded_closure),
        Value::Function(_),
    ) = (plain, guarded, argument)
    else {
        panic!("three genuine function arguments")
    };
    assert!(program.receiver_contexts[plain_closure.body]
        .as_ref()
        .is_none_or(|context| context.input_contract.is_none()));
    assert!(program.receiver_contexts[guarded_closure.body].as_ref().is_some_and(|context|context.input_contract.is_some()),"guarded body={} binding={:?} filled={} captures={:?} guards={:?} adapters={:?}",guarded_closure.body,program.bodies[guarded_closure.body].binding,guarded_closure.filled.len(),guarded_closure.captures.iter().map(|value|if let Value::Function(closure)=value {Some((closure.body,program.bodies[closure.body].binding.as_ref().map(|binding|(binding.callee_capture,binding.open.len())),program.receiver_contexts[closure.body].as_ref().and_then(|context|context.input_contract)))}else{None}).collect::<Vec<_>>(),guarded_closure.guards.iter().map(|guard|(guard.entry,guard.spot)).collect::<Vec<_>>(),program.receiver_adapters.iter().map(|adapter|(adapter.body,program.receiver_contexts[adapter.body].as_ref().and_then(|context|context.input_contract))).collect::<Vec<_>>());
    let (block, statement, tuple, admit_spot) = program.bodies[body]
        .blocks
        .iter()
        .enumerate()
        .find_map(|(block, current)| {
            current.statements.iter().enumerate().find_map(
                |(statement, operation)| {
                    if let crate::mir::Statement::Assign(
                        tuple,
                        crate::mir::Rvalue::Admit { spot, .. },
                    ) = operation
                    {
                        Some((block, statement, *tuple, *spot))
                    } else {
                        None
                    }
                },
            )
        })
        .unwrap();
    let entry = program.receiver_contexts[guarded_closure.body]
        .as_ref()
        .unwrap()
        .input_contract
        .unwrap();
    let position = admit_spot + guarded_closure.filled.len();
    let Value::Function(argument_closure) = argument else {
        unreachable!()
    };
    for (fields, part) in [(vec![0], 0), (vec![1], 1)] {
        let (sources, complete) = trace
            .sources(
                program,
                &references,
                OperandUse {
                    default: None,
                    context,
                    block,
                    before: statement + 1,
                    operand: crate::mir::Operand::Local(tuple),
                    fields,
                },
                &Rc::new(RunMeter::new(RunLimits::default())),
            )
            .unwrap();
        assert!(complete,"qualified guarded Admit must preserve complete original callee/argument transformations");
        if part == 0 {
            assert!(sources.iter().any(|source|matches!(source,ValueSource::Value(value) if core::ptr::eq(*value,plain))));
            let changed = sources
                .iter()
                .find_map(|source| {
                    if let ValueSource::View(index) = source {
                        let view = &trace.views[*index];
                        (view.source == ValueSource::Value(guarded))
                            .then_some(view)
                    } else {
                        None
                    }
                })
                .expect("selected private callee");
            let remaining = guarded_closure
                .guards
                .iter()
                .filter(|guard| guard.entry != entry || guard.spot != position)
                .collect::<Vec<_>>();
            assert_eq!(changed.guards.len(), remaining.len());
            assert_eq!(changed.supplied, guarded_closure.filled.len());
            for (guard, original) in changed.guards.iter().zip(remaining) {
                assert!(
                    matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
                );
                assert!(guard.path.is_empty());
                assert_eq!(guard.spot, original.spot);
            }
        } else {
            assert!(sources.iter().any(|source|matches!(source,ValueSource::Value(value) if core::ptr::eq(*value,argument))));
            let changed = sources
                .iter()
                .find_map(|source| {
                    if let ValueSource::View(index) = source {
                        let view = &trace.views[*index];
                        (view.source == ValueSource::Value(argument))
                            .then_some(view)
                    } else {
                        None
                    }
                })
                .expect("guarded argument alternative");
            let mut next = 0;
            for original in &argument_closure.guards {
                let guard = &changed.guards[next];
                assert!(
                    matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
                );
                assert!(guard.path.is_empty());
                assert_eq!(guard.spot, original.spot);
                next += 1;
            }
            for original in guarded_closure
                .guards
                .iter()
                .filter(|guard| guard.entry == entry && guard.spot == position)
            {
                let mut predicate = &original.predicate;
                let mut path = Vec::new();
                let mut spot = argument_closure.filled.len();
                while let hir::Predicate::Function { parameter, result } =
                    predicate
                {
                    if !matches!(&**parameter,hir::Predicate::All(parts) if parts.is_empty())
                    {
                        let guard = &changed.guards[next];
                        assert!(
                            matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
                        );
                        let mut expected = path.clone();
                        expected.push(false);
                        assert_eq!(guard.path, expected);
                        assert_eq!(guard.spot, spot);
                        let witness = trace
                            .guard_witnesses(
                                guard.root,
                                program,
                                &Rc::new(RunMeter::new(RunLimits::default())),
                            )
                            .unwrap();
                        assert!(Rc::ptr_eq(&witness, &original.witnesses));
                        next += 1;
                    }
                    path.push(true);
                    spot += 1;
                    predicate = result;
                }
            }
            assert_eq!(changed.guards.len(), next);
            assert!(next > argument_closure.guards.len());
        }
    }
    assert_eq!(machine.charged(), fuel);
}

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn guarded_admit_rebuilds_actual_nested_binding_capture_paths() {
    fn path<'a>(
        program: &crate::mir::Program,
        root: &'a Rc<Closure>,
    ) -> Vec<&'a Rc<Closure>> {
        let mut values = Vec::new();
        let mut current = root;
        for _ in 0..8 {
            values.push(current);
            let Some(binding) = &program.bodies[current.body].binding else {
                return values;
            };
            let Value::Function(child) =
                &current.captures[binding.callee_capture]
            else {
                panic!("original binding captures callable")
            };
            current = child;
        }
        panic!("bounded original binding fixture");
    }
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("methods","pub type Checked: Integer where self < 10\npub type M { pub n: Integer }\nimpl M { op: (enabled: Bool) -> (a: Integer) -> (b: Integer) -> (n: Checked) -> (self: Self) -> Integer }").unwrap();
    let source="use methods\nget = m => m.op\nf = get (methods.M 7)\ng = f 2\nh = g 3\napply = argument => { next = h argument\nTrue | next }\nwrapper = _ => apply 7\n";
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
    let mut before = None;
    let mut rebuilt = false;
    let mut requests = 0;
    let mut done = false;
    for _ in 0..10_000 {
        let stop = control.next_stop();
        let joined = control.program().unwrap();
        for frame in control.frames() {
            if let crate::vm::Frame::Body(frame) = frame {
                if let Some(crate::mir::Statement::Assign(
                    _,
                    crate::mir::Rvalue::Admit { values, spot },
                )) = joined.bodies[frame.body].blocks[frame.block]
                    .statements
                    .get(frame.statement)
                {
                    {
                        let callee = match values[0] {
                            crate::mir::Operand::Local(local) => {
                                frame.locals.get(local)
                            }
                            crate::mir::Operand::Capture(index) => {
                                frame.captures.get(index)
                            }
                            crate::mir::Operand::Global(index) => control
                                .globals()
                                .find_map(|(current, value)| {
                                    (current == index).then_some(value)
                                }),
                            _ => None,
                        };
                        if let Some(Value::Function(callee)) = callee {
                            let original = path(joined, callee);
                            if original.len() == 3 {
                                let mut relative = *spot;
                                for parent in &original[..2] {
                                    let binding = joined.bodies[parent.body]
                                        .binding
                                        .as_ref()
                                        .unwrap();
                                    relative = binding.open
                                        [relative + parent.filled.len()];
                                }
                                let leaf = original[2];
                                let entry = joined.receiver_contexts[leaf.body]
                                    .as_ref()
                                    .unwrap()
                                    .input_contract
                                    .unwrap();
                                let position = relative + leaf.filled.len();
                                if leaf.guards.iter().any(|guard| {
                                    guard.entry == entry
                                        && guard.spot == position
                                }) {
                                    before = Some((
                                        Rc::clone(callee),
                                        entry,
                                        position,
                                    ));
                                }
                            }
                        }
                    }
                }
                if let Some((original, entry, position)) = &before {
                    for value in &frame.locals {
                        let Value::Tuple(parts) = value else {
                            continue;
                        };
                        let [Value::Function(changed_view), Value::Int(7)] =
                            parts.as_slice()
                        else {
                            continue;
                        };
                        if changed_view.body != original.body
                            || Rc::ptr_eq(changed_view, original)
                        {
                            continue;
                        }
                        let old = path(joined, original);
                        let new = path(joined, changed_view);
                        if old.len() != new.len() {
                            continue;
                        }
                        for (a, b) in old.iter().zip(&new) {
                            assert_eq!(a.body, b.body);
                            assert!(!Rc::ptr_eq(a, b));
                            if let Some(binding) =
                                &joined.bodies[a.body].binding
                            {
                                for (index, (a, b)) in a
                                    .captures
                                    .iter()
                                    .zip(&b.captures)
                                    .enumerate()
                                {
                                    if index != binding.callee_capture {
                                        assert_eq!(a, b);
                                    }
                                }
                            }
                        }
                        let leaf = old.last().unwrap();
                        let changed_view = new.last().unwrap();
                        let selected = leaf
                            .guards
                            .iter()
                            .filter(|guard| {
                                guard.entry == *entry && guard.spot == *position
                            })
                            .count();
                        assert_eq!(
                            changed_view.guards.len() + selected,
                            leaf.guards.len()
                        );
                        assert!(changed_view
                            .guards
                            .iter()
                            .all(|guard| guard.entry != *entry
                                || guard.spot != *position));
                        rebuilt = true;
                    }
                }
            }
        }
        match stop {
            crate::vm::Stop::Request(crate::embed::Request::Call {
                declaration,
                ..
            }) => {
                assert_eq!(
                    joined.tables.borrow().declarations[declaration].label,
                    "op"
                );
                requests += 1;
                control.answer(crate::embed::Reply::Value(Ok(Value::Int(7))));
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(Value::Int(7))));
                done = true;
                break;
            }
            crate::vm::Stop::Before(_) | crate::vm::Stop::After(_, _) => {}
            crate::vm::Stop::Request(_) => panic!("original op only"),
        }
    }
    assert!(done && rebuilt && before.is_some());
    assert_eq!(requests, 1);
    let program = machine.program().unwrap();
    let tables = program.tables.borrow();
    let prelude = Prelude::new(&tables);
    let h = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "h")
        .unwrap();
    let (_, Value::Function(h)) =
        machine.globals().find(|(index, _)| *index == h).unwrap()
    else {
        panic!("actual retained h")
    };
    let original = path(program, h);
    assert_eq!(original.len(), 3);
    let apply = tables
        .definitions
        .iter()
        .position(|definition| definition.label == "apply")
        .and_then(|index| program.definitions[index])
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
    let context = trace
        .contexts
        .iter()
        .position(|context| context.body == apply)
        .unwrap();
    let (block, statement, tuple, spot) = program.bodies[apply]
        .blocks
        .iter()
        .enumerate()
        .find_map(|(block, value)| {
            value.statements.iter().enumerate().find_map(
                |(statement, value)| {
                    if let crate::mir::Statement::Assign(
                        local,
                        crate::mir::Rvalue::Admit { spot, .. },
                    ) = value
                    {
                        Some((block, statement, *local, *spot))
                    } else {
                        None
                    }
                },
            )
        })
        .unwrap();
    let (sources, complete) = trace
        .sources(
            program,
            &references,
            OperandUse {
                default: None,
                context,
                block,
                before: statement + 1,
                operand: crate::mir::Operand::Local(tuple),
                fields: alloc::vec![0],
            },
            &Rc::new(RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    assert!(complete,"original projected Integer argument is callback-free; missing opaque/callable provenance remains pending");
    let mut source = *sources
        .iter()
        .find(|source| matches!(source, ValueSource::View(_)))
        .expect("rebuilt binding source");
    let rebuilt = source;
    for prior in &original[..2] {
        let ValueSource::View(index) = source else {
            panic!("changed parent view")
        };
        let view = &trace.views[index];
        assert_eq!(trace.view_body(view, program).unwrap(), prior.body);
        let binding = program.bodies[prior.body].binding.as_ref().unwrap();
        assert_eq!(view.captures.len(), 1);
        assert_eq!(view.captures[0].0, binding.callee_capture);
        source = view.captures[0].1;
    }
    let ValueSource::View(index) = source else {
        panic!("changed leaf view")
    };
    let mut relative = spot;
    for parent in &original[..2] {
        relative = program.bodies[parent.body].binding.as_ref().unwrap().open
            [relative + parent.filled.len()];
    }
    let leaf = original[2];
    let position = relative + leaf.filled.len();
    let entry = program.receiver_contexts[leaf.body]
        .as_ref()
        .unwrap()
        .input_contract
        .unwrap();
    let remaining = leaf
        .guards
        .iter()
        .filter(|guard| guard.entry != entry || guard.spot != position)
        .collect::<Vec<_>>();
    let changed_view = &trace.views[index];
    assert_eq!(changed_view.guards.len(), remaining.len());
    for (guard, original) in changed_view.guards.iter().zip(remaining) {
        assert!(
            matches!(guard.root,GuardRoot::Retained(value) if core::ptr::eq(value,original))
        );
        assert!(guard.path.is_empty());
        assert_eq!(guard.spot, original.spot);
    }
    assert_eq!(changed_view.supplied, leaf.filled.len());
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut overlay = trace
        .view_state(rebuilt, program, &shapes, &meter)
        .unwrap()
        .unwrap();
    let slot_index = program.bodies[original[0].body]
        .binding
        .as_ref()
        .unwrap()
        .callee_capture;
    let child = overlay
        .captures
        .iter()
        .find(|(index, _)| *index == slot_index)
        .unwrap()
        .1;
    let other = (0..original[0].captures.len())
        .find(|index| *index != slot_index)
        .expect("actual unrelated stored binding argument");
    let alias = ValueSource::Value(&original[0].captures[other]);
    Trace::replace_capture(&mut overlay, other, alias, &meter).unwrap();
    Trace::replace_capture(&mut overlay, slot_index, child, &meter).unwrap();
    Trace::replace_capture(&mut overlay, slot_index, child, &meter).unwrap();
    assert_eq!(overlay.captures.len(), 2);
    assert!(overlay.captures[0].0 < overlay.captures[1].0);
    assert!(overlay.captures.contains(&(other, alias)));
    assert!(overlay.captures.contains(&(slot_index, child)));
    let overlay = trace.insert_view(overlay, &meter).unwrap();
    meter.nodes(1).unwrap();
    let mut pending = Vec::new();
    assert!(trace
        .read_capture(
            &mut pending,
            ValueSource::View(overlay),
            slot_index,
            Demand {
                fields: &[],
                goal: 0
            },
            program,
            &meter
        )
        .unwrap());
    assert!(matches!(pending.as_slice(),[SourceWork::Emit {source,..}] if *source==child),"actual rebuilt callee overlay takes priority over the original captured alias");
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
