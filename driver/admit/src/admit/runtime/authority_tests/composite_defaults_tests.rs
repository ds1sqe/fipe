use super::super::proof::ProvedCalls;
use super::super::*;
use super::support::{checked, meter};
use crate::admit::producer::CheckedSession;
use crate::admit::{Limits, OfferLimits, ProducerLimits};
use crate::embed::Outcome;
use crate::hir::Derived;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn concrete_value_default_walk_requires_its_root_owned_selected_native_child() {
    let mut producer = CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(&mut producer,
        "type Holder: Default { value: Vec<Integer>, queue: Deque<Integer> }\nvalue: Holder = Holder\nvalue.default");
    let code = report.executable().unwrap();
    let holder = code
        .0
        .program
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Holder")
        .unwrap();
    let expected = |value: &Value| {
        matches!(value, Value::Record(value)
        if value.meaning == holder && matches!(value.fields.as_slice(), [Value::Seq(values), Value::Seq(queue)] if values.is_empty() && queue.is_empty()))
    };
    let mut control = crate::vm::Machine::new(None);
    let outcome = control.run(&code.0.program);
    assert!(matches!(&outcome, Outcome::Done(Ok(value)) if expected(value)),
        "original value-member default completes its real record Walk: {outcome:?}");
    let mut stepped = crate::vm::Machine::new(None);
    stepped.begin(&code.0.program);
    let mut root = None;
    let mut done = false;
    for _ in 0..4096 {
        match stepped.next_stop() {
            crate::vm::Stop::Before(_) => {
                let program = stepped.program().unwrap();
                for frame in stepped.frames() {
                    let crate::vm::Frame::Body(frame) = frame else {
                        continue;
                    };
                    if frame.body != program.main {
                        continue;
                    }
                    let block = &program.bodies[frame.body].blocks[frame.block];
                    if frame.statement == block.statements.len()
                        && matches!(&block.terminator, crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Derived {kind: Derived::Default,
                                ty: crate::hir::Type::Meaning {index, ..}}, args, ..}
                                if *index == holder && args.is_empty())
                    {
                        root = Some((frame.body, frame.block));
                    }
                }
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(value) if expected(&value)));
                done = true;
                break;
            }
            crate::vm::Stop::After(_, _) => (),
            other @ crate::vm::Stop::Request(_) => panic!(
                "original composite Default has no provider effects: {other:?}"
            ),
        }
    }
    let root = root.expect("actual stepped root Derived Default of Holder, distinct from its literal initializer child");
    assert!(done);
    assert_eq!(stepped.charged(), control.charged());
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            Vec::<super::super::super::offers::Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let owner = CheckedMachine::new(offers, None);
    let proof = meter();
    let prepared = owner.prepare_code(code, &proof).unwrap();
    let program = prepared.program();
    assert_eq!(
        program.bodies[root.0].node,
        stepped.program().unwrap().bodies[root.0].node
    );
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &proof,
    )
    .unwrap();
    let trace = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &owner.machine, &proof)
    .unwrap();
    let (index, call) = trace
        .calls
        .iter()
        .enumerate()
        .find(|(_, call)| call.site == root)
        .expect("proof visits the actual stepped root Call");
    assert!(
        matches!(call.shape.result(), crate::hir::Type::Meaning {index, ..} if *index == holder)
    );
    let plan = crate::admit::machine::default_part_plan(
        program,
        prepared.shapes(),
        root,
        call.shape.result(),
        prepared.prelude(),
        &proof,
        Some(&prepared),
    )
    .unwrap()
    .unwrap();
    assert!(
        matches!(plan.kind, crate::admit::machine::DefaultPartKind::Record {meaning, constructor: 0} if meaning == holder)
    );
    assert_eq!(plan.parts.0.len(), 2);
    let child = crate::admit::machine::default_part_plan(
        program,
        prepared.shapes(),
        root,
        &plan.parts.0[0],
        prepared.prelude(),
        &proof,
        Some(&prepared),
    )
    .unwrap()
    .unwrap();
    assert!(matches!(
        child.kind,
        crate::admit::machine::DefaultPartKind::Leaf(
            crate::value::structural::DefaultLeaf::Sequence
        )
    ));
    assert!(child.parts.0.is_empty());
    let (member, row) = child
        .selected
        .expect("the actual Vec child selects its original row");
    let declaration = child.intrinsic.expect(
        "the selected original child requires its actual native cache entry",
    );
    assert!(
        matches!(program.tables.borrow().dispatch[member].rows[row.row].target,
        crate::hir::Implementation::Declared(index) if index == declaration)
    );
    let wrong = crate::hir::Type::Meaning {
        index: prepared.prelude().vec.unwrap(),
        arguments: alloc::vec![crate::hir::Type::Unit],
    };
    let mut original =
        crate::hir::owned::Forest(alloc::vec![core::mem::replace(
            &mut program.tables.borrow_mut().dispatch[member].rows[row.row].ty,
            wrong
        )]);
    let refused = crate::admit::machine::default_part_plan(
        program,
        prepared.shapes(),
        root,
        &plan.parts.0[0],
        prepared.prelude(),
        &proof,
        Some(&prepared),
    );
    let wrong = core::mem::replace(
        &mut program.tables.borrow_mut().dispatch[member].rows[row.row].ty,
        original.0.pop().unwrap(),
    );
    drop(crate::hir::owned::Forest(alloc::vec![wrong]));
    assert!(matches!(refused, Err(RunError::InvalidInputReference {..})),
        "mechanically incompatible known row result still refuses while result-only generics may instantiate");
    assert!(
        call.complete,
        "the authentic record Walk needs its selected native child proof"
    );
    let mut selected = Vec::new();
    for part in 0..trace.default_operations() {
        if let Some((owner, declaration, _)) =
            trace.default_operation(part, &proof).unwrap()
        {
            if owner == index {
                selected.push(declaration);
            }
        }
    }
    assert_eq!(
        selected.len(),
        2,
        "all actual child occurrences retain their own native requirements"
    );
    assert_ne!(
        selected[0], selected[1],
        "Vec and Deque require distinct installed native entries"
    );
    let proved_calls =
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &proof)
            .unwrap();
    assert!(selected
        .iter()
        .all(|selected| proved_calls.natives.contains(selected)));
    assert!(proved_calls.hosts.is_empty() && proved_calls.deferred.is_empty());
    let ProvedCalls {
        natives, deferred, ..
    } = proved_calls;
    drop(deferred);
    drop(trace);
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
    let ready = prepared.finish(&natives, &meter()).unwrap();
    let mut installed = crate::vm::Machine::new(None);
    let (_program, _bodies, _code) = ready.install(&mut installed);
    assert!(
        matches!(crate::admit::machine::run_installed(&mut installed), Outcome::Done(Ok(value)) if expected(&value))
    );
    assert_eq!(installed.charged(), control.charged());
}

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn actual_composite_default_specializes_each_generic_written_value_initializer()
{
    use crate::{
        embed::{Reply, Request},
        value::Record,
    };
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub make: () -> a").unwrap();
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(&mut producer,
        "use host\ntype Token<T>: Default { value: T }\nimpl Token<a>: Default { default = host.make () }\ntype Holder: Default { left: Token<Integer>, right: Token<String> }\nvalue: Holder = Holder\nvalue.default");
    let code = report.executable().unwrap();
    let tables = code.0.program.tables.borrow();
    let holder = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Holder")
        .unwrap();
    let token = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Token")
        .unwrap();
    let prelude = crate::value::Prelude::new(&tables);
    let integer = prelude.integer.unwrap();
    let string = prelude.string.unwrap();
    let (definition, initializer) = tables.definitions.iter().enumerate().find_map(|(index, definition)| {
        if definition.label != "default" || code.0.program.definitions[index].is_some() {return None;}
        code.0.program.globals[index].filter(|body| !code.0.program.bodies[*body].hidden.is_empty()).map(|body| (index, body))
    }).expect("actual generic written value has an unset initializer with hidden meanings");
    assert_eq!(code.0.program.bodies[initializer].hidden.len(), 1);
    drop(tables);
    let expected = |value: &Value| {
        matches!(value, Value::Record(record) if record.meaning == holder
        && matches!(record.fields.as_slice(), [Value::Record(left), Value::Record(right)]
            if left.meaning == token && right.meaning == token && left.fields == [Value::Int(7)]
                && right.fields == [Value::text("right")]))
    };
    let reply = |position: usize| {
        Value::Record(Rc::new(Record {
            meaning: token,
            constructor: 0,
            fields: alloc::vec![if position.is_multiple_of(2) {
                Value::Int(7)
            } else {
                Value::text("right")
            }],
        }))
    };
    let mut control = crate::vm::Machine::new(None);
    let mut outcome = control.run(&code.0.program);
    for position in 0..4 {
        assert!(
            matches!(outcome, Outcome::Request(Request::Call {ref arguments, ..}) if arguments == &[Value::Unit])
        );
        outcome =
            control.reply(&code.0.program, Reply::Value(Ok(reply(position))));
    }
    assert!(matches!(outcome, Outcome::Done(Ok(value)) if expected(&value)));
    let mut stepped = crate::vm::Machine::new(None);
    stepped.begin(&code.0.program);
    let mut root = None;
    let mut done = false;
    let mut requests = 0;
    let mut root_requests = 0;
    for _ in 0..8192 {
        match stepped.next_stop() {
            crate::vm::Stop::Before(_) => {
                let program = stepped.program().unwrap();
                for frame in stepped.frames() {
                    let crate::vm::Frame::Body(frame) = frame else {
                        continue;
                    };
                    let block = &program.bodies[frame.body].blocks[frame.block];
                    if frame.body == program.main
                        && frame.statement == block.statements.len()
                        && matches!(&block.terminator, crate::mir::Terminator::Call {
                            callee: crate::mir::Callee::Derived {kind: Derived::Default,
                                ty: crate::hir::Type::Meaning {index, ..}}, args, ..}
                                if *index == holder && args.is_empty())
                    {
                        root = Some((frame.body, frame.block));
                    }
                }
            }
            crate::vm::Stop::Request(Request::Call {
                declaration,
                arguments,
                environment,
            }) => {
                assert_eq!(
                    code.0.program.tables.borrow().declarations[declaration]
                        .label,
                    "make"
                );
                assert_eq!(arguments, [Value::Unit]);
                assert!(environment.is_empty());
                root_requests += usize::from(root.is_some());
                stepped.answer(Reply::Value(Ok(reply(requests))));
                requests += 1;
            }
            crate::vm::Stop::Done(result) => {
                assert!(matches!(result, Ok(value) if expected(&value)));
                done = true;
                break;
            }
            crate::vm::Stop::After(_, _) => (),
            other @ crate::vm::Stop::Request(_) => {
                panic!("written value has no external provider: {other:?}")
            }
        }
    }
    assert!(done);
    assert_eq!(requests, 4);
    assert_eq!(
        root_requests, 2,
        "both distinct generic written children execute after the actual root"
    );
    assert_eq!(stepped.charged(), control.charged());
    let root = root
        .expect("ordinary execution reaches the composite root Derived Call");
    let selector = code
        .0
        .catalog
        .checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "make")
        .unwrap();
    let offers = Rc::new(
        Offers::new(
            (*code.0.catalog.checked_declarations).clone(),
            alloc::vec![super::super::super::offers::Offer::new(
                code.0
                    .catalog
                    .checked_declarations
                    .declaration(selector)
                    .unwrap(),
                super::super::super::offers::Transport::Value,
                |(): &mut (), _| ()
            )],
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let owner = CheckedMachine::new(offers, None);
    let proof = meter();
    let prepared = owner.prepare_code(code, &proof).unwrap();
    let program = prepared.program();
    let mapped_initializer = program.globals[definition].expect(
        "the exact accepted mapping retains the initializer definition",
    );
    assert_eq!(
        program.bodies[mapped_initializer].node,
        code.0.program.bodies[initializer].node
    );
    assert_eq!(program.bodies[mapped_initializer].hidden.len(), 1);
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &proof,
    )
    .unwrap();
    let mut trace = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    }
    .calls_prepared(&prepared, &references, &owner.machine, &proof)
    .unwrap();
    let (index, call) = trace
        .calls
        .iter()
        .enumerate()
        .find(|(_, call)| call.site == root)
        .unwrap();
    assert!(call.complete, "each original written value initializer has its selected specialization");
    let entered = trace
        .contexts
        .iter()
        .filter(|context| {
            context.body == mapped_initializer
                && context.entered_by
                    == Some(super::super::super::graph::EnteredBy::Call(index))
        })
        .collect::<Vec<_>>();
    assert_eq!(
        entered.len(),
        2,
        "written siblings remain separate root-owned initializer occurrences"
    );
    for expected in [integer, string] {
        assert!(entered.iter().any(|context| matches!(context.meanings.0.first(),
            Some(crate::hir::Type::Meaning {index, arguments}) if *index == expected && arguments.is_empty())));
    }
    assert!(!Rc::ptr_eq(&entered[0].meanings, &entered[1].meanings));
    assert!(entered.iter().all(|context| context.returned_complete),
        "a concrete data-only Host reply instance is modelled from its declared type");
    let (known, returned_ready, preflight_ready) = trace
        .default_pre_reply_sources(index, program, &references, &proof)
        .unwrap();
    assert!(known > 0 && returned_ready && preflight_ready,
        "data-only Host-returned child sources need no pending value before the reply");
    let proved_calls =
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &proof)
            .unwrap();
    assert!(proved_calls
        .hosts
        .iter()
        .any(|(_, actual)| *actual == selector));
    assert!(proved_calls.deferred.is_empty());
    let ProvedCalls {
        natives, deferred, ..
    } = proved_calls;
    drop(deferred);
    drop(trace);
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
    let ready = prepared.finish(&natives, &meter()).unwrap();
    let mut installed = crate::vm::Machine::new(None);
    let (installed_program, _bodies, _code) = ready.install(&mut installed);
    let mut outcome = crate::admit::machine::run_installed(&mut installed);
    for position in 0..4 {
        assert!(
            matches!(outcome, Outcome::Request(Request::Call {ref arguments, ..}) if arguments == &[Value::Unit])
        );
        let (_, result, witnesses) =
            crate::admit::machine::pending_shape(&installed).unwrap();
        let actual = if position % 2 == 0 { integer } else { string };
        assert!(
            matches!(result, crate::hir::Type::Meaning {index, arguments} if *index == token
            && matches!(arguments.as_slice(), [crate::hir::Type::Meaning {index, ..}] if *index == actual))
        );
        assert!(witnesses.iter().any(|ty| matches!(ty, crate::hir::Type::Meaning {index, arguments}
            if *index == token && matches!(arguments.as_slice(), [crate::hir::Type::Meaning {index, ..}] if *index == actual))));
        outcome = installed
            .reply(&installed_program, Reply::Value(Ok(reply(position))));
    }
    assert!(matches!(outcome, Outcome::Done(Ok(value)) if expected(&value)));
    assert_eq!(installed.charged(), control.charged());
}

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn actual_composite_default_array_keeps_one_declared_child_even_when_empty() {
    use super::super::super::offers::{Offer, Transport};
    use crate::{
        embed::{Reply, Request},
        value::Record,
        vm::{Frame, Stop},
    };
    for length in [0, 2] {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub type Token<T>: Default { value: Bool }\nimpl Token<a>: Default { default: Self }").unwrap();
        let mut producer = CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let report = checked(&mut producer, &alloc::format!(
            "use host\ntype Holder: Default {{ xs: [host.Token<Integer>; {length}] }}\nvalue: Holder = Holder\nvalue.default"));
        let code = report.executable().unwrap();
        let tables = code.0.program.tables.borrow();
        let holder = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Holder")
            .unwrap();
        let token = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Token")
            .unwrap();
        drop(tables);
        let drive = |machine: &mut crate::vm::Machine, checked: bool| {
            let mut root = None;
            let mut requests = 0;
            let mut root_requests = 0;
            for _ in 0..8192 {
                match machine.next_stop() {
                    Stop::Before(_) => {
                        let program = machine.program().unwrap();
                        for frame in machine.frames() {
                            let Frame::Body(frame) = frame else {
                                continue;
                            };
                            if frame.body != program.main {
                                continue;
                            }
                            let block =
                                &program.bodies[frame.body].blocks[frame.block];
                            if frame.statement == block.statements.len()
                                && matches!(&block.terminator, crate::mir::Terminator::Call {
                                    callee: crate::mir::Callee::Derived {kind: Derived::Default,
                                        ty: crate::hir::Type::Meaning {index, ..}}, args, ..}
                                        if *index == holder && args.is_empty())
                            {
                                root = Some((frame.body, frame.block));
                            }
                        }
                    }
                    Stop::Request(Request::Call {
                        declaration,
                        arguments,
                        environment,
                    }) => {
                        assert!(arguments.is_empty() && environment.is_empty());
                        let program = machine.program().unwrap();
                        assert_eq!(
                            program.tables.borrow().declarations[declaration]
                                .label,
                            "default"
                        );
                        requests += 1;
                        root_requests += usize::from(root.is_some());
                        if checked {
                            let (parameters, result, witnesses) =
                                crate::admit::machine::pending_shape(machine)
                                    .unwrap();
                            let integer = crate::value::Prelude::new(
                                &program.tables.borrow(),
                            )
                            .integer
                            .unwrap();
                            assert!(parameters.is_empty());
                            assert!(
                                matches!(result, crate::hir::Type::Meaning {index, arguments}
                                if *index == token && matches!(arguments.as_slice(), [crate::hir::Type::Meaning {index, ..}] if *index == integer))
                            );
                            assert!(
                                matches!(witnesses, [crate::hir::Type::Meaning {index, ..}] if *index == integer)
                            );
                        }
                        let reply = Value::Record(Rc::new(Record {
                            meaning: token,
                            constructor: 0,
                            fields: alloc::vec![crate::value::Prelude::new(
                                &program.tables.borrow()
                            )
                            .bool(true)],
                        }));
                        machine.answer(Reply::Value(Ok(reply)));
                    }
                    Stop::Done(result) => {
                        assert_eq!(requests, 2, "initializer and actual Walk each evaluate one element");
                        assert_eq!(
                            root_requests, 1,
                            "even length zero evaluates its actual child once"
                        );
                        assert!(
                            matches!(result, Ok(Value::Record(record)) if record.meaning == holder
                            && matches!(record.fields.as_slice(), [Value::Seq(values)] if values.len() == length))
                        );
                        return (root.expect("original stepped main executes the root Derived Call"), machine.charged());
                    }
                    Stop::After(_, _) => (),
                    other @ Stop::Request(_) => {
                        panic!("actual external default request: {other:?}")
                    }
                }
            }
            panic!("original default traversal completes");
        };
        let mut control = crate::vm::Machine::new(None);
        control.begin(&code.0.program);
        let (root, fuel) = drive(&mut control, false);
        let selector = code
            .0
            .catalog
            .checked_declarations
            .members()
            .iter()
            .position(|source| {
                source.member.name == "default"
                    && matches!(
                        source.member.origin,
                        crate::resolve::Origin::Host(_)
                    )
            })
            .unwrap();
        let offers = Rc::new(
            Offers::new(
                (*code.0.catalog.checked_declarations).clone(),
                alloc::vec![Offer::new(
                    code.0
                        .catalog
                        .checked_declarations
                        .declaration(selector)
                        .unwrap(),
                    Transport::Value,
                    |(): &mut (), _| ()
                )],
                OfferLimits::default(),
            )
            .unwrap(),
        );
        let owner = CheckedMachine::new(offers, None);
        let proof = meter();
        let prepared = owner.prepare_code(code, &proof).unwrap();
        let program = prepared.program();
        let references = crate::admit::machine::program_generation_references(
            program,
            prepared.shapes(),
            &[program.main],
            crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
            &code.0.catalog,
            &proof,
        )
        .unwrap();
        let trace = super::super::super::graph::InputRoots {
            callables: Vec::new(),
        }
        .calls_prepared(&prepared, &references, &owner.machine, &proof)
        .unwrap();
        let (index, call) = trace
            .calls
            .iter()
            .enumerate()
            .find(|(_, call)| call.site == root)
            .unwrap();
        assert!(call.complete, "one root-owned written element obligation is required even for zero length");
        let mut children = 0;
        for part in 0..trace.default_operations() {
            if let Some((actual, declaration, shape)) =
                trace.default_operation(part, &proof).unwrap()
            {
                if actual != index {
                    continue;
                }
                children += 1;
                assert_eq!(
                    program.tables.borrow().declarations[declaration].label,
                    "default"
                );
                assert!(shape.parameters().is_empty());
                assert!(
                    matches!(shape.result(), crate::hir::Type::Meaning {index, ..} if *index == token)
                );
                assert_eq!(shape.witnesses().len(), 1);
            }
        }
        assert_eq!(children, 1, "array extent does not multiply or erase evaluated child occurrences");
        let proved_calls = CheckedMachine::prove_calls(
            &owner.offers,
            &prepared,
            &trace,
            &proof,
        )
        .unwrap();
        assert!(proved_calls
            .hosts
            .iter()
            .any(|(_, actual)| *actual == selector));
        assert!(proved_calls.deferred.is_empty());
        let ProvedCalls {
            natives, deferred, ..
        } = proved_calls;
        drop(deferred);
        drop(trace);
        assert!(owner.machine.program().is_none());
        assert_eq!(owner.machine.charged(), 0);
        let ready = prepared.finish(&natives, &meter()).unwrap();
        let mut installed = crate::vm::Machine::new(None);
        let (_program, _bodies, _code) = ready.install(&mut installed);
        crate::admit::machine::begin_installed(&mut installed);
        let (_, actual_fuel) = drive(&mut installed, true);
        assert_eq!(actual_fuel, fuel);
    }
}
