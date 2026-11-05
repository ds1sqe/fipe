//! Custom Host harness and checked entry (C7 `begin`/`begin_with_input`)
//! tests in the C8 refusal order.
use super::{
    test_host::{declarations, drive, profile, Host, IO, NET},
    CheckedMachine, RunError,
};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        Limits, ProducerLimits, RunLimits,
    },
    embed::{Outcome, Reply},
    value::Value,
    vm::{Machine, Stop},
};
use alloc::{format, rc::Rc, string::String};

fn session(modules: &[(&str, &str)]) -> CheckedSession {
    CheckedSession::new(
        declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn checked(source: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}
/// The whole legacy Machine state, including waiting, stops, caches and fuel.
fn snapshot(machine: &CheckedMachine<'_, Host, Reply>) -> String {
    format!("{:?}", machine.machine)
}
/// The source catalog selector a `MissingMember` refusal names for tcp.
fn source_tcp(code: &Executable) -> usize {
    code.0
        .catalog
        .interface
        .members()
        .iter()
        .position(|source| source.member.name == "tcp")
        .unwrap()
}
const BOTH: &[(&str, &str)] = &[("io", IO), ("net", NET)];

#[test]
fn custom_host_issues_genuine_resource_and_counts_effects() {
    let mut source = session(&[("io", IO)]);
    let code =
        checked(&mut source, "use io\n(io.write 7, io.read (), io.open ())");
    let profile = profile(&[("io", IO)], &["read", "write", "open"], None);
    let mut host = Host::default();
    let mut machine = Machine::new(None);
    machine.begin(&code.0.program);
    let request = loop {
        match machine.next_stop() {
            Stop::Request(request) => break request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    };
    assert_eq!(
        (host.writes, host.reads, host.file.len(), host.issued.len()),
        (0, 0, 0, 0),
        "profile construction and reaching a request run no handler"
    );
    let reply =
        super::test_host::dispatch(&profile, &mut host, &machine, &request);
    assert_eq!((host.writes, host.file.as_slice()), (1, &[7][..]));
    machine.answer(reply);
    let (result, _) = drive(&mut machine, &profile, &mut host);
    assert_eq!((host.writes, host.reads, host.issued.len()), (1, 1, 1));
    let Ok(Value::Tuple(parts)) = result else {
        panic!("custom Host run completes: {result:?}")
    };
    assert_eq!(parts[0], Value::Unit);
    assert_eq!(parts[1], Value::Int(1));
    assert_eq!(parts[2], host.issued[0], "the issued resource round-trips");
    let Value::Resource(issued) = &parts[2] else {
        panic!("a genuine resource")
    };
    let registered = crate::value::resource::ResourceType::registered(
        &code.0.program.tables.borrow(),
        "io",
        "File",
    )
    .unwrap();
    assert_eq!(
        issued.resource_type(),
        &registered,
        "issued from the original pending witness"
    );
}

/// Line 1 makes a capturing callback that calls `net.tcp`; it runs under a
/// profile that registers tcp. Returns the genuine closure value.
fn callback(
    source: &mut CheckedSession,
) -> (CheckedMachine<'static, Host, Reply>, Value) {
    let code = checked(
        source,
        "use net\nmake: Integer -> (Integer -> Integer) = k => (x => net.tcp (x + k))\nmake 7",
    );
    let mut owner =
        CheckedMachine::new(profile(BOTH, &["read", "tcp"], None), None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let full = Rc::clone(&owner.profile);
    let (result, _) = drive(&mut owner.machine, &full, &mut Host::default());
    let Ok(value @ Value::Function(_)) = result else {
        panic!("genuine returned callback: {result:?}")
    };
    (owner, value)
}
const APPLY: &str =
    "use io\napply: (Integer -> Integer) -> Integer = f => f 1\napply";

#[test]
fn input_arity_refusal_precedes_missing_member() {
    let mut source = session(BOTH);
    let none = checked(&mut source, "use net\nnet.tcp 1");
    let two = checked(&mut source, "use net\npair: Integer -> Integer -> Integer = x => (y => net.tcp (x + y))\npair");
    let mut owner = CheckedMachine::new(profile(BOTH, &["read"], None), None);
    let before = snapshot(&owner);
    assert_eq!(
        owner.begin_with_input(&none, Value::Int(1), RunLimits::default()),
        Err(RunError::InputArity { spots: 0 })
    );
    assert_eq!(
        owner.begin_with_input(&two, Value::Int(1), RunLimits::default()),
        Err(RunError::InputArity { spots: 2 })
    );
    assert!(
        matches!(
            owner.begin(&none, RunLimits::default()),
            Err(RunError::MissingMember { .. })
        ),
        "the same code without input reaches its membership refusal"
    );
    assert_eq!(snapshot(&owner), before);
}

#[test]
fn wrong_top_type_function_input_is_input_mismatch() {
    let mut source = session(BOTH);
    let (mut owner, function) = callback(&mut source);
    let code =
        checked(&mut source, "use io\nf: Integer -> Integer = x => x + 1\nf");
    owner.profile = profile(BOTH, &["read"], None);
    let before = snapshot(&owner);
    assert!(
        matches!(
            owner.begin_with_input(&code, function, RunLimits::default()),
            Err(RunError::InputMismatch { .. })
        ),
        "a function where Integer is expected cannot execute, so its absent tcp is not reported"
    );
    assert_eq!(snapshot(&owner), before);
}

#[test]
fn malformed_callback_input_is_invalid_input_reference() {
    let mut source = session(BOTH);
    let (mut owner, function) = callback(&mut source);
    let code = checked(&mut source, APPLY);
    let Value::Function(closure) = &function else {
        unreachable!()
    };
    assert!(matches!(closure.captures.as_slice(), [Value::Int(7)]));
    let mut forged = closure.as_ref().clone();
    forged.captures[0] = Value::Text(Rc::new(String::from("seven")));
    let forged = Value::Function(Rc::new(forged));
    for registered in [&["read", "tcp"][..], &["read"][..]] {
        owner.profile = profile(BOTH, registered, None);
        let before = snapshot(&owner);
        assert!(
            matches!(
                owner.begin_with_input(&code, forged.clone(), RunLimits::default()),
                Err(RunError::InvalidInputReference { .. })
            ),
            "a correctly typed callback with a wrong capture is refused before membership"
        );
        assert_eq!(snapshot(&owner), before);
    }
}

#[test]
fn valid_callback_with_absent_member_is_missing_member() {
    let mut source = session(BOTH);
    let (mut owner, function) = callback(&mut source);
    let code = checked(&mut source, APPLY);
    owner.profile = profile(BOTH, &["read"], None);
    let before = snapshot(&owner);
    let tcp = source_tcp(&code);
    let refused =
        owner.begin_with_input(&code, function.clone(), RunLimits::default());
    assert!(
        matches!(refused, Err(RunError::MissingMember { required, .. }) if required == tcp),
        "{refused:?}"
    );
    assert_eq!(snapshot(&owner), before);
    // The same input admits once tcp is registered, and runs as legacy does.
    let full = profile(BOTH, &["read", "tcp"], None);
    owner.profile = Rc::clone(&full);
    owner
        .begin_with_input(&code, function.clone(), RunLimits::default())
        .unwrap();
    let mut host = Host::default();
    let checked = drive(&mut owner.machine, &full, &mut host);
    assert_eq!(checked.0, Ok(Value::Int(1008)));
    assert_eq!(host.tcp, 1);
}

#[test]
fn refused_entry_preserves_entire_old_machine_and_fuel() {
    let mut source = session(BOTH);
    let running = checked(&mut source, "use io\n(io.read ()) + (io.read ())");
    let missing = checked(&mut source, "use net\nnet.tcp 1");
    let arity = checked(&mut source, "use io\nio.read ()");
    let typed =
        checked(&mut source, "use io\nf: Integer -> Integer = x => x + 1\nf");
    let profile = profile(BOTH, &["read"], None);
    let mut owner = CheckedMachine::new(Rc::clone(&profile), Some(1_000_000));
    owner.begin(&running, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let request = loop {
        match owner.machine.next_stop() {
            Stop::Request(request) => break request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    };
    let reply = super::test_host::dispatch(
        &profile,
        &mut host,
        &owner.machine,
        &request,
    );
    owner.machine.answer(reply);
    let request = loop {
        match owner.machine.next_stop() {
            Stop::Request(request) => break request,
            Stop::Done(result) => panic!("the second read: {result:?}"),
            _ => (),
        }
    };
    let fuel = owner.machine.charged();
    assert!(fuel > 0);
    let program = Rc::clone(&owner.installed.as_ref().unwrap().code.0.owner);
    let before = snapshot(&owner);
    assert!(crate::vm::admission::pending_shape(&owner.machine).is_some());
    let refusals = [
        owner.begin(&missing, RunLimits::default()),
        owner.begin_with_input(&arity, Value::Int(1), RunLimits::default()),
        owner.begin_with_input(&typed, Value::Unit, RunLimits::default()),
        owner.begin(
            &running,
            RunLimits {
                work: 0,
                ..RunLimits::default()
            },
        ),
        owner.begin(
            &running,
            RunLimits {
                nodes: 0,
                ..RunLimits::default()
            },
        ),
    ];
    assert!(
        matches!(refusals[0], Err(RunError::MissingMember { .. })),
        "{:?}",
        refusals[0]
    );
    assert_eq!(refusals[1], Err(RunError::InputArity { spots: 0 }));
    assert!(
        matches!(refusals[2], Err(RunError::InputMismatch { .. })),
        "{:?}",
        refusals[2]
    );
    assert!(matches!(refusals[3], Err(RunError::LimitExceeded { .. })));
    assert!(matches!(refusals[4], Err(RunError::LimitExceeded { .. })));
    assert_eq!(
        snapshot(&owner),
        before,
        "entire old Machine, waiting call and fuel unchanged"
    );
    assert_eq!(owner.machine.charged(), fuel);
    assert!(Rc::ptr_eq(
        &program,
        &owner.installed.as_ref().unwrap().code.0.owner
    ));
    // The owed call still completes exactly as an unchecked run does.
    let reply = super::test_host::dispatch(
        &profile,
        &mut host,
        &owner.machine,
        &request,
    );
    owner.machine.answer(reply);
    let checked = drive(&mut owner.machine, &profile, &mut host);
    // Later lines moved `running` into their newer snapshot; the ordinary
    // Machine runs that same latest program.
    let latest = running
        .in_latest(Rc::new(crate::admission::RunMeter::new(
            RunLimits::default(),
        )))
        .unwrap();
    let mut control = Machine::new(Some(1_000_000));
    control.begin(&latest.0.program);
    let expected = drive(&mut control, &profile, &mut Host::default());
    assert_eq!(checked, expected);
    assert_eq!(checked.0, Ok(Value::Int(3)));
    assert_eq!(host.reads, 2);
}

#[test]
fn missing_later_member_leaves_init_and_sentinels_zero() {
    let mut source = session(BOTH);
    let code = checked(
        &mut source,
        "use io\nuse net\nstored = io.write 1\n(stored, io.write 2, net.tcp 3)",
    );
    // tcp is declared by the profile's header but not registered.
    let profile = profile(BOTH, &["read", "write"], None);
    let tcp = source_tcp(&code);
    let mut owner = CheckedMachine::new(Rc::clone(&profile), None);
    let mut host = Host::default();
    let refused = owner.begin(&code, RunLimits::default());
    assert!(
        matches!(refused, Err(RunError::MissingMember { required, .. }) if required == tcp),
        "{refused:?}"
    );
    assert!(owner.installed.is_none());
    assert!(owner.machine.program().is_none(), "nothing was installed");
    assert_eq!(owner.machine.globals().count(), 0, "no init or global ran");
    assert_eq!(owner.machine.charged(), 0);
    assert_eq!((host.writes, host.tcp, host.file.len()), (0, 0, 0));
    // Unchecked legacy order would have performed the earlier write first.
    let mut control = Machine::new(None);
    control.begin(&code.0.program);
    let request = loop {
        match control.next_stop() {
            Stop::Request(request) => break request,
            Stop::Done(result) => panic!("legacy asks the Host: {result:?}"),
            _ => (),
        }
    };
    let _ = super::test_host::dispatch(&profile, &mut host, &control, &request);
    assert_eq!(host.file, [1], "the effect the checked gate prevented");
}

fn read_twice(source: &mut CheckedSession) -> Executable {
    checked(source, "use io\n(io.read ()) + (io.read ())")
}

#[test]
fn two_independent_read_profiles_admit() {
    fn tenfold(
        host: &mut Host,
        _: crate::admission::profile::Invocation<'_>,
    ) -> Reply {
        host.reads += 10;
        host.file.push(b'r');
        Reply::Value(Ok(Value::Int(host.reads)))
    }
    let mut source = session(&[("io", IO)]);
    let code = read_twice(&mut source);
    for (alternate, expected) in [(None, 3), (Some(tenfold as _), 30)] {
        let profile = profile(&[("io", IO)], &["read"], alternate);
        let mut owner = CheckedMachine::new(Rc::clone(&profile), None);
        owner.begin(&code, RunLimits::default()).unwrap();
        let mut host = Host::default();
        let checked = drive(&mut owner.machine, &profile, &mut host);
        let mut control = Machine::new(None);
        control.begin(&code.0.program);
        let legacy = drive(&mut control, &profile, &mut Host::default());
        assert_eq!(
            checked, legacy,
            "same result and fuel as the ordinary Machine"
        );
        assert_eq!(checked.0, Ok(Value::Int(expected)));
    }
}

#[test]
fn unrelated_extra_members_admit() {
    const MORE: &str = "pub type resource File\npub read: () -> Integer\npub write: Integer -> ()\npub open: () -> File\npub flush: () -> ()";
    let mut source = session(&[
        ("io", IO),
        ("net", NET),
        ("disk", "pub size: () -> Integer"),
    ]);
    let code = read_twice(&mut source);
    let profile = profile(
        &[
            ("io", MORE),
            (
                "net",
                "pub tcp: Integer -> Integer\npub listen: Integer -> ()",
            ),
        ],
        &["read"],
        None,
    );
    let mut owner = CheckedMachine::new(Rc::clone(&profile), None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let checked = drive(&mut owner.machine, &profile, &mut host);
    assert_eq!(checked.0, Ok(Value::Int(3)));
    assert_eq!((host.reads, host.writes, host.tcp), (2, 0, 0));
}

#[test]
fn begin_then_legacy_stepping_matches_the_ordinary_machine() {
    let mut source = session(BOTH);
    let code = checked(&mut source, "use io\nuse net\nf: Integer -> Integer = x => net.tcp (x + (io.read ()))\nf");
    let mut owner =
        CheckedMachine::new(profile(BOTH, &["read"], None), Some(1_000_000));
    assert!(
        matches!(
            owner.begin_with_input(&code, Value::Int(5), RunLimits::default()),
            Err(RunError::MissingMember { required, .. }) if required == source_tcp(&code)
        ),
        "the main line's function, applied to input, is traced"
    );
    let profile = profile(BOTH, &["read", "tcp"], None);
    owner.profile = Rc::clone(&profile);
    owner
        .begin_with_input(&code, Value::Int(5), RunLimits::default())
        .unwrap();
    let mut host = Host::default();
    let checked = drive(&mut owner.machine, &profile, &mut host);
    let mut control = Machine::new(Some(1_000_000));
    control
        .begin_with_input(&code.0.program, Value::Int(5))
        .unwrap();
    let legacy = drive(&mut control, &profile, &mut Host::default());
    assert_eq!(checked, legacy);
    assert_eq!(checked.0, Ok(Value::Int(1006)));
    assert_eq!((host.reads, host.tcp), (1, 1));
}
