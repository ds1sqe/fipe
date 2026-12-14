use super::super::proof::ProvedCalls;
use super::super::*;
use super::support::{checked, meter};
use crate::admit::producer::CheckedSession;
use crate::admit::{Limits, OfferLimits, ProducerLimits};
use crate::embed::Outcome;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn native_only_callback_arguments_retain_their_actual_host_binding() {
    use super::super::super::offers::{Offer, Transport};
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub echo: a -> a").unwrap();
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            &declarations,
            &[],
            Limits::default(),
        )
        .unwrap();
    let selector = checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "echo")
        .unwrap();
    let available = Rc::new(
        Offers::new(
            checked_declarations.clone(),
            Vec::from([Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Scalar,
                |(): &mut (), _| (),
            )]),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let absent = Rc::new(
        Offers::new(
            checked_declarations,
            Vec::<Offer<'_, (), ()>>::new(),
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut owner = CheckedMachine::new(available, None);
    let missing = CheckedMachine::new(absent, None);
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let report = checked(&mut producer,
        "use host\ncallback: a -> a = value => host.echo value\n[7] | map callback");
    let code = report.executable().unwrap();
    let mut control = crate::vm::Machine::new(None);
    let outcome = control.run(&code.0.program);
    let Outcome::Request(crate::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("original map enters its actual callback: {outcome:?}");
    };
    assert_eq!(
        code.0.program.tables.borrow().declarations[declaration].label,
        "echo"
    );
    assert_eq!(arguments, [Value::Int(7)]);
    assert!(
        matches!(control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Seq(values))) if values.as_slice() == [Value::Int(7)])
    );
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
    let roots = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &proof)
        .unwrap();
    let native = trace.calls.iter().position(|call| matches!(
        program.bodies[call.site.0].blocks[call.site.1].terminator,
        crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
            if program.tables.borrow().declarations[index].label == "map")).unwrap();
    let callback = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "callback")
        .unwrap();
    let callback = program.definitions[callback].unwrap();
    assert!(trace.contexts.iter().any(|context| context.body == callback
        && context.entered_by == Some(super::super::super::graph::EnteredBy::Call(native))),
        "actual nonempty Map inputs enter their callback through the owning native call");
    let proved_calls =
        CheckedMachine::prove_calls(&owner.offers, &prepared, &trace, &proof)
            .unwrap();
    assert_eq!(proved_calls.hosts.len(), 1);
    assert!(proved_calls.deferred.is_empty());
    assert!(trace.calls.iter().any(|call|
        matches!(program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Host(_), ..})),
        "a callback used only as a Native argument still contributes its Host requirement");
    assert!(matches!(
        CheckedMachine::prove_calls(
            &missing.offers,
            &prepared,
            &trace,
            &meter()
        ),
        Err(RunError::MissingMember { .. })
    ));
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
    let ProvedCalls {
        natives, deferred, ..
    } = proved_calls;
    drop(deferred);
    drop(trace);
    let ready = prepared.finish(&natives, &proof).unwrap();
    let proof_used = proof.charges();
    let (program, bodies, code) = ready.install(&mut owner.machine);
    owner.installed =
        Some(Installed::bare(code, bodies, Rc::clone(&owner.offers)));
    assert!(
        matches!(crate::admit::machine::run_installed(&mut owner.machine),
        Outcome::Request(crate::embed::Request::Call {arguments, ..}) if arguments == [Value::Int(7)])
    );
    let (parameters, result, _) = crate::admit::machine::pending_shape(
        &owner.machine,
    )
    .expect("accepted native callback preserves its actual invocation shape");
    let integer = crate::value::Prelude::new(&program.tables.borrow())
        .integer
        .unwrap();
    assert!(
        matches!(parameters, [crate::hir::Type::Meaning {index, arguments}]
        if *index == integer && arguments.is_empty())
    );
    assert!(
        matches!(result, crate::hir::Type::Meaning {index, arguments}
        if *index == integer && arguments.is_empty())
    );
    assert!(
        matches!(owner.machine.reply(&program, crate::embed::Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Seq(values))) if values.as_slice() == [Value::Int(7)])
    );
    assert_eq!(owner.machine.charged(), control.charged());
    assert_eq!(proof.charges(), proof_used,
        "native shape capture preserves ordinary fuel without spending accepted proof quota");
}

#[test]
fn native_map_empty_inputs_do_not_invent_callback_entry() {
    native_map_unavailable_input(false);
}
#[test]
fn native_map_future_data_inputs_enter_the_callback_once() {
    native_map_unavailable_input(true);
}
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn native_map_unavailable_input(future: bool) {
    use super::super::super::offers::{Offer, Transport};
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module(
            "host",
            "pub echo: Integer -> Integer\npub items: () -> Vec<Integer>",
        )
        .unwrap();
    let checked_declarations =
        crate::infer::catalog::CheckedDeclarations::check(
            &declarations,
            &[],
            Limits::default(),
        )
        .unwrap();
    let offer_rows = checked_declarations
        .members()
        .iter()
        .enumerate()
        .filter(|(_, source)| {
            source.member.origin == crate::resolve::Origin::Host("host".into())
        })
        .map(|(selector, _)| {
            Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                |(): &mut (), _| (),
            )
        })
        .collect();
    let owner = CheckedMachine::new(
        Rc::new(
            Offers::new(
                checked_declarations,
                offer_rows,
                OfferLimits::default(),
            )
            .unwrap(),
        ),
        None,
    );
    let mut producer = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let tail = if future {
        "(host.items ()) | map callback"
    } else {
        "items: [Integer; 0] = []\nitems | map callback"
    };
    let report = checked(&mut producer, &alloc::format!(
            "use host\ncallback: Integer -> Integer = value => host.echo value\n{tail}"));
    let code = report.executable().unwrap();
    let mut control = crate::vm::Machine::new(None);
    let outcome = control.run(&code.0.program);
    if future {
        let Outcome::Request(crate::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("original collection arrival: {outcome:?}");
        };
        assert_eq!(
            code.0.program.tables.borrow().declarations[declaration].label,
            "items"
        );
        assert_eq!(arguments, [Value::Unit]);
        assert!(matches!(control.reply(&code.0.program,
                crate::embed::Reply::Value(Ok(Value::Seq(Rc::new(alloc::vec![Value::Int(7)]))))),
                Outcome::Request(crate::embed::Request::Call {arguments, ..}) if arguments == [Value::Int(7)]));
        assert!(
            matches!(control.reply(&code.0.program, crate::embed::Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Seq(values))) if values.as_slice() == [Value::Int(7)])
        );
    } else {
        assert!(
            matches!(outcome, Outcome::Done(Ok(Value::Seq(values))) if values.is_empty())
        );
    }
    let setup = meter();
    let prepared = owner.prepare_code(code, &setup).unwrap();
    let program = prepared.program();
    let references = crate::admit::machine::program_generation_references(
        program,
        prepared.shapes(),
        &[program.main],
        crate::admit::machine::ReferenceOrigins::Bodies(prepared.owners()),
        &code.0.catalog,
        &setup,
    )
    .unwrap();
    let roots = super::super::super::graph::InputRoots {
        callables: Vec::new(),
    };
    let trace = roots
        .calls_prepared(&prepared, &references, &owner.machine, &setup)
        .unwrap();
    let callback = program
        .tables
        .borrow()
        .definitions
        .iter()
        .position(|definition| definition.label == "callback")
        .unwrap();
    let callback = program.definitions[callback].unwrap();
    assert!(trace
        .contexts
        .iter()
        .any(|context| context.body == callback));
    assert_eq!(
        trace
            .contexts
            .iter()
            .filter(|context| context.body == callback
                && context.entered_by.is_some())
            .count(),
        usize::from(future),
        "an empty collection invents no element; a future data-only Host collection enters the callback once with a data element"
    );
    let native = trace.calls.iter().position(|call| matches!(
            program.bodies[call.site.0].blocks[call.site.1].terminator,
            crate::mir::Terminator::Call {callee: crate::mir::Callee::Native(index), ..}
                if program.tables.borrow().declarations[index].label == "map")).unwrap();
    assert!(
        trace.calls[native].complete,
        "a data-only Host collection is modelled before its arrival"
    );
    assert!(!CheckedMachine::prove_calls(
        &owner.offers,
        &prepared,
        &trace,
        &meter()
    )
    .unwrap()
    .hosts
    .is_empty());
    assert!(owner.machine.program().is_none());
    assert_eq!(owner.machine.charged(), 0);
}
