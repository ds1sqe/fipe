//! Checked `run`/`run_with_input` (C7): `begin` plus stepping to the first
//! Outcome, with `begin`'s refusals and no admission path of its own.
use super::{
    test_host::{declarations, profile, Host, IO, NET},
    CallId, CheckedMachine, RunError,
};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        profile::{Entry, Profile, Transport},
        Interface, Limits, ProducerLimits, ProfileLimits, RunLimits,
    },
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::{Fault, Machine, Stop},
};
use alloc::{format, rc::Rc, string::String};

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET)];
const READS: &str = "use io\n(io.read ()) + (io.read ())";
const OPEN: &str = "use io\nio.open ()";
const TAKE: &str = "use io\ntake: io.File -> Integer = h => 7\ntake";

type Owner = CheckedMachine<'static, Host, Reply>;
type Run = Outcome<Result<Value, Fault>>;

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
        "{text}: {:?}",
        report.diagnostics()
    );
    report.executable().unwrap().clone()
}
fn owner(registered: &[&str], fuel: Option<u64>) -> Owner {
    CheckedMachine::new(profile(ALL, registered, None), fuel)
}
fn dispatch(owner: &mut Owner, host: &mut Host) -> (CallId, Reply) {
    owner
        .dispatch(host, RunLimits::default())
        .unwrap()
        .into_parts()
}
/// Serve every request of a checked run that stopped at `outcome`.
fn finish(owner: &mut Owner, host: &mut Host, mut outcome: Run) -> Run {
    while let Outcome::Request(_) = outcome {
        let (call, reply) = dispatch(owner, host);
        outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    }
    outcome
}
/// The whole legacy Machine, the owed call and the installed run.
fn state(owner: &Owner) -> (String, Option<Request>, bool, Option<u64>) {
    (
        format!("{:?}", owner.machine),
        owner.owed.as_ref().map(|owed| owed.request.clone()),
        owner.owed.as_ref().is_some_and(|owed| owed.dispatched),
        owner.installed.as_ref().map(|installed| installed.run),
    )
}

/// Step a begun checked run to its first Outcome.
fn first_outcome(owner: &mut Owner) -> Run {
    loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(request) => return Outcome::Request(request),
            Stop::Done(result) => return Outcome::Done(result),
            Stop::Before(_) | Stop::After(..) => (),
        }
    }
}

#[test]
fn run_matches_stepped_result_and_fuel() {
    let mut source = session(ALL);
    for (text, expected) in [("use io\n1 + 2", 3), (READS, 3)] {
        let code = checked(&mut source, text);
        let program = &code.0.program;
        let fuel = Some(1_000_000);
        let mut ran = owner(&["read"], fuel);
        let mut stepped = owner(&["read"], fuel);
        let mut control = Machine::new(fuel);
        let mut outcome = ran.run(&code, RunLimits::default()).unwrap();
        stepped.begin(&code, RunLimits::default()).unwrap();
        let mut by_steps = first_outcome(&mut stepped);
        let mut legacy = control.run(program);
        let (mut mine, mut theirs, mut served) =
            (Host::default(), Host::default(), Host::default());
        loop {
            assert_eq!(outcome, by_steps, "{text}");
            assert_eq!(outcome, legacy, "{text}");
            assert_eq!(ran.machine.charged(), stepped.machine.charged());
            assert_eq!(ran.machine.charged(), control.charged(), "VM fuel");
            let Outcome::Request(request) = &legacy else {
                break;
            };
            let reply = super::test_host::dispatch(
                &ran.profile,
                &mut served,
                &control,
                request,
            );
            legacy = control.reply(program, reply);
            let (call, reply) = dispatch(&mut ran, &mut mine);
            outcome = ran.reply(&call, reply, RunLimits::default()).unwrap();
            let (call, reply) = dispatch(&mut stepped, &mut theirs);
            by_steps =
                stepped.reply(&call, reply, RunLimits::default()).unwrap();
        }
        assert_eq!(outcome, Outcome::Done(Ok(Value::Int(expected))));
        assert_eq!(mine.reads, served.reads);
    }
}

#[test]
fn run_with_input_arity_and_shape_refusals_preserve_machine() {
    let mut source = session(ALL);
    let running = checked(&mut source, "use io\n(io.read ()) + 1");
    let constant = checked(&mut source, "use io\n1 + 2");
    let increment =
        checked(&mut source, "use io\nf: Integer -> Integer = x => x + 1\nf");
    let mut owner = owner(&["read"], Some(1_000_000));
    let mut host = Host::default();
    let first = owner.run(&running, RunLimits::default()).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    let (call, reply) = dispatch(&mut owner, &mut host);
    let before = state(&owner);
    let text = Value::Text(Rc::new(String::from("one")));
    for _ in 0..2 {
        let arity = owner.run_with_input(
            &constant,
            Value::Int(1),
            RunLimits::default(),
        );
        assert!(
            matches!(arity, Err(RunError::InputArity { .. })),
            "{arity:?}"
        );
        assert_eq!(state(&owner), before);
        let shape = owner.run_with_input(
            &increment,
            text.clone(),
            RunLimits::default(),
        );
        assert!(
            matches!(shape, Err(RunError::InputMismatch { .. })),
            "{shape:?}"
        );
        assert_eq!(state(&owner), before);
        let starved = RunLimits {
            work: 0,
            ..RunLimits::default()
        };
        assert!(matches!(
            owner.run_with_input(&increment, Value::Int(4), starved),
            Err(RunError::LimitExceeded { .. })
        ));
        assert_eq!(state(&owner), before);
    }
    assert!(
        owner.current(&call).is_ok(),
        "the owed call stays answerable"
    );
    assert_eq!(
        owner.reply(&call, reply, RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Int(2))))
    );
    // The same machine then runs the input entry like the ordinary one.
    let mut control = Machine::new(Some(1_000_000));
    let legacy = control
        .run_with_input(&increment.0.program, Value::Int(4))
        .unwrap();
    let ran = owner
        .run_with_input(&increment, Value::Int(4), RunLimits::default())
        .unwrap();
    assert_eq!(ran, legacy);
    assert_eq!(ran, Outcome::Done(Ok(Value::Int(5))));
    assert_eq!(owner.machine.charged(), control.charged(), "per-run fuel");
}

/// A profile over `text` as module `host`: `write` stores a byte, every
/// other member records its call and fails, so a reached callback shows.
fn counting(text: &str) -> Rc<Profile<'static, Host, Reply>> {
    let interface = Interface::check(
        &declarations(&[("host", text)]),
        &[],
        Limits::default(),
    )
    .unwrap();
    let entries = interface
        .members()
        .iter()
        .enumerate()
        .filter(|(_, source)| source.member.provider)
        .map(|(selector, source)| {
            let write = source.member.name == "write";
            Entry::new(
                interface.provider(selector).unwrap(),
                Transport::Value,
                move |host: &mut Host, call| {
                    let seen = (
                        call.selector(),
                        call.site(),
                        call.arguments().to_vec(),
                    );
                    host.seen.push(seen);
                    if write {
                        host.writes += 1;
                        Reply::Value(Ok(Value::Unit))
                    } else {
                        Reply::Value(Err(String::from("reached")))
                    }
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

#[test]
fn contract_change_matrix_refuses_before_callbacks() {
    const WRITE: &str = "pub write: Integer -> ()\n";
    // (kind, source contract, changed profile contract)
    let matrix = [
        ("result", "pub f: Integer -> Integer", "pub f: Integer -> String"),
        ("obligation", "pub f: a -> a", "pub f: Show a => a -> a"),
        (
            "default",
            "pub f: (value: Integer = 10) -> Integer",
            "pub f: (value: Integer = 11) -> Integer",
        ),
        (
            "helper",
            "helper = x => x + 1\npub f: (value: Integer = (helper 3)) -> Integer",
            "helper = x => x + 2\npub f: (value: Integer = (helper 3)) -> Integer",
        ),
        (
            "labels",
            "pub f: (value: Integer) -> Integer",
            "pub f: (other: Integer) -> Integer",
        ),
        (
            "nested layout",
            "pub type In {pub x: Integer}\npub type R {pub inner: In}\npub f: Integer -> R",
            "pub type In {pub x: String}\npub type R {pub inner: In}\npub f: Integer -> R",
        ),
    ];
    for (kind, original, changed) in matrix {
        let original = format!("{WRITE}{original}");
        let mut source = session(&[("host", &original)]);
        let code = checked(&mut source, "use host\n(host.write 1, host.f 3)");
        let required = code
            .0
            .catalog
            .interface
            .members()
            .iter()
            .position(|source| source.member.name == "f")
            .unwrap();
        // Control: the unchanged contract runs and reaches both callbacks.
        let mut control = CheckedMachine::new(counting(&original), None);
        let mut host = Host::default();
        let mut outcome = control.run(&code, RunLimits::default()).unwrap();
        while let Outcome::Request(_) = outcome {
            let (call, reply) = dispatch(&mut control, &mut host);
            outcome =
                control.reply(&call, reply, RunLimits::default()).unwrap();
        }
        assert!(matches!(outcome, Outcome::Done(Err(_))), "{kind}");
        assert_eq!((host.writes, host.seen.len()), (1, 2), "{kind}");
        // The changed contract refuses before init, write or f.
        let profile = counting(&format!("{WRITE}{changed}"));
        let mut owner = CheckedMachine::new(profile, None);
        let before = format!("{:?}", owner.machine);
        let mut host = Host::default();
        for _ in 0..2 {
            let refused = owner.run(&code, RunLimits::default());
            assert!(
                matches!(refused, Err(RunError::IncompatibleInterface { required: r, .. }) if r == required),
                "{kind}: {refused:?}"
            );
            assert_eq!(format!("{:?}", owner.machine), before, "{kind}");
        }
        assert!(owner.installed.is_none() && owner.owed.is_none(), "{kind}");
        assert_eq!(owner.machine.charged(), 0, "{kind}");
        assert!(matches!(
            owner.dispatch(&mut host, RunLimits::default()),
            Err(RunError::InvalidCall)
        ));
        assert_eq!((host.writes, host.seen.len()), (0, 0), "{kind}");
    }
}

/// A genuine `io.File` issued through `owner`'s run of `OPEN` by `host`.
fn issued(
    source: &mut CheckedSession,
    owner: &mut Owner,
    host: &mut Host,
) -> Value {
    let code = checked(source, OPEN);
    let first = owner.run(&code, RunLimits::default()).unwrap();
    let Outcome::Done(Ok(value @ Value::Resource(_))) =
        finish(owner, host, first)
    else {
        panic!("a genuine resource")
    };
    value
}

#[test]
fn foreign_session_resource_is_nominally_refused() {
    // One Host domain issues both; only the issuing Session differs.
    let mut host = Host::default();
    let mut theirs = session(ALL);
    let mut foreign_owner = owner(&["open"], None);
    let foreign = issued(&mut theirs, &mut foreign_owner, &mut host);
    let mut mine = session(ALL);
    let mut owner = owner(&["open"], None);
    let own = issued(&mut mine, &mut owner, &mut host);
    let take = checked(&mut mine, TAKE);
    // As input: the foreign issuer's resource type is not a reference of
    // this Session's tables, so it is refused before anything runs.
    let before = state(&owner);
    for _ in 0..2 {
        let refused =
            owner.run_with_input(&take, foreign.clone(), RunLimits::default());
        assert!(
            matches!(refused, Err(RunError::InvalidInputReference { .. })),
            "{refused:?}"
        );
        assert_eq!(state(&owner), before);
    }
    assert_eq!(
        owner.run_with_input(&take, own.clone(), RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Int(7))))
    );
    // As a reply value: the foreign resource cannot answer `open`.
    let open = checked(&mut mine, OPEN);
    let first = owner.run(&open, RunLimits::default()).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    let (call, _) = dispatch(&mut owner, &mut host);
    let before = state(&owner);
    for _ in 0..2 {
        let refused = owner.reply(
            &call,
            Reply::Value(Ok(foreign.clone())),
            RunLimits::default(),
        );
        assert_eq!(refused, Err(RunError::InvalidReply));
        assert_eq!(state(&owner), before);
    }
    assert_eq!(
        owner.reply(&call, Reply::Value(Ok(own.clone())), RunLimits::default()),
        Ok(Outcome::Done(Ok(own)))
    );
}

#[test]
fn run_dispatch_reply_matches_the_ordinary_machine() {
    let mut source = session(ALL);
    let code = checked(
        &mut source,
        "use io\nuse net\nf: Integer -> Integer = x => net.tcp (x + (io.read ()))\nf",
    );
    let fuel = Some(1_000_000);
    let mut owner = owner(&["read", "tcp"], fuel);
    let mut host = Host::default();
    let mut control = Machine::new(fuel);
    let mut legacy = control
        .run_with_input(&code.0.program, Value::Int(5))
        .unwrap();
    let mut outcome = owner
        .run_with_input(&code, Value::Int(5), RunLimits::default())
        .unwrap();
    let mut served = Host::default();
    loop {
        assert_eq!(outcome, legacy);
        assert_eq!(owner.machine.charged(), control.charged());
        let Outcome::Request(request) = &legacy else {
            break;
        };
        let reply = super::test_host::dispatch(
            &owner.profile,
            &mut served,
            &control,
            request,
        );
        legacy = control.reply(&code.0.program, reply);
        let (call, reply) = dispatch(&mut owner, &mut host);
        outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    }
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(1006))));
    assert_eq!((host.reads, host.tcp, host.seen.len()), (1, 1, 2));
}

#[test]
fn next_stop_meter_refusal_keeps_the_next_request() {
    let mut source = session(ALL);
    let code = checked(&mut source, "use io\n(io.write 7, io.write 8)");
    let mut owner = owner(&["write"], None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let starved = RunLimits {
        work: 0,
        ..RunLimits::default()
    };
    let before = state(&owner);
    for _ in 0..2 {
        assert!(matches!(
            owner.next_stop(starved),
            Err(RunError::LimitExceeded { .. })
        ));
        assert_eq!(state(&owner), before, "refused before stepping");
    }
    let mut host = Host::default();
    let mut outcome = first_outcome(&mut owner);
    let Outcome::Request(Request::Call { arguments, .. }) = &outcome else {
        panic!("the first write: {outcome:?}")
    };
    assert_eq!(arguments, &[Value::Int(7)]);
    let (call, reply) = dispatch(&mut owner, &mut host);
    owner.answer(&call, reply, RunLimits::default()).unwrap();
    // After an accepted answer, a refused step still owes nothing lost.
    assert!(owner.next_stop(starved).is_err());
    outcome = first_outcome(&mut owner);
    let Outcome::Request(Request::Call { arguments, .. }) = &outcome else {
        panic!("the second write: {outcome:?}")
    };
    assert_eq!(arguments, &[Value::Int(8)]);
    let outcome = finish(&mut owner, &mut host, outcome);
    assert!(matches!(outcome, Outcome::Done(Ok(_))));
    assert_eq!(host.file, [7, 8]);
}
