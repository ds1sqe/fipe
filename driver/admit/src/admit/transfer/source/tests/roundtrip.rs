extern crate std;
use super::super::*;
use crate::admit::transfer;
use crate::admit::{
    CheckedMachine, CheckedSession, Limits, OfferLimits, Offers,
    ProducerLimits, RunLimits, TransferLimits,
};
use crate::embed::Outcome;
use crate::infer::catalog::CheckedDeclarations;
use crate::value::Value;

fn roundtrip<T: Product + PartialEq + core::fmt::Debug>(value: T) {
    let mut meter = transfer::new(TransferLimits::default()).unwrap();
    let mut export = Export::new(&mut meter);
    let mut frozen = value.freeze(&mut export).unwrap();
    assert!(export.finish().unwrap().is_empty());
    let mut meter = transfer::new(TransferLimits::default()).unwrap();
    let mut input = Import {
        meter: &mut meter,
        locals: Vec::new(),
        depth: 0,
        moving: false,
    };
    let restored = Owner::new(T::thaw(&mut frozen, &mut input).unwrap());
    assert_eq!(&value, restored.get());
    value.release();
}

#[test]
fn derived_defaults_and_bound_roots_roundtrip() {
    let selected = crate::typed::Selected::Field {
        head: crate::types::Type::Unit,
        index: 3,
    };
    roundtrip(crate::typed::Root {
        selected: selected.clone(),
        meanings: Vec::new(),
        bound: Some(crate::typed::Bound {
            defaults: alloc::vec![(
                2,
                crate::typed::DefaultValue::Type(crate::types::Type::Unit),
            )],
            ..crate::typed::Bound::default()
        }),
    });
    roundtrip(crate::typed::DispatchRow {
        default: Some(crate::typed::DefaultValue::Type(
            crate::types::Type::Unit,
        )),
        host_contract: None,
        receiver: crate::types::Type::Unit,
        receiver_spot: Some(0),
        argument: None,
        selected,
        meanings: Vec::new(),
        ty: crate::types::Type::Unit,
    });
    roundtrip(crate::hir::Definition {
        derived_default: true,
        namespace: 0,
        label: String::from("default"),
        span: crate::token::Span { start: 0, end: 1 },
        parameters: Vec::new(),
        hidden: Vec::new(),
        ty: crate::hir::Type::Unit,
        body: 2,
        slot: 3,
    });
}

#[test]
fn the_entry_mark_roundtrips_in_the_frozen_tables() {
    for entry in [None, Some(1)] {
        roundtrip(crate::hir::Tables {
            namespaces: alloc::vec![
                String::from("prelude"),
                String::from("main"),
                String::from("main"),
            ],
            prelude_namespace: Some(0),
            entry_namespace: entry,
            ..crate::hir::Tables::default()
        });
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "genuine compiled init/main effects distinguish the pending-state fixture and two destination invocations"
)]
fn pending_initializer_runs_once_before_root_and_never_source_main() {
    use crate::admit::{HostCall, Offer, Transport};
    use crate::embed::Reply;
    fn offers(
        declarations: &crate::decl::Declarations,
    ) -> Rc<Offers<'static, Vec<i64>, Reply>> {
        let checked_declarations =
            CheckedDeclarations::check(declarations, &[], Limits::default())
                .unwrap();
        let selector = checked_declarations
            .members()
            .iter()
            .position(|member| member.member.name == "echo")
            .unwrap();
        let offer = Offer::new(
            checked_declarations.declaration(selector).unwrap(),
            Transport::Value,
            |calls: &mut Vec<i64>, call: HostCall<'_>| {
                let [Value::Int(value)] = call.arguments() else {
                    panic!("integer call")
                };
                calls.push(*value);
                Reply::Value(Ok(Value::Int(*value)))
            },
        );
        Rc::new(
            Offers::new(
                checked_declarations,
                alloc::vec![offer],
                OfferLimits::default(),
            )
            .unwrap(),
        )
    }
    fn finish(
        machine: &mut CheckedMachine<'_, Vec<i64>, Reply>,
        calls: &mut Vec<i64>,
        mut outcome: Outcome<core::result::Result<Value, crate::vm::Fault>>,
    ) -> Value {
        loop {
            match outcome {
                Outcome::Done(value) => return value.unwrap(),
                Outcome::Request(_) => {
                    let (call, reply) = machine
                        .dispatch(calls, RunLimits::default())
                        .unwrap()
                        .into_parts();
                    outcome = machine
                        .reply(&call, reply, RunLimits::default())
                        .unwrap();
                }
            }
        }
    }
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("io", "pub echo: Integer -> Integer")
        .unwrap();
    let code = crate::admit::Executable::check_source("use state\nuse io\nio.echo 999\nstate.f", declarations.clone(), alloc::vec![("state".into(), "use io\npub make: Integer -> (Integer -> Integer) = k => (n => io.echo (k + n))\npub saved = make (io.echo 10)\npub f: Integer -> Integer = n => saved n".into())], crate::check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
    let mut machine = CheckedMachine::new(offers(&declarations), None);
    let mut source_calls = Vec::new();
    let outcome = machine.run(&code, RunLimits::default()).unwrap();
    assert!(matches!(
        finish(&mut machine, &mut source_calls, outcome),
        Value::Function(_)
    ));
    assert_eq!(source_calls, [10, 999]);
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let mut meter = transfer::new(limits).unwrap();
    let mut run = Owner::new(
        machine
            .transfer_export(
                &root.value,
                root.origin.as_ref().unwrap(),
                true,
                &mut meter,
            )
            .unwrap(),
    );
    let original = run.get();
    let module = original
        .program
        .tables
        .borrow()
        .modules
        .iter()
        .position(|module| module.label == "state")
        .unwrap();
    let init = original
        .program
        .inits
        .iter()
        .find(|(index, _)| *index == module)
        .unwrap()
        .1;
    let Value::Function(function) = &original.root else {
        panic!("root")
    };
    let references = crate::admit::machine::program_generation_references(
        &original.program,
        &original.shapes,
        &[function.body, init],
        crate::admit::machine::ReferenceOrigins::Bodies(&original.owners),
        &original.catalog,
        &Rc::clone(meter.run()),
    )
    .unwrap();
    let coverage = crate::admit::machine::transfer_dependencies(
        &original.program,
        &references,
        &mut meter,
    )
    .unwrap();
    let mut stores = Vec::new();
    for block in &original.program.bodies[init].blocks {
        for statement in &block.statements {
            if let crate::mir::Statement::Store { definition, .. } = statement {
                stores.push(*definition);
            }
        }
    }
    // The code, value and metadata are genuine checked output. Only the
    // copied saved state is reset to its pending form; source VM is intact.
    let staged = run.0.as_mut().unwrap();
    staged.initialized[module] = false;
    for (index, global) in staged.globals.iter_mut().enumerate() {
        let state = if !coverage.globals[index] {
            Global::Unavailable
        } else if stores.contains(&index) {
            Global::Unset
        } else {
            crate::admit::machine::transfer_global(&machine.machine, index)
                .map_or(Global::Unset, |value| Global::Completed(value.clone()))
        };
        core::mem::replace(global, state).release();
    }
    staged.coverage = coverage;
    assert!(!staged.coverage.bodies[staged.program.main]);
    let mut meter = transfer::new(limits).unwrap();
    let snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
    let packet = super::super::super::TransferPacket {
        schema: super::super::super::SCHEMA,
        build: core::any::TypeId::of::<super::super::super::TransferBuild>(),
        contents: super::super::super::Contents::Source(snapshot),
        charges: meter.finish(),
    };
    let (mut destination, root) =
        CheckedMachine::import(packet, offers(&declarations), None, limits)
            .unwrap_or_else(|failure| {
                panic!("pending import: {:?}", failure.into_parts().1)
            });
    let mut calls = Vec::new();
    destination
        .begin_root(&root, Some(Value::Int(2)), RunLimits::default())
        .unwrap();
    assert!(calls.is_empty());
    let result = loop {
        match destination.next_stop(RunLimits::default()).unwrap() {
            crate::vm::Stop::Request(_) => {
                let (call, reply) = destination
                    .dispatch(&mut calls, RunLimits::default())
                    .unwrap()
                    .into_parts();
                let outcome = destination
                    .reply(&call, reply, RunLimits::default())
                    .unwrap();
                break finish(&mut destination, &mut calls, outcome);
            }
            crate::vm::Stop::Done(result) => break result.unwrap(),
            _ => (),
        }
    };
    assert_eq!(result, Value::Int(12));
    assert_eq!(calls, [10, 12]);
    let outcome = destination
        .run_root(&root, Some(Value::Int(3)), RunLimits::default())
        .unwrap();
    assert_eq!(
        finish(&mut destination, &mut calls, outcome),
        Value::Int(13)
    );
    assert_eq!(
        calls,
        [10, 12, 13],
        "initializer once; main's 999 never runs"
    );
    assert_eq!(source_calls, [10, 999]);
}

#[test]
fn complete_checked_source_and_captured_alias_roundtrip() {
    fn send<T: Send>() {}
    send::<Snapshot>();
    let declarations = crate::decl::Declarations::new();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let offers = Rc::new(
        Offers::<(), ()>::new(
            checked_declarations,
            Vec::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line("make: String -> (String -> String) = greeting => (who => greeting ++ who)\nmake \"hello λ\"") else { panic!("no files") };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.executable().unwrap();
    let mut machine = CheckedMachine::new(offers, None);
    assert!(matches!(
        machine.run(code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    let root = machine.retain_result().unwrap();
    let generous = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let mut meter = transfer::new(generous).unwrap();
    let run = Owner::new(
        machine
            .transfer_export(
                &root.value,
                root.origin.as_ref().unwrap(),
                true,
                &mut meter,
            )
            .unwrap(),
    );
    let mut snapshot =
        Snapshot::freeze(run.0.as_ref().unwrap(), &mut meter).unwrap();
    let exported = meter.finish();
    assert!(exported.bytes > "hello λ".len());
    let original = run.0.as_ref().unwrap();
    let Value::Function(function) = &original.root else {
        panic!("closure")
    };
    let Value::Text(original_text) = &function.captures[0] else {
        panic!("captured text")
    };
    assert!(original.program.constants.iter().any(|value| matches!(value, Value::Text(text) if Rc::ptr_eq(text, original_text))));
    std::thread::spawn(move || {
        let mut meter = transfer::new(generous).unwrap();
        let restored = Owner::new(snapshot.thaw(&mut meter).unwrap());
        let restored = restored.0.as_ref().unwrap();
        let Value::Function(function) = &restored.root else { panic!("restored closure") };
        let Value::Text(text) = &function.captures[0] else { panic!("restored capture") };
        assert_eq!(text.as_str(), "hello λ");
        assert!(restored.program.constants.iter().any(|value| matches!(value, Value::Text(constant) if Rc::ptr_eq(constant, text))));
        let shape = restored.shapes[function.body].as_ref().unwrap();
        assert_eq!(shape.source_node, restored.program.bodies[function.body].node);
        assert_eq!(restored.program.bodies[function.body].captures, 1);
        let decoded = meter.finish();
        assert_eq!(decoded.bytes, exported.bytes, "independent source bytes");
        assert_eq!(decoded.payload, exported.payload, "independent decoded payload");
        assert_eq!(decoded.depth, exported.depth, "independent maximum depth");
    }).join().unwrap();
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one identity fixture compares pack, association, witness and cache aliases across threads"
)]
fn owned_graph_preserves_pack_associations_and_witness_array_classes() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("io", "pub type resource File").unwrap();
    let offers = Rc::new(
        Offers::<(), ()>::new(
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap(),
            Vec::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(first)) = session.line("use io\nkeep: io.File -> io.File = x => x\nf: Integer -> Integer = n => n\nf") else { panic!("genuine source") };
    let mut machine = CheckedMachine::new(offers, None);
    let _ = machine
        .run(first.executable().unwrap(), RunLimits::default())
        .unwrap();
    let Outcome::Done(Ok(second)) = session.line("f") else {
        panic!("genuine cached source")
    };
    let _ = machine
        .run(second.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let mut meter = transfer::new(limits).unwrap();
    let mut run = Owner::new(
        machine
            .transfer_export(
                &root.value,
                root.origin.as_ref().unwrap(),
                true,
                &mut meter,
            )
            .unwrap(),
    );
    let table = run.get().catalog.tables.borrow();
    let stamps = table
        .resource_cache
        .transfer_snapshot(table.meanings.len(), &mut meter)
        .unwrap();
    let (meaning, stamp) = stamps.first().cloned().unwrap();
    drop(table);
    let source_stamp = Rc::as_ptr(&stamp) as usize;
    let checked = Rc::new(crate::value::Packed::checked(
        crate::hir::Type::Unit,
        crate::hir::Type::Unit,
        Value::Unit,
        alloc::vec![(meaning, Rc::clone(&stamp))],
    ));
    let copied = Rc::new((*checked).clone());
    let distinct = Rc::new(crate::value::Packed::checked(
        crate::hir::Type::Unit,
        crate::hir::Type::Unit,
        Value::Unit,
        alloc::vec![(meaning, stamp)],
    ));
    let (source, target) = checked.roots();
    let witnesses: Rc<Witnesses> =
        Rc::from(alloc::vec![(0, Rc::clone(&source))]);
    let equal_witnesses: Rc<Witnesses> =
        Rc::from(alloc::vec![(0, Rc::clone(&source))]);
    let Value::Function(function) = &run.get().root else {
        panic!("original function")
    };
    let mut function = (**function).clone();
    function.guards = alloc::vec![
        crate::value::Guard {
            spot: 0,
            entry: 0,
            predicate: crate::hir::Predicate::All(Vec::new()),
            witnesses: Rc::clone(&witnesses)
        },
        crate::value::Guard {
            spot: 0,
            entry: 0,
            predicate: crate::hir::Predicate::All(Vec::new()),
            witnesses
        },
        crate::value::Guard {
            spot: 0,
            entry: 0,
            predicate: crate::hir::Predicate::All(Vec::new()),
            witnesses: equal_witnesses
        },
    ];
    // Mechanical identity stress over a genuine checked source owner. The
    // extra guard/packs are a private fixture, never an execution permit.
    core::mem::replace(&mut run.0.as_mut().unwrap().root, Value::Unit)
        .release();
    run.0.as_mut().unwrap().root = Value::Tuple(Rc::new(alloc::vec![
        Value::Packed(Rc::clone(&checked)),
        Value::Packed(checked),
        Value::Packed(copied),
        Value::Packed(distinct),
        Value::Meaning(source),
        Value::Meaning(target),
        Value::Function(Rc::new(function))
    ]));
    let mut snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
    std::thread::spawn(move || {
        let mut meter = transfer::new(limits).unwrap();
        let restored = Owner::new(snapshot.thaw(&mut meter).unwrap());
        let Value::Tuple(values) = &restored.get().root else {
            panic!("identity tuple")
        };
        let (
            Value::Packed(a),
            Value::Packed(alias),
            Value::Packed(b),
            Value::Packed(c),
            Value::Meaning(source),
            Value::Meaning(target),
            Value::Function(function),
        ) = (
            &values[0], &values[1], &values[2], &values[3], &values[4],
            &values[5], &values[6],
        )
        else {
            panic!("identity fixture")
        };
        assert!(Rc::ptr_eq(a, alias));
        assert!(!Rc::ptr_eq(a, b));
        assert!(core::ptr::eq(
            a.association().unwrap(),
            b.association().unwrap()
        ));
        assert!(!core::ptr::eq(
            a.association().unwrap(),
            c.association().unwrap()
        ));
        let (a_source, a_target) = a.roots();
        assert!(Rc::ptr_eq(&a_source, source));
        assert!(Rc::ptr_eq(&a_target, target));
        assert!(Rc::ptr_eq(
            &function.guards[0].witnesses,
            &function.guards[1].witnesses
        ));
        assert!(!Rc::ptr_eq(
            &function.guards[0].witnesses,
            &function.guards[2].witnesses
        ));
        assert!(Rc::ptr_eq(&function.guards[0].witnesses[0].1, source));
        let tables = restored.get().catalog.tables.borrow();
        let entries = tables
            .resource_cache
            .transfer_snapshot(tables.meanings.len(), &mut meter)
            .unwrap();
        let stamp = &a.association().unwrap().bindings[0].1;
        assert_ne!(Rc::as_ptr(stamp) as usize, source_stamp);
        assert!(entries
            .iter()
            .any(|(index, cached)| *index == meaning
                && Rc::ptr_eq(cached, stamp)));
    })
    .join()
    .unwrap();
}
#[test]
fn retargeted_writer_exports_bodies_without_delivery_input() {
    let declarations = crate::decl::Declarations::new();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let offers = Rc::new(
        Offers::<(), ()>::new(
            checked_declarations,
            Vec::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
    for text in [
        "type P: Show { n: Integer }",
        "g: () -> String = u => (P 1).show",
        "h = g",
    ] {
        let Outcome::Done(Ok(report)) = session.line(text) else {
            panic!("setup")
        };
        assert!(report.diagnostics().is_empty());
        let _ = machine
            .run(report.executable().unwrap(), RunLimits::default())
            .unwrap();
    }
    let Outcome::Done(Ok(writer)) =
        session.line("impl P: Show { show = self => \"written\" }\nh")
    else {
        panic!("writer")
    };
    let code = writer.executable().unwrap();
    assert!(!code.1.as_ref().unwrap().is_empty());
    let Outcome::Done(Ok(ahead)) = session.line("0") else {
        panic!("ahead")
    };
    assert!(ahead.diagnostics().is_empty());
    let _ = machine.run(code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits::default();
    let mut meter = transfer::new(limits).unwrap();
    let run = Owner::new(
        machine
            .transfer_export(
                &root.value,
                root.origin.as_ref().unwrap(),
                true,
                &mut meter,
            )
            .unwrap(),
    );
    assert!(Rc::ptr_eq(
        &run.get().code,
        &machine.terminal_code().unwrap().0
    ));
    let definitions = run.get().program.definitions.clone();
    let bodies = run.get().program.bodies.len();
    let mut snapshot = Snapshot::freeze(run.get(), &mut meter).unwrap();
    let mut meter = transfer::new(limits).unwrap();
    let restored = Owner::new(snapshot.thaw(&mut meter).unwrap());
    assert_eq!(restored.get().program.definitions, definitions);
    assert_eq!(restored.get().program.bodies.len(), bodies);
    let packet = machine.export(&root, limits).unwrap();
    let (mut destination, root) =
        CheckedMachine::import(packet, offers, None, limits).unwrap_or_else(
            |error| panic!("import refused: {:?}", error.into_parts().1),
        );
    assert!(
        matches!(destination.run_root(&root, Some(Value::Unit), RunLimits::default()).unwrap(), Outcome::Done(Ok(Value::Text(text))) if text.as_str() == "written")
    );
}

#[test]
fn imported_code_never_lowers_unrelated_definitions() {
    fn counts(code: &crate::admit::Executable) -> (usize, usize) {
        let program = &code.0.program;
        (
            program.definitions.iter().flatten().count(),
            program.bodies.len(),
        )
    }
    let declarations = crate::decl::Declarations::new();
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let offers = Rc::new(
        Offers::<(), ()>::new(
            checked_declarations,
            Vec::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
    let Outcome::Done(Ok(unused)) =
        session.line("unused: () -> Integer = u => 999")
    else {
        panic!("unused definition")
    };
    let _ = machine
        .run(unused.executable().unwrap(), RunLimits::default())
        .unwrap();
    let Outcome::Done(Ok(report)) =
        session.line("f: () -> Integer = u => 7\nf")
    else {
        panic!("source")
    };
    let code = report.executable().unwrap();
    let expected = counts(code);
    assert!(
        code.0.program.definitions[0].is_none(),
        "the earlier function is not part of this artifact's lowering"
    );
    let _ = machine.run(code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    // The packet's latest catalog contains a definition the source never ran.
    let Outcome::Done(Ok(ahead)) =
        session.line("extra: () -> Integer = u => 999")
    else {
        panic!("ahead")
    };
    assert!(ahead.diagnostics().is_empty());
    let limits = TransferLimits::default();
    let packet = machine.export(&root, limits).unwrap();
    let (mut destination, root) = CheckedMachine::import(
        packet, offers, None, limits,
    )
    .unwrap_or_else(|error| panic!("import: {:?}", error.into_parts().1));
    let installed = destination.terminal_code().unwrap();
    for imported in [root.origin.as_ref().unwrap(), &installed] {
        let meter = Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
        let latest = imported.0.owner.latest(&meter).unwrap().unwrap();
        assert!(!Rc::ptr_eq(&latest, &imported.0.catalog));
        assert_eq!(counts(imported), expected, "import preserves the program");
        let after = imported.to_run(Some(&latest), &meter).unwrap();
        assert_eq!(
            counts(&after),
            expected,
            "no unrelated definition or body is lowered"
        );
    }
    assert!(matches!(
        destination
            .run_root(&root, Some(Value::Unit), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    assert_eq!(counts(&destination.terminal_code().unwrap()), expected);
}
