//! Transfer through authenticated public owners, with local profiles per thread.
use fipe::{
    admission::{
        CheckedMachine, CheckedSession, Executable, ImportFailure, Interface,
        Limits, ProducerLimits, Profile, ProfileLimits, RunError, RunLimits,
        TransferError, TransferLimits, TransferPacket,
    },
    check,
    decl::Declarations,
    embed::Outcome,
    value::Value,
};
use std::rc::Rc;

fn profile() -> Rc<Profile<'static, (), ()>> {
    let interface =
        Interface::check(&Declarations::new(), &[], Limits::default()).unwrap();
    Rc::new(
        Profile::new(interface, Vec::new(), ProfileLimits::default()).unwrap(),
    )
}

fn session() -> CheckedSession {
    CheckedSession::new(
        Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn code(session: &mut CheckedSession, source: &str) -> Executable {
    let Outcome::Done(report) = session.line(source) else {
        panic!("no files")
    };
    report.unwrap().into_executable().expect("checked source")
}

fn unwrap_import<T>(result: Result<T, ImportFailure>) -> T {
    result.unwrap_or_else(|error| {
        panic!("import refused: {:?}", error.into_parts().1)
    })
}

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
        let mut machine = CheckedMachine::new(profile(), None);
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
        let (machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            profile(),
            None,
            TransferLimits::default(),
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
    let mut machine = CheckedMachine::new(profile(), None);
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, TransferLimits::default()).unwrap();
    let charges = packet.charges();
    let failure = CheckedMachine::import(
        packet,
        profile(),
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
        profile(),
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
    let mut machine = CheckedMachine::new(profile(), None);
    assert!(matches!(
        machine.retain_result(),
        Err(RunError::InvalidCall)
    ));
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let foreign = CheckedMachine::new(profile(), None);
    assert!(matches!(
        foreign.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::InvalidCall))
    ));
    machine.begin(&code, RunLimits::default()).unwrap();
    assert!(matches!(
        machine.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::RunPaused))
    ));
}

#[test]
fn unsupported_callable_is_refused_before_any_execution() {
    let mut source = session();
    let code = code(
        &mut source,
        "identity: Integer -> Integer = n => n\nidentity",
    );
    let mut machine = CheckedMachine::new(profile(), None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Function(_)))
    ));
    let root = machine.retain_result().unwrap();
    assert!(matches!(
        machine.export(&root, TransferLimits::default()),
        Err(TransferError::Run(RunError::Incomplete { .. }))
    ));
}
