//! Root calls, active definitions and refusals before effects.

use super::*;

#[test]
fn root_refusals_precede_effects_and_reprofile_checks_the_active_entry() {
    let mut source = CheckedSession::new(
        header("pub echo: Integer -> Integer"),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = code(
        &mut source,
        "use io\nf: Integer -> Integer = n => io.echo n\nf",
    );
    let mut machine = CheckedMachine::new(tracing_offers(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let missing = || {
        Rc::new(
            Offers::<Vec<i64>, Reply>::new(
                CheckedDeclarations::check(
                    &header("pub echo: Integer -> Integer"),
                    &[],
                    Limits::default(),
                )
                .unwrap(),
                Vec::new(),
                OfferLimits::default(),
            )
            .unwrap(),
        )
    };
    machine
        .replace_offers(missing(), RunLimits::default())
        .unwrap();
    let fuel = machine.charged();
    assert!(matches!(
        machine.begin_root(&root, None, RunLimits::default()),
        Err(RunError::InputArity { spots: 1 })
    ));
    assert!(matches!(
        machine.begin_root(
            &root,
            Some(Value::text("wrong")),
            RunLimits::default()
        ),
        Err(RunError::InputMismatch { .. })
    ));
    assert!(matches!(
        machine.begin_root(&root, Some(Value::Int(7)), RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    let mut calls = Vec::new();
    assert!(calls.is_empty());
    machine
        .replace_offers(tracing_offers(), RunLimits::default())
        .unwrap();
    machine
        .begin_root(&root, Some(Value::Int(7)), RunLimits::default())
        .unwrap();
    let fuel = machine.charged();
    assert!(matches!(
        machine.replace_offers(missing(), RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    assert_eq!(machine.charged(), fuel);
    loop {
        match machine.next_stop(RunLimits::default()).unwrap() {
            vm::Stop::Request(_) => break,
            vm::Stop::Done(result) => {
                panic!("expected request: {result:?}")
            }
            _ => (),
        }
    }
    assert!(calls.is_empty());
    let (call, reply) = machine
        .dispatch(&mut calls, RunLimits::default())
        .unwrap()
        .into_parts();
    let outcome = machine.reply(&call, reply, RunLimits::default()).unwrap();
    assert_eq!(
        finish_trace(&mut machine, &mut calls, outcome),
        Value::Int(7)
    );
    assert_eq!(calls, [7]);
    assert!(matches!(
        machine.next_stop(RunLimits::default()),
        Err(RunError::InvalidCall)
    ));
}

#[test]
fn root_generic_input_and_runtime_faults_use_the_existing_driver() {
    let mut source = session();
    let code = code(&mut source, "identity = n => n\nidentity");
    let mut machine = CheckedMachine::new(offers(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(42)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(42)))
    ));
    machine.set_budget(Some(0));
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(42)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Err(_))
    ));
    machine.set_budget(None);
    machine
        .begin_root(&root, Some(Value::Int(7)), RunLimits::default())
        .unwrap();
    assert!(machine.abandon());
    assert!(!machine.abandon());
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(9)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(9)))
    ));
}

#[test]
fn live_prefix_root_survives_a_retired_return_line_but_not_its_definition() {
    let mut source = session();
    let Outcome::Done(Ok(definition)) =
        source.line("f: Integer -> Integer = n => n + 1")
    else {
        panic!("definition")
    };
    let mut machine = CheckedMachine::new(offers(), None);
    let _ = machine
        .run(definition.executable().unwrap(), RunLimits::default())
        .unwrap();
    let Outcome::Done(Ok(returned)) = source.line("f") else {
        panic!("return line")
    };
    let _ = machine
        .run(returned.executable().unwrap(), RunLimits::default())
        .unwrap();
    let root = machine.retain_result().unwrap();
    let withdrawn = source
        .withdraw(returned.accepted().unwrap())
        .unwrap()
        .unwrap();
    machine.withdraw(&withdrawn).unwrap();
    let Outcome::Done(Ok(unjoined)) =
        source.line("g: String -> String = s => s")
    else {
        panic!("reused source positions")
    };
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    assert!(matches!(
        machine
            .run_root(&root, Some(Value::Int(7)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(8)))
    ));
    let packet = machine.export(&root, limits).unwrap();
    let (mut destination, imported_root) =
        unwrap_import(CheckedMachine::import(packet, offers(), None, limits));
    assert!(matches!(
        destination
            .run_root(&imported_root, Some(Value::Int(7)), RunLimits::default())
            .unwrap(),
        Outcome::Done(Ok(Value::Int(8)))
    ));
    source
        .withdraw(unjoined.accepted().unwrap())
        .unwrap()
        .unwrap();
    let mut retired_source = session();
    let Outcome::Done(Ok(retired)) =
        retired_source.line("f: Integer -> Integer = n => n + 1\nf")
    else {
        panic!("retirable definition")
    };
    let mut retired_machine = CheckedMachine::new(offers(), None);
    let _ = retired_machine
        .run(retired.executable().unwrap(), RunLimits::default())
        .unwrap();
    let retired_root = retired_machine.retain_result().unwrap();
    let withdrawn = retired_source
        .withdraw(retired.accepted().unwrap())
        .unwrap()
        .unwrap();
    retired_machine.withdraw(&withdrawn).unwrap();
    assert!(matches!(
        retired_machine.begin_root(
            &retired_root,
            Some(Value::Int(7)),
            RunLimits::default()
        ),
        Err(RunError::StaleContext { .. })
    ));
    let refusal = retired_machine.export(&retired_root, limits).err();
    assert!(
        matches!(
            refusal,
            Some(TransferError::Run(RunError::StaleContext { .. }))
        ),
        "{refusal:?}"
    );
}
