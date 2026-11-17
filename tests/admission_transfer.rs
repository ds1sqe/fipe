//! Transfer through authenticated public owners, with local profiles per thread.
use fipe::{
    admission::{
        CheckedMachine, CheckedSession, Entry, Executable, ImportFailure,
        Interface, Invocation, Limits, ProducerLimits, Profile, ProfileLimits,
        RunBound, RunError, RunLimits, TransferBound, TransferError,
        TransferLimits, TransferPacket, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};
use std::{cell::Cell, rc::Rc};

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
fn data_export_quotas_accept_exact_and_refuse_one_less_without_effects() {
    let signature = "pub echo: Integer -> Integer";
    let calls = Rc::new(Cell::new(0));
    let mut source = CheckedSession::new(
        header(signature),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let code = code(
        &mut source,
        "s = \"λ\\0\"\n(s, [s, s], 18446744073709551616)",
    );
    let mut machine = CheckedMachine::new(
        counting_profile(signature, true, Rc::clone(&calls)),
        None,
    );
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let charges = machine
        .export(&root, TransferLimits::default())
        .unwrap()
        .charges();
    for bound in [
        TransferBound::Bytes,
        TransferBound::Payload,
        TransferBound::Allocations,
        TransferBound::Depth,
        TransferBound::Roots,
    ] {
        let mut limits = TransferLimits::default();
        let maximum = match bound {
            TransferBound::Bytes => &mut limits.bytes,
            TransferBound::Payload => &mut limits.payload,
            TransferBound::Allocations => &mut limits.allocations,
            TransferBound::Depth => &mut limits.depth,
            TransferBound::Roots => &mut limits.roots,
        };
        *maximum = match bound {
            TransferBound::Bytes => charges.bytes,
            TransferBound::Payload => charges.payload,
            TransferBound::Allocations => charges.allocations,
            TransferBound::Depth => charges.depth,
            TransferBound::Roots => charges.roots,
        };
        assert!(*maximum > 0);
        let exact = limits;
        assert!(machine.export(&root, exact).is_ok(), "exact {bound:?}");
        match bound {
            TransferBound::Bytes => limits.bytes -= 1,
            TransferBound::Payload => limits.payload -= 1,
            TransferBound::Allocations => limits.allocations -= 1,
            TransferBound::Depth => limits.depth -= 1,
            TransferBound::Roots => limits.roots -= 1,
        }
        assert!(
            matches!(machine.export(&root, limits), Err(TransferError::LimitExceeded { bound: refused, .. }) if refused == bound),
            "one less {bound:?}"
        );
        assert_eq!(calls.get(), 0);
    }
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let mut limits = TransferLimits::default();
        match bound {
            RunBound::Nodes => limits.run.nodes = charges.run.nodes,
            RunBound::Edges => limits.run.edges = charges.run.edges,
            RunBound::Work => limits.run.work = charges.run.work,
            RunBound::Members => unreachable!(),
        }
        assert!(machine.export(&root, limits).is_ok(), "exact {bound:?}");
        match bound {
            RunBound::Nodes => limits.run.nodes -= 1,
            RunBound::Edges => limits.run.edges -= 1,
            RunBound::Work => limits.run.work -= 1,
            RunBound::Members => unreachable!(),
        }
        assert!(
            matches!(machine.export(&root, limits), Err(TransferError::Run(RunError::LimitExceeded { bound: refused, .. })) if refused == bound),
            "one less {bound:?}"
        );
        assert_eq!(calls.get(), 0);
    }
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
fn nested_resources_refuse_but_unrelated_affine_globals_are_omitted() {
    const SIGNATURE: &str = "pub type resource File\npub open: () -> File";
    let calls = Rc::new(Cell::new(0));
    let domain = fipe::value::resource::ResourceDomain::new();
    let interface =
        Interface::check(&header(SIGNATURE), &[], Limits::default()).unwrap();
    let selector = interface
        .members()
        .iter()
        .position(|member| member.member.name == "open")
        .unwrap();
    let seen = Rc::clone(&calls);
    let entry = Entry::new(
        interface.provider(selector).unwrap(),
        Transport::Value,
        move |&mut (), mut call: Invocation<'_>| {
            seen.set(seen.get() + 1);
            let ty = call.pending_resource_type().unwrap();
            Reply::Value(Ok(domain.issue(&ty, Rc::from(&b"owned-file"[..]))))
        },
    );
    let source_profile = Rc::new(
        Profile::new(interface, vec![entry], ProfileLimits::default()).unwrap(),
    );
    let mut source = CheckedSession::new(
        header(SIGNATURE),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(source_profile, None);
    let first = code(&mut source, "use io\nowned = io.open ()\nowned");
    assert!(matches!(
        machine.run(&first, RunLimits::default()).unwrap(),
        Outcome::Request(_)
    ));
    assert_eq!(calls.get(), 0);
    let (call, reply) = machine
        .dispatch(&mut (), RunLimits::default())
        .unwrap()
        .into_parts();
    assert!(matches!(
        machine.reply(&call, reply, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Resource(_)))
    ));
    assert_eq!(calls.get(), 1);
    calls.set(0);
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    for text in [
        "nested = [[owned]]\nnested",
        "make = captured => (_ => captured)\nmake owned",
    ] {
        let code = code(&mut source, text);
        assert!(matches!(
            machine.run(&code, RunLimits::default()).unwrap(),
            Outcome::Done(Ok(_))
        ));
        let root = machine.retain_result().unwrap();
        assert!(matches!(
            machine.export(&root, limits),
            Err(TransferError::Affinity { .. })
        ));
        assert_eq!(calls.get(), 0, "refusal cannot call the issuer");
    }
    let code = code(&mut source, "pure: Integer -> Integer = n => n + 1\npure");
    let _ = machine.run(&code, RunLimits::default()).unwrap();
    let root = machine.retain_result().unwrap();
    let packet = machine.export(&root, limits).unwrap();
    let (destination, _root) =
        unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
    assert!(
        destination
            .globals()
            .all(|(_, value)| !matches!(value, Value::Resource(_))),
        "omitted resources are unavailable"
    );
    assert_eq!(calls.get(), 0);
}

#[test]
fn callable_packet_reconstructs_checked_source_on_another_thread() {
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
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    std::thread::spawn(move || {
        let (machine, root) = unwrap_import(CheckedMachine::import(
            packet,
            profile(),
            None,
            limits,
        ));
        let copied = machine.export(&root, limits).unwrap();
        assert_eq!(copied.charges().bytes, charges.bytes);
        assert_eq!(copied.charges().payload, charges.payload);
    })
    .join()
    .unwrap();
}

fn header(signature: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("io", signature).unwrap();
    declarations
}

fn counting_profile(
    signature: &str,
    bound: bool,
    calls: Rc<Cell<usize>>,
) -> Rc<Profile<'static, (), Reply>> {
    let interface =
        Interface::check(&header(signature), &[], Limits::default()).unwrap();
    let entries = if bound {
        let selector = interface
            .members()
            .iter()
            .position(|member| member.member.name == "echo")
            .unwrap();
        vec![Entry::new(
            interface.provider(selector).unwrap(),
            Transport::Value,
            move |&mut (), call: Invocation<'_>| {
                calls.set(calls.get() + 1);
                Reply::Value(Ok(call.arguments()[0].clone()))
            },
        )]
    } else {
        Vec::new()
    };
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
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
        counting_profile(SIGNATURE, true, Rc::clone(&source_calls)),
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
        counting_profile(SIGNATURE, false, Rc::clone(&destination_calls)),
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
        counting_profile(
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
            TransferError::Run(RunError::IncompatibleInterface { .. })
        ),
        "{error:?}"
    );
    assert_eq!(packet.charges(), charges);
    let (_destination, _root) = unwrap_import(CheckedMachine::import(
        packet,
        counting_profile(SIGNATURE, true, Rc::clone(&destination_calls)),
        None,
        limits,
    ));
    assert_eq!(source_calls.get(), 0);
    assert_eq!(destination_calls.get(), 0);
    assert_eq!(code.preparation_charges(), preparation);
    assert_eq!(machine.export(&root, limits).unwrap().charges(), charges);
}

#[test]
fn recursive_code_global_and_nominal_type_survive_snapshot() {
    let mut source = session();
    let code = code(&mut source, "type Tree { Leaf(value: Integer), Branch(children: Vec<Tree>) }\ndown: Integer -> Integer = n => if n == 0 { 0 } else { down (n - 1) }\n(down, Branch [Leaf 7])");
    let mut machine = CheckedMachine::new(profile(), None);
    assert!(matches!(
        machine.run(&code, RunLimits::default()).unwrap(),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    let root = machine.retain_result().unwrap();
    let limits = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let packet = machine.export(&root, limits).unwrap();
    let charges = packet.charges();
    let (machine, root) =
        unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
    let rebuilt = machine.export(&root, limits).unwrap();
    assert_eq!(rebuilt.charges().bytes, charges.bytes);
    assert_eq!(rebuilt.charges().payload, charges.payload);
}

#[test]
fn live_prefix_root_survives_a_retired_return_line_but_not_its_definition() {
    let mut source = session();
    let Outcome::Done(Ok(definition)) =
        source.line("f: Integer -> Integer = n => n + 1")
    else {
        panic!("definition")
    };
    let mut machine = CheckedMachine::new(profile(), None);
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
    let packet = machine.export(&root, limits).unwrap();
    let (_destination, _root) =
        unwrap_import(CheckedMachine::import(packet, profile(), None, limits));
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
    let mut retired_machine = CheckedMachine::new(profile(), None);
    let _ = retired_machine
        .run(retired.executable().unwrap(), RunLimits::default())
        .unwrap();
    let retired_root = retired_machine.retain_result().unwrap();
    let withdrawn = retired_source
        .withdraw(retired.accepted().unwrap())
        .unwrap()
        .unwrap();
    retired_machine.withdraw(&withdrawn).unwrap();
    let refusal = retired_machine.export(&retired_root, limits).err();
    assert!(
        matches!(
            refusal,
            Some(TransferError::Run(RunError::StaleContext { .. }))
        ),
        "{refusal:?}"
    );
}
