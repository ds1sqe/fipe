//! Custom Host harness and checked entry (C7 `begin`/`begin_with_input`)
//! tests in the C8 refusal order.
use super::{
    test_host::{
        answered, declarations, drive, drive_checked, offers, Host, IO, NET,
    },
    CheckedMachine, RunError,
};
use crate::{
    admit::{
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
        .checked_declarations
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
    let offers = offers(&[("io", IO)], &["read", "write", "open"], None);
    let mut host = Host::default();
    let mut owner = CheckedMachine::new(offers, None);
    owner.begin(&code, RunLimits::default()).unwrap();
    loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(_) => break,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    }
    assert_eq!(
        (host.writes, host.reads, host.file.len(), host.issued.len()),
        (0, 0, 0, 0),
        "profile construction and reaching a request run no handler"
    );
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    assert_eq!((host.writes, host.file.as_slice()), (1, &[7][..]));
    answered(&mut owner, reply);
    let (result, _) = drive_checked(&mut owner, &mut host);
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

/// Line 1 builds a capturing callback that calls `net.tcp` on a host
/// that offers tcp. Return the resulting closure value.
fn callback(
    source: &mut CheckedSession,
) -> (CheckedMachine<'static, Host, Reply>, Value) {
    let code = checked(
        source,
        "use net\nmake: Integer -> (Integer -> Integer) = k => (x => net.tcp (x + k))\nmake 7",
    );
    let mut owner =
        CheckedMachine::new(offers(BOTH, &["read", "tcp"], None), None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let (result, _) = drive_checked(&mut owner, &mut Host::default());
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
    let mut owner = CheckedMachine::new(offers(BOTH, &["read"], None), None);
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
    owner.offers = offers(BOTH, &["read"], None);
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
        owner.offers = offers(BOTH, registered, None);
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
    owner.offers = offers(BOTH, &["read"], None);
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
    let full = offers(BOTH, &["read", "tcp"], None);
    owner.offers = Rc::clone(&full);
    owner
        .begin_with_input(&code, function, RunLimits::default())
        .unwrap();
    let mut host = Host::default();
    let checked = drive_checked(&mut owner, &mut host);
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
    let offers = offers(BOTH, &["read"], None);
    let mut owner = CheckedMachine::new(Rc::clone(&offers), Some(1_000_000));
    owner.begin(&running, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let next_request = |owner: &mut CheckedMachine<'static, Host, Reply>| loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(request) => break request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    };
    next_request(&mut owner);
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    answered(&mut owner, reply);
    let request = next_request(&mut owner);
    let fuel = owner.machine.charged();
    assert!(fuel > 0);
    let program = Rc::clone(&owner.installed.as_ref().unwrap().code.0.owner);
    let before = snapshot(&owner);
    assert!(crate::admit::machine::pending_shape(&owner.machine).is_some());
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
    // The owed call, still reported from its retained Request, completes
    // exactly as an unchecked run does.
    assert_eq!(next_request(&mut owner), request);
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    answered(&mut owner, reply);
    let checked = drive_checked(&mut owner, &mut host);
    // `running` in the catalog this machine has; the ordinary Machine runs
    // that same program.
    let latest = running
        .to_run(
            Some(&owner.installed.as_ref().unwrap().catalog),
            &Rc::new(crate::meter::RunMeter::new(RunLimits::default())),
        )
        .unwrap();
    let mut control = Machine::new(Some(1_000_000));
    control.begin(&latest.0.program);
    let expected = drive(&mut control, &offers, &mut Host::default());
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
    // The header declares tcp but the host does not offer it.
    let offers = offers(BOTH, &["read", "write"], None);
    let tcp = source_tcp(&code);
    let mut owner = CheckedMachine::new(Rc::clone(&offers), None);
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
    let _ = super::test_host::dispatch(&offers, &mut host, &control, &request);
    assert_eq!(host.file, [1], "the effect the checked gate prevented");
}

fn read_twice(source: &mut CheckedSession) -> Executable {
    checked(source, "use io\n(io.read ()) + (io.read ())")
}

#[test]
fn two_independent_read_profiles_admit() {
    fn tenfold(
        host: &mut Host,
        _: crate::admit::offers::HostCall<'_>,
    ) -> Reply {
        host.reads += 10;
        host.file.push(b'r');
        Reply::Value(Ok(Value::Int(host.reads)))
    }
    let mut source = session(&[("io", IO)]);
    let code = read_twice(&mut source);
    for (alternate, expected) in [(None, 3), (Some(tenfold as _), 30)] {
        let offers = offers(&[("io", IO)], &["read"], alternate);
        let mut owner = CheckedMachine::new(Rc::clone(&offers), None);
        owner.begin(&code, RunLimits::default()).unwrap();
        let mut host = Host::default();
        let checked = drive_checked(&mut owner, &mut host);
        let mut control = Machine::new(None);
        control.begin(&code.0.program);
        let legacy = drive(&mut control, &offers, &mut Host::default());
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
    let offers = offers(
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
    let mut owner = CheckedMachine::new(Rc::clone(&offers), None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let checked = drive_checked(&mut owner, &mut host);
    assert_eq!(checked.0, Ok(Value::Int(3)));
    assert_eq!((host.reads, host.writes, host.tcp), (2, 0, 0));
}

#[test]
fn begin_then_legacy_stepping_matches_the_ordinary_machine() {
    let mut source = session(BOTH);
    let code = checked(&mut source, "use io\nuse net\nf: Integer -> Integer = x => net.tcp (x + (io.read ()))\nf");
    let mut owner =
        CheckedMachine::new(offers(BOTH, &["read"], None), Some(1_000_000));
    assert!(
        matches!(
            owner.begin_with_input(&code, Value::Int(5), RunLimits::default()),
            Err(RunError::MissingMember { required, .. }) if required == source_tcp(&code)
        ),
        "the main line's function, applied to input, is traced"
    );
    let offers = offers(BOTH, &["read", "tcp"], None);
    owner.offers = Rc::clone(&offers);
    owner
        .begin_with_input(&code, Value::Int(5), RunLimits::default())
        .unwrap();
    let mut host = Host::default();
    let checked = drive_checked(&mut owner, &mut host);
    let mut control = Machine::new(Some(1_000_000));
    control
        .begin_with_input(&code.0.program, Value::Int(5))
        .unwrap();
    let legacy = drive(&mut control, &offers, &mut Host::default());
    assert_eq!(checked, legacy);
    assert_eq!(checked.0, Ok(Value::Int(1006)));
    assert_eq!((host.reads, host.tcp), (1, 1));
}

#[test]
fn retargeted_writer_rejects_withdrawn_and_reused_definitions() {
    let mut source = session(&[]);
    checked(&mut source, "type P: Show { n: Integer }");
    checked(&mut source, "g: () -> String = u => (P 1).show");
    let Outcome::Done(Ok(report)) =
        source.line("impl P: Show { show = self => \"old\" }")
    else {
        panic!("writer")
    };
    let ticket = report.accepted().unwrap().clone();
    let old = report.into_executable().unwrap();
    assert!(
        old.0.roots.is_empty(),
        "an impl has no main roots to validate"
    );
    let indices = old.1.as_ref().unwrap();
    assert!(!indices.is_empty());
    source.withdraw(&ticket).unwrap().unwrap();
    let limits = Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    assert!(matches!(
        old.to_run(None, &limits),
        Err(RunError::StaleContext { .. })
    ));
    let replacement =
        checked(&mut source, "impl P: Show { show = self => \"new\" }");
    assert_eq!(replacement.1.as_ref().unwrap(), indices);
    let limits = Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    assert!(matches!(
        old.to_run(None, &limits),
        Err(RunError::StaleContext { .. })
    ));
}

#[test]
fn retargeted_writer_shares_delivery_input_and_matches_direct_lowering() {
    let mut source = session(&[]);
    checked(&mut source, "type P: Show { n: Integer }");
    checked(&mut source, "g: () -> String = u => (P 1).show");
    let writer =
        checked(&mut source, "impl P: Show { show = self => \"written\" }");
    let control = checked(&mut source, "0");
    let meter = Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    let installed = Some(&control.0.catalog);
    let latest = writer.to_run(installed, &meter).unwrap();
    assert!(Rc::ptr_eq(
        writer.1.as_ref().unwrap(),
        latest.1.as_ref().unwrap()
    ));
    let unit = crate::hir::Unit {
        assessment: None,
        tables: Rc::clone(&control.0.catalog.tables),
        written_members: writer.1.clone(),
        modules: 0,
        main: writer.0.roots.clone(),
        parameters: alloc::vec::Vec::new(),
        plan: alloc::vec::Vec::new(),
        input: None,
    };
    let direct_meter =
        Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    let mut direct = crate::compile::admission::compile(
        &unit,
        Rc::clone(&direct_meter),
        crate::capture::requirements,
    )
    .unwrap();
    assert_eq!(
        format!("{:?}", latest.0.program),
        format!("{:?}", direct.program)
    );
    // Isolate compilation from the existing catalog/generation checks.
    // The retarget path's compilation cost is its total minus that prefix.
    let empty = crate::hir::Unit {
        written_members: None,
        ..unit
    };
    let empty_meter =
        Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    let mut without = crate::compile::admission::compile(
        &empty,
        Rc::clone(&empty_meter),
        crate::capture::requirements,
    )
    .unwrap();
    let without_source = Executable(Rc::clone(&writer.0), None, None, writer.3);
    let without_meter =
        Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    let _ = without_source.to_run(installed, &without_meter).unwrap();
    let retarget = meter.charges();
    let no_source = without_meter.charges();
    let direct_charges = direct_meter.charges();
    let empty_charges = empty_meter.charges();
    for (actual, baseline, direct, empty) in [
        (
            retarget.nodes,
            no_source.nodes,
            direct_charges.nodes,
            empty_charges.nodes,
        ),
        (
            retarget.edges,
            no_source.edges,
            direct_charges.edges,
            empty_charges.edges,
        ),
        (
            retarget.members,
            no_source.members,
            direct_charges.members,
            empty_charges.members,
        ),
    ] {
        assert_eq!(actual - baseline, direct - empty);
    }
    assert_eq!(
        retarget.work - no_source.work,
        direct_charges.work - empty_charges.work
            + u64::try_from(writer.1.as_ref().unwrap().len()).unwrap()
    );
    assert!(direct_charges.nodes > empty_charges.nodes);
    crate::mir::shape::drain_program(&mut direct.program);
    crate::mir::shape::drain_program(&mut without.program);
}

#[test]
fn retargeted_nonwriter_preparation_counts() {
    let mut source = session(&[]);
    checked(&mut source, "type P: Show { n: Integer }");
    checked(&mut source, "g: () -> String = u => (P 1).show");
    let code = checked(&mut source, "0");
    let later = checked(&mut source, "1");
    let meter = Rc::new(crate::meter::RunMeter::new(RunLimits::default()));
    let _ = code.to_run(Some(&later.0.catalog), &meter).unwrap();
    assert_eq!(
        meter.charges(),
        crate::admit::Charges {
            nodes: 33,
            edges: 55,
            members: 0,
            work: 161
        }
    );
    // On a machine that ran no later line it is not compiled again.
    let again = code.to_run(Some(&code.0.catalog), &meter).unwrap();
    assert!(Rc::ptr_eq(&again.0, &code.0));
}

#[test]
fn retained_and_imported_closures_reenter_with_full_resource_pricing() {
    use crate::admit::TransferLimits;
    let modules = &[("io", "pub type resource Table")];
    let compile = || {
        Executable::check_script(
            "f: Integer -> Integer = x => x + 1\nf",
            "main",
            alloc::vec::Vec::new(),
            &declarations(modules),
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap()
        .into_executable()
        .unwrap()
    };
    let limits = RunLimits::default();
    let transfer = TransferLimits {
        allocations: 256 * 1024 * 1024,
        ..TransferLimits::default()
    };
    let target_offers = offers(modules, &[], None);
    let mut owner = CheckedMachine::new(Rc::clone(&target_offers), None);
    let result = owner.run(&compile(), limits).unwrap();
    assert!(matches!(result, Outcome::Done(Ok(Value::Function(_)))));
    assert!(owner.machine.ordinary_resources);
    let root = owner.retain_result().unwrap();
    let packet = owner.export(&root, transfer).unwrap();
    let expected = owner.run_root(&root, Some(Value::Int(7)), limits).unwrap();
    assert_eq!(expected, Outcome::Done(Ok(Value::Int(8))));
    assert!(!owner.machine.ordinary_resources);
    let (mut restored, root) =
        CheckedMachine::import(packet, target_offers, None, transfer)
            .unwrap_or_else(|error| panic!("{:?}", error.into_parts().1));
    assert!(!restored.machine.ordinary_resources);
    let got = restored
        .run_root(&root, Some(Value::Int(7)), limits)
        .unwrap();
    assert_eq!(got, expected);
    assert!(!restored.machine.ordinary_resources);
    let rebuilt = compile();
    let result = restored.run(&rebuilt, limits).unwrap();
    assert!(matches!(result, Outcome::Done(Ok(Value::Function(_)))));
    assert!(restored.machine.ordinary_resources);
}
