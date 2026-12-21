//! Data and callable packet ownership, quiescence and retry after refusal.

use super::*;

#[test]
fn data_packet_moves_between_two_real_owner_threads() {
    fn assert_send<T: Send>() {}
    assert_send::<TransferPacket>();
    let packet = std::thread::spawn(|| {
        let mut source = session();
        let code = code(
            &mut source,
            "s = \"hello λ\\0\"\n(s, [s, s], 18446744073709551616)",
        );
        let mut machine = CheckedMachine::new(offers(), None);
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        let root = machine.retain_result().unwrap();
        machine.export(&root, TransferLimits::default()).unwrap()
    })
    .join()
    .unwrap();
    let original = packet.charges();
    std::thread::spawn(move || {
        let (mut machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            offers(),
            None,
            TransferLimits::default(),
        ));
        assert!(matches!(
            machine.run_root(&root, None, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(Value::Tuple(_)))
        ));
        let returned =
            machine.export(&root, TransferLimits::default()).unwrap();
        assert_eq!(returned.charges().bytes, original.bytes);
        assert_eq!(returned.charges().payload, original.payload);
    })
    .join()
    .unwrap();
}

#[test]
fn failed_import_returns_the_original_packet_for_retry() {
    let mut source = session();
    let code = code(&mut source, "[\"kept\", \"λ\"]");
    let mut machine = CheckedMachine::new(offers(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let charges = packet.charges();
    let failure = CheckedMachine::import(
        packet,
        offers(),
        None,
        TransferLimits {
            bytes: 0,
            ..TransferLimits::default()
        },
    );
    let Err(failure) = failure else {
        panic!("zero bytes refused")
    };
    let (packet, error) = failure.into_parts();
    assert!(matches!(error, TransferError::LimitExceeded { .. }));
    assert_eq!(packet.charges(), charges);
    let (destination, root) = unwrap_import(CheckedMachine::import(
        packet,
        offers(),
        None,
        TransferLimits::default(),
    ));
    assert_eq!(
        destination
            .export(&root, TransferLimits::default())
            .unwrap()
            .charges()
            .bytes,
        charges.bytes
    );
}

#[test]
fn source_owner_and_quiescence_are_required() {
    let mut source = session();
    let code = code(&mut source, "\"owned\"");
    let mut machine = CheckedMachine::new(offers(), None);
    assert!(matches!(
        machine.retain_result(),
        Err(RunError::InvalidCall)
    ));
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let mut foreign = CheckedMachine::new(offers(), None);
    assert!(matches!(
        foreign.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::InvalidCall))
    ));
    assert!(matches!(
        foreign.begin_root(&root, None, RunLimits::default()),
        Err(RunError::InvalidCall)
    ));
    machine.begin(&code, RunLimits::default()).unwrap();
    assert!(matches!(
        machine.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::RunPaused))
    ));
}

#[test]
fn destination_profile_refusal_returns_callable_packet_without_effects() {
    const SIGNATURE: &str = "pub echo: Integer -> Integer";
    let source_calls = Rc::new(Cell::new(0));
    let mut source = CheckedSession::new(
        header(SIGNATURE),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = code(
        &mut source,
        "use io\ngo: Integer -> Integer = n => io.echo n\ngo",
    );
    let preparation = code.preparation_charges();
    let mut machine = CheckedMachine::new(
        counting_offers(SIGNATURE, true, Rc::clone(&source_calls)),
        None,
    );
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    let destination_calls = Rc::new(Cell::new(0));
    let Err(failure) = CheckedMachine::import(
        packet,
        counting_offers(SIGNATURE, false, Rc::clone(&destination_calls)),
        None,
        limits,
    ) else {
        panic!("missing destination binding")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(error, TransferError::Run(RunError::MissingMember { .. })),
        "{error:?}"
    );
    assert_eq!(packet.charges(), charges);
    let Err(failure) = CheckedMachine::import(
        packet,
        counting_offers(
            "pub echo: String -> String",
            true,
            Rc::clone(&destination_calls),
        ),
        None,
        limits,
    ) else {
        panic!("incompatible destination contract")
    };
    let (packet, error) = failure.into_parts();
    assert!(
        matches!(
            error,
            TransferError::Run(RunError::IncompatibleDeclaration { .. })
        ),
        "{error:?}"
    );
    assert_eq!(packet.charges(), charges);
    let (_destination, _root) = unwrap_import(CheckedMachine::import(
        packet,
        counting_offers(SIGNATURE, true, Rc::clone(&destination_calls)),
        None,
        limits,
    ));
    assert_eq!(source_calls.get(), 0);
    assert_eq!(destination_calls.get(), 0);
    assert_eq!(code.preparation_charges(), preparation);
    assert_eq!(machine.export(&root, limits).unwrap().charges(), charges);
}
