use super::proof::RetainedProof;
use super::*;
use crate::admit::{
    CheckedSession, Limits, OfferLimits, ProducerLimits, RunLimits,
    TransferLimits,
};
use crate::infer::catalog::CheckedDeclarations;

fn prove(
    machine: &CheckedMachine<'_, (), ()>,
    root: &Value,
    input: &Value,
    coverage: Option<&super::super::transfer::source::Coverage>,
) -> Result<(), RunError> {
    use crate::admit::machine::{prepare_root, root_application};
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let installed = machine.installed.as_ref().unwrap();
    let modules =
        alloc::vec![false; installed.catalog.tables.borrow().modules.len()];
    let prepared = prepare_root(
        &machine.machine,
        &installed.code,
        &installed.bodies,
        &installed.catalog,
        &modules,
        &meter,
    )?;
    let shape = root_application(
        prepared.program(),
        prepared.shapes(),
        root,
        true,
        &meter,
    )?
    .unwrap();
    let mut roots = super::super::graph::InputRoots::collect(
        input,
        &shape.parameters()[0],
        &prepared.program().tables.borrow(),
        prepared.prelude(),
        &meter,
    )?;
    roots.callables.extend(
        super::super::graph::InputRoots::retained(
            root,
            &prepared.program().tables.borrow(),
            &meter,
        )?
        .callables,
    );
    machine
        .prove_retained(
            &machine.offers,
            &prepared,
            roots,
            Some((root, Some(input))),
            RetainedProof {
                coverage,
                target: prepared.target_catalog(),
                joining: true,
            },
            &meter,
        )
        .map(|_| ())
}

#[test]
fn imported_coverage_survives_a_join_and_is_rechecked_on_reprofile() {
    let offers = super::test_host::offers(&[], &[], None);
    let mut source = CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(Ok(report)) = source.line("n => n + 1")
    else {
        panic!("anonymous root")
    };
    let mut machine = CheckedMachine::new(Rc::clone(&offers), None);
    let crate::embed::Outcome::Done(Ok(Value::Function(function))) = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap()
    else {
        panic!("function")
    };
    let body = function.body;
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let (mut destination, root) = CheckedMachine::import(
        packet,
        Rc::clone(&offers),
        None,
        TransferLimits::default(),
    )
    .unwrap_or_else(|failure| panic!("import: {:?}", failure.into_parts().1));
    let code = destination.installed.as_ref().unwrap().code.clone();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let prepared = destination.prepare_code(&code, &meter).unwrap();
    let program = prepared.program();
    let (bodies, constants) = (program.bodies.len(), program.constants.len());
    let stores: Vec<_> = program.bodies[program.main]
        .blocks
        .iter()
        .flat_map(|block| &block.statements)
        .filter_map(|statement| match statement {
            crate::mir::Statement::Store { definition, .. } => {
                Some(*definition)
            }
            _ => None,
        })
        .collect();
    drop(prepared);
    // Include the genuine prospective anonymous main and its stores for
    // this successful internal join; the public API exposes no Executable.
    let installed = destination.installed.as_mut().unwrap();
    let coverage = Rc::get_mut(installed.coverage.as_mut().unwrap()).unwrap();
    coverage.bodies = alloc::vec![true; bodies];
    coverage.constants = alloc::vec![true; constants];
    for definition in stores {
        coverage.globals[definition] = true;
    }
    let coverage = Rc::clone(installed.coverage.as_ref().unwrap());
    assert!(matches!(
        destination.run(&code, RunLimits::default()).unwrap(),
        crate::embed::Outcome::Done(Ok(Value::Function(_)))
    ));
    assert!(
        destination
            .installed
            .as_ref()
            .unwrap()
            .coverage
            .as_ref()
            .is_some_and(|saved| Rc::ptr_eq(saved, &coverage)),
        "a successful same-producer join must preserve its frozen coverage"
    );
    drop(coverage);
    destination
        .begin_root(&root, Some(Value::Int(7)), RunLimits::default())
        .unwrap();
    let fuel = destination.charged();
    let installed = destination.installed.as_mut().unwrap();
    let coverage = Rc::get_mut(installed.coverage.as_mut().unwrap()).unwrap();
    coverage.bodies[body] = false;
    // Corrupt coverage to check the safeguard. Replacing offers cannot
    // add code, but inconsistent coverage must still prevent replacement.
    assert!(matches!(
        destination.replace_offers(Rc::clone(&offers), RunLimits::default()),
        Err(RunError::InvalidReference { .. })
    ));
    assert_eq!(destination.charged(), fuel);
    let installed = destination.installed.as_mut().unwrap();
    Rc::get_mut(installed.coverage.as_mut().unwrap())
        .unwrap()
        .bodies[body] = true;
    loop {
        if let crate::vm::Stop::Done(value) =
            destination.next_stop(RunLimits::default()).unwrap()
        {
            assert_eq!(value.unwrap(), Value::Int(8));
            break;
        }
    }
}

#[test]
fn actual_root_input_proof_supports_generics_and_checks_later_coverage() {
    let declarations = crate::decl::Declarations::new();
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
    let mut machine = CheckedMachine::new(offers, None);
    let crate::embed::Outcome::Done(Ok(first)) =
        session.line("identity = n => n\nidentity")
    else {
        panic!("generic checked root")
    };
    let crate::embed::Outcome::Done(Ok(identity)) = machine
        .run(first.executable().unwrap(), RunLimits::default())
        .unwrap()
    else {
        panic!("generic function")
    };
    let fuel = machine.charged();
    prove(&machine, &identity, &Value::Int(7), None).unwrap();
    assert_eq!(machine.charged(), fuel);
    let crate::embed::Outcome::Done(Ok(second)) =
        session.line("secret = 7\ng: () -> Integer = _ => secret\ng")
    else {
        panic!("callback source")
    };
    let crate::embed::Outcome::Done(Ok(callback)) = machine
        .run(second.executable().unwrap(), RunLimits::default())
        .unwrap()
    else {
        panic!("callback")
    };
    let crate::embed::Outcome::Done(Ok(third)) =
        session.line("f: (() -> Integer) -> Integer = cb => cb ()\nf")
    else {
        panic!("callback-consuming root")
    };
    let code = third.executable().unwrap();
    let crate::embed::Outcome::Done(Ok(root)) =
        machine.run(code, RunLimits::default()).unwrap()
    else {
        panic!("root")
    };
    let fuel = machine.charged();
    prove(&machine, &root, &callback, None).unwrap();
    let mut meter =
        crate::admit::transfer::new(TransferLimits::default()).unwrap();
    let run = super::super::transfer::source::Owner::new(
        machine
            .transfer_export(&root, code, false, &mut meter)
            .unwrap(),
    );
    assert!(
        matches!(
            prove(&machine, &root, &callback, Some(&run.get().coverage)),
            Err(RunError::InvalidReference { .. })
        ),
        "later input cannot authorize omitted callback/global code"
    );
    assert_eq!(machine.charged(), fuel);
}

#[test]
fn imported_root_refuses_later_input_code_and_its_omitted_global() {
    use super::test_host::{declarations, offers, Host, NET};
    let mut source = CheckedSession::new(
        declarations(&[("net", NET)]),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let target_offers = offers(&[("net", NET)], &["tcp"], None);
    let mut machine = CheckedMachine::new(Rc::clone(&target_offers), None);
    let crate::embed::Outcome::Done(Ok(first)) = source.line("use net\nsecret = 7\ng: Integer -> Integer = n => net.tcp (secret + n)\ng") else { panic!("callback source") };
    let crate::embed::Outcome::Done(Ok(callback)) = machine
        .run(first.executable().unwrap(), RunLimits::default())
        .unwrap()
    else {
        panic!("callback")
    };
    let crate::embed::Outcome::Done(Ok(second)) =
        source.line("f: (Integer -> Integer) -> Integer = cb => cb 1\nf")
    else {
        panic!("root source")
    };
    let _ = machine
        .run(second.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let (mut destination, root) =
        CheckedMachine::import(packet, target_offers, None, limits)
            .unwrap_or_else(|failure| {
                panic!("import: {:?}", failure.into_parts().1)
            });
    assert_eq!(
        destination.globals().count(),
        0,
        "secret and unrelated globals were omitted"
    );
    let fuel = destination.charged();
    // The sealed imported producer cannot use ordinary begin to recover
    // omitted source main/global state. No public root-to-Code API exists.
    let imported_code = destination.installed.as_ref().unwrap().code.clone();
    assert!(matches!(
        destination.begin_with_input(
            &imported_code,
            callback.clone(),
            RunLimits::default()
        ),
        Err(RunError::InvalidReference { .. })
    ));
    assert_eq!(destination.charged(), fuel);
    assert_eq!(destination.globals().count(), 0);
    assert!(matches!(
        destination.run_root(&root, Some(callback), RunLimits::default()),
        Err(RunError::InvalidReference { .. })
    ));
    assert_eq!(destination.charged(), fuel);
    let host = Host::default();
    assert_eq!((host.tcp, host.reads, host.writes), (0, 0, 0));
    assert!(matches!(
        destination.dispatch(&mut Host::default(), RunLimits::default()),
        Err(RunError::InvalidCall)
    ));
    let fresh = crate::admit::Executable::check_source(
        "42",
        crate::decl::Declarations::new(),
        Vec::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(matches!(
        destination.run(&fresh, RunLimits::default()).unwrap(),
        crate::embed::Outcome::Done(Ok(Value::Int(42)))
    ));
    assert!(matches!(
        destination.begin_root(&root, None, RunLimits::default()),
        Err(RunError::StaleContext { .. })
    ));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "one reply transaction preserves the request, fuel and counters across refusal and recovery"
)]
fn imported_root_refuses_uncovered_reply_before_publishing_it() {
    use crate::admit::{HostCall, Offer, Transport};
    use crate::embed::{Outcome, Reply};
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("io", "pub echo: Integer -> Integer\npub give: () -> ((Integer -> Integer) * Integer)").unwrap();
    let gives = Rc::new(core::cell::Cell::new(0));
    let echoes = Rc::new(core::cell::Cell::new(0));
    let target_offers = |callback: Option<Value>| {
        let checked_declarations =
            CheckedDeclarations::check(&declarations, &[], Limits::default())
                .unwrap();
        let mut offer_rows = Vec::new();
        for (selector, member) in
            checked_declarations.members().iter().enumerate()
        {
            if member.member.name == "echo" {
                let count = Rc::clone(&echoes);
                offer_rows.push(Offer::new(
                    checked_declarations.declaration(selector).unwrap(),
                    Transport::Value,
                    move |&mut (), call: HostCall<'_>| {
                        count.set(count.get() + 1);
                        Reply::Value(Ok(call.arguments()[0].clone()))
                    },
                ));
            } else if member.member.name == "give" {
                let count = Rc::clone(&gives);
                let callback = callback.clone();
                offer_rows.push(Offer::new(
                    checked_declarations.declaration(selector).unwrap(),
                    Transport::Value,
                    move |&mut (), _: HostCall<'_>| {
                        count.set(count.get() + 1);
                        Reply::Value(
                            callback
                                .clone()
                                .map(|callback| {
                                    Value::Tuple(Rc::new(alloc::vec![
                                        callback,
                                        Value::Int(0)
                                    ]))
                                })
                                .ok_or_else(|| "no callback supplied".into()),
                        )
                    },
                ));
            }
        }
        Rc::new(
            Offers::new(
                checked_declarations,
                offer_rows,
                OfferLimits::default(),
            )
            .unwrap(),
        )
    };
    let mut source = CheckedSession::new(
        declarations.clone(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(target_offers(None), None);
    let Outcome::Done(Ok(first)) = source.line("use io\nsecret = 7\ng: Integer -> Integer = n => io.echo (secret + n)\ng") else { panic!("callback source") };
    let Outcome::Done(Ok(callback)) = machine
        .run(first.executable().unwrap(), RunLimits::default())
        .unwrap()
    else {
        panic!("callback")
    };
    let Outcome::Done(Ok(second)) = source
        .line("f: () -> ((Integer -> Integer) * Integer) = _ => io.give ()\nf")
    else {
        panic!("root source")
    };
    let _ = machine
        .run(second.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let (mut destination, root) = CheckedMachine::import(
        packet,
        target_offers(Some(callback)),
        None,
        limits,
    )
    .unwrap_or_else(|failure| panic!("import: {:?}", failure.into_parts().1));
    let outcome = destination
        .run_root(&root, Some(Value::Unit), RunLimits::default())
        .unwrap();
    assert!(matches!(outcome, Outcome::Request(_)), "{outcome:?}");
    assert_eq!((gives.get(), echoes.get()), (0, 0));
    let (call, reply) = destination
        .dispatch(&mut (), RunLimits::default())
        .unwrap()
        .into_parts();
    assert_eq!((gives.get(), echoes.get()), (1, 0));
    let fuel = destination.charged();
    assert!(matches!(
        destination.reply(&call, reply, RunLimits::default()),
        Err(RunError::InvalidReference { .. })
    ));
    assert_eq!(destination.charged(), fuel);
    assert_eq!((gives.get(), echoes.get()), (1, 0));
    assert!(matches!(
        destination.dispatch(&mut (), RunLimits::default()),
        Err(RunError::AlreadyDispatched)
    ));
    assert!(matches!(
        destination
            .reply(
                &call,
                Reply::Value(Err("declined".into())),
                RunLimits::default()
            )
            .unwrap(),
        Outcome::Done(Err(_))
    ));
    assert_eq!((gives.get(), echoes.get()), (1, 0));
}
