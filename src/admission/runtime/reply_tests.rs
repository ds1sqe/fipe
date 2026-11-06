//! Checked `reply`/`answer` (C7) with the C8 reply preflight: a refusal
//! consumes nothing; an accepted reply retires the owed call.
use super::{
    test_host::{declarations, drive_checked, profile, Host, CB, IO, NET},
    CallId, CheckedMachine, RunError,
};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        Limits, ProducerLimits, RunLimits,
    },
    embed::{Outcome, Reply, Request},
    value::{Reason, Value},
    vm::{Machine, Stop},
};
use alloc::{format, rc::Rc, string::String, vec};

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET), ("cb", CB)];

fn session() -> CheckedSession {
    CheckedSession::new(
        declarations(ALL),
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
type Owner = CheckedMachine<'static, Host, Reply>;
fn owner(registered: &[&str]) -> Owner {
    CheckedMachine::new(profile(ALL, registered, None), None)
}
/// Step to the next owed Host call.
fn request(owner: &mut Owner) -> Request {
    loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(request) => return request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    }
}
/// Step to the next owed call and dispatch it.
fn dispatched(owner: &mut Owner, host: &mut Host) -> (CallId, Reply) {
    request(owner);
    owner
        .dispatch(host, RunLimits::default())
        .unwrap()
        .into_parts()
}
/// Everything a refused reply must leave intact: the whole legacy Machine
/// (waiting, stops, caches, fuel), the owed call, its binding and profile.
fn state(owner: &Owner) -> (String, Request, usize, bool, usize, usize) {
    let owed = owner.owed.as_ref().expect("an owed call");
    let installed = owner.installed.as_ref().unwrap();
    (
        format!("{:?}", owner.machine),
        owed.request.clone(),
        owed.selector,
        owed.dispatched,
        Rc::as_ptr(&owner.profile).cast::<()>() as usize,
        installed.hosts.len(),
    )
}
fn preserved(
    owner: &Owner,
    call: &CallId,
    before: &(String, Request, usize, bool, usize, usize),
) {
    assert_eq!(&state(owner), before);
    assert!(owner.current(call).is_ok(), "the call stays answerable");
}
fn selector(code: &Executable, name: &str) -> usize {
    code.0
        .catalog
        .interface
        .members()
        .iter()
        .position(|source| source.member.name == name)
        .unwrap()
}
/// A genuine closure that calls `net.tcp (x + 7)`, made by an earlier line.
fn tcp_callback(source: &mut CheckedSession, owner: &mut Owner) -> Value {
    run_callback(source, owner, MAKE)
}
const MAKE: &str = "use net\nmake: Integer -> (Integer -> Integer) = k => (x => net.tcp (x + k))\nmake 7";
fn run_callback(
    source: &mut CheckedSession,
    owner: &mut Owner,
    text: &str,
) -> Value {
    let code = checked(source, text);
    owner.begin(&code, RunLimits::default()).unwrap();
    let (result, _) = drive_checked(owner, &mut Host::default());
    let Ok(value @ Value::Function(_)) = result else {
        panic!("genuine returned callback: {result:?}")
    };
    value
}
fn pair(callback: Value) -> Reply {
    Reply::Value(Ok(Value::Tuple(Rc::new(vec![callback, Value::Int(5)]))))
}
const WRITES: &str = "use io\n(io.write 7, io.write 8)";
/// A Host reply carries the callback the run then applies.
const GIVE: &str = "use cb\nrun: ((Integer -> Integer) * Integer) -> Integer = (f, n) => f n\nrun (cb.give ())";
const READS: &str = "use io\n(io.read ()) + (io.read ())";

#[test]
fn stale_or_foreign_reply_refuses_without_consuming_waiting() {
    let mut source = session();
    let code = checked(&mut source, WRITES);
    let (mut mine, mut theirs) = (owner(&["write"]), owner(&["write"]));
    mine.begin(&code, RunLimits::default()).unwrap();
    theirs.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    // A current but undispatched call cannot be replied to.
    request(&mut mine);
    let undispatched = mine.owed.as_ref().unwrap().call.clone();
    assert_eq!(
        mine.answer(
            &undispatched,
            Reply::Value(Ok(Value::Unit)),
            RunLimits::default()
        ),
        Err(RunError::InvalidCall)
    );
    let call = mine
        .dispatch(&mut host, RunLimits::default())
        .unwrap()
        .into_parts()
        .0;
    let (foreign, _) = dispatched(&mut theirs, &mut Host::default());
    let forged = CallId {
        machine: Rc::new(()),
        ..call.clone()
    };
    let before = state(&mine);
    for wrong in [&foreign, &forged] {
        let ok = Reply::Value(Ok(Value::Unit));
        assert_eq!(
            mine.reply(wrong, ok.clone(), RunLimits::default()),
            Err(RunError::InvalidCall)
        );
        assert_eq!(
            mine.answer(wrong, ok, RunLimits::default()),
            Err(RunError::InvalidCall)
        );
        preserved(&mine, &call, &before);
    }
    assert_eq!(host.file, [7]);
    // A retired request's id is stale for the next one.
    let next =
        mine.reply(&call, Reply::Value(Ok(Value::Unit)), RunLimits::default());
    assert!(matches!(next, Ok(Outcome::Request(Request::Call { .. }))));
    let second = mine
        .dispatch(&mut host, RunLimits::default())
        .unwrap()
        .into_parts()
        .0;
    let before = state(&mine);
    assert_eq!(
        mine.reply(&call, Reply::Value(Ok(Value::Unit)), RunLimits::default()),
        Err(RunError::InvalidCall)
    );
    preserved(&mine, &second, &before);
    // A new run makes every earlier id stale.
    mine.begin(&code, RunLimits::default()).unwrap();
    let (fresh, _) = dispatched(&mut mine, &mut host);
    let before = state(&mine);
    assert_eq!(
        mine.answer(
            &second,
            Reply::Value(Ok(Value::Unit)),
            RunLimits::default()
        ),
        Err(RunError::InvalidCall)
    );
    preserved(&mine, &fresh, &before);
}

#[test]
fn duplicate_reply_is_invalid_call() {
    let mut source = session();
    let code = checked(&mut source, WRITES);
    let mut owner = owner(&["write"]);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let (call, reply) = dispatched(&mut owner, &mut host);
    owner
        .answer(&call, reply.clone(), RunLimits::default())
        .unwrap();
    assert!(owner.owed.is_none(), "the accepted answer retires the call");
    let before = format!("{:?}", owner.machine);
    for _ in 0..2 {
        assert_eq!(
            owner.answer(&call, reply.clone(), RunLimits::default()),
            Err(RunError::InvalidCall)
        );
        assert_eq!(
            owner.reply(&call, reply.clone(), RunLimits::default()),
            Err(RunError::InvalidCall)
        );
    }
    assert_eq!(format!("{:?}", owner.machine), before);
    // The duplicate neither consumed nor answered the next request.
    request(&mut owner);
    assert!(!owner.owed.as_ref().unwrap().dispatched);
    assert_eq!(
        owner.answer(&call, reply, RunLimits::default()),
        Err(RunError::InvalidCall)
    );
    let (result, _) = drive_checked(&mut owner, &mut host);
    assert!(result.is_ok());
    assert_eq!(host.file, [7, 8]);
}

#[test]
fn reply_shape_mismatch_refuses_before_consuming() {
    let mut source = session();
    let code = checked(&mut source, READS);
    let mut owner = owner(&["read"]);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let (call, _) = dispatched(&mut owner, &mut host);
    let before = state(&owner);
    let text = Reply::Value(Ok(Value::Text(Rc::new(String::from("one")))));
    let tuple = Reply::Value(Ok(Value::Tuple(Rc::new(vec![Value::Int(1)]))));
    for wrong in [text, tuple, Reply::File(None)] {
        assert_eq!(
            owner.reply(&call, wrong.clone(), RunLimits::default()),
            Err(RunError::InvalidReply)
        );
        assert_eq!(
            owner.answer(&call, wrong, RunLimits::default()),
            Err(RunError::InvalidReply)
        );
        preserved(&owner, &call, &before);
    }
    let starved = RunLimits {
        work: 0,
        ..RunLimits::default()
    };
    assert!(matches!(
        owner.reply(&call, Reply::Value(Ok(Value::Int(1))), starved),
        Err(RunError::LimitExceeded { .. })
    ));
    preserved(&owner, &call, &before);
    // The same call then accepts a fitting reply; a Host failure is a Fault.
    let next = owner.reply(
        &call,
        Reply::Value(Ok(Value::Int(40))),
        RunLimits::default(),
    );
    assert!(matches!(next, Ok(Outcome::Request(_))), "{next:?}");
    let (second, _) = owner
        .dispatch(&mut host, RunLimits::default())
        .unwrap()
        .into_parts();
    let failed = Reply::Value(Err(String::from("disk failed")));
    let Ok(Outcome::Done(Err(fault))) =
        owner.reply(&second, failed, RunLimits::default())
    else {
        panic!("a Host failure is an ordinary runtime Fault")
    };
    assert_eq!(fault.reason, Reason::Host(String::from("disk failed")));
}

#[test]
fn reply_continues_to_done_with_ordinary_fuel_parity() {
    let mut source = session();
    let code = checked(&mut source, READS);
    let mut owner =
        CheckedMachine::new(profile(ALL, &["read"], None), Some(1_000_000));
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let mut control = Machine::new(Some(1_000_000));
    let program = &code.0.program;
    assert!(matches!(control.run(program), Outcome::Request(_)));
    let (call, reply) = dispatched(&mut owner, &mut host);
    let next = owner
        .reply(&call, reply.clone(), RunLimits::default())
        .unwrap();
    assert_eq!(next, control.reply(program, reply));
    let Outcome::Request(emitted) = next else {
        panic!("the second read")
    };
    // reply continued to the next request and owes it, undispatched.
    let owed = owner.owed.as_ref().unwrap();
    assert_eq!((&owed.request, owed.dispatched), (&emitted, false));
    assert_eq!(owner.machine.charged(), control.charged());
    let (call, reply) = owner
        .dispatch(&mut host, RunLimits::default())
        .unwrap()
        .into_parts();
    let done = owner
        .reply(&call, reply.clone(), RunLimits::default())
        .unwrap();
    assert_eq!(done, control.reply(program, reply));
    assert_eq!(done, Outcome::Done(Ok(Value::Int(3))));
    assert_eq!(owner.machine.charged(), control.charged(), "same VM fuel");
    assert_eq!(host.reads, 2);
    assert_eq!(
        owner.next_stop(RunLimits::default()),
        Err(RunError::InvalidCall)
    );
}

#[test]
fn answer_then_next_stop_reports_the_next_request() {
    let mut source = session();
    let code = checked(&mut source, WRITES);
    let mut owner = owner(&["write"]);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let (first, reply) = dispatched(&mut owner, &mut host);
    assert_eq!(owner.answer(&first, reply, RunLimits::default()), Ok(()));
    assert!(owner.owed.is_none());
    assert!(
        !crate::vm::admission::waiting(&owner.machine),
        "answer stops"
    );
    let Request::Call { arguments, .. } = request(&mut owner) else {
        panic!("a Host call")
    };
    assert_eq!(
        arguments,
        [Value::Int(8)],
        "the next request, not the stale one"
    );
    let owed = owner.owed.as_ref().unwrap();
    assert!(!owed.dispatched);
    assert_ne!(owed.call, first);
    assert_eq!(host.file, [7]);
    let (second, reply) = owner
        .dispatch(&mut host, RunLimits::default())
        .unwrap()
        .into_parts();
    owner.answer(&second, reply, RunLimits::default()).unwrap();
    let Ok(Stop::Done(Ok(_))) = (loop {
        match owner.next_stop(RunLimits::default()) {
            Ok(Stop::Before(_) | Stop::After(..)) => (),
            other => break other,
        }
    }) else {
        panic!("the run ends")
    };
    assert_eq!(host.file, [7, 8]);
}

#[test]
fn failed_new_input_preserves_owed_call() {
    let mut source = session();
    let mut owner = owner(&["read", "tcp"]);
    let function = tcp_callback(&mut source, &mut owner);
    let apply = checked(
        &mut source,
        "use io\napply: (Integer -> Integer) -> Integer = f => f 1\napply",
    );
    let increment =
        checked(&mut source, "use io\nf: Integer -> Integer = x => x + 1\nf");
    let running = checked(&mut source, "use io\n(io.read ()) + 1");
    owner.profile = profile(ALL, &["read"], None);
    owner.begin(&running, RunLimits::default()).unwrap();
    let mut host = Host::default();
    let (call, reply) = dispatched(&mut owner, &mut host);
    let before = state(&owner);
    let tcp = selector(&apply, "tcp");
    let refused =
        owner.begin_with_input(&apply, function.clone(), RunLimits::default());
    assert!(
        matches!(refused, Err(RunError::MissingMember { required, .. }) if required == tcp),
        "{refused:?}"
    );
    preserved(&owner, &call, &before);
    assert!(matches!(
        owner.begin_with_input(&increment, function, RunLimits::default()),
        Err(RunError::InputMismatch { .. })
    ));
    preserved(&owner, &call, &before);
    assert_eq!(
        owner.reply(&call, reply, RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Int(2))))
    );
}

#[test]
fn reply_with_new_callback_missing_member_preserves_waiting() {
    let mut source = session();
    let mut owner = owner(&["read", "tcp"]);
    let function = tcp_callback(&mut source, &mut owner);
    let plain = run_callback(
        &mut source,
        &mut owner,
        "use io\ninc: Integer -> Integer = x => x + 1\ninc",
    );
    let code = checked(&mut source, GIVE);
    owner.profile = profile(ALL, &["give"], None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host {
        callback: Some(function),
        ..Host::default()
    };
    let (call, reply) = dispatched(&mut owner, &mut host);
    let before = state(&owner);
    let tcp = selector(&code, "tcp");
    for _ in 0..2 {
        let refused = owner.reply(&call, reply.clone(), RunLimits::default());
        assert!(
            matches!(refused, Err(RunError::MissingMember { required, .. }) if required == tcp),
            "{refused:?}"
        );
        preserved(&owner, &call, &before);
    }
    assert_eq!(host.tcp, 0);
    // A callback that needs nothing absent is accepted on the same call.
    assert_eq!(
        owner.reply(&call, pair(plain), RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Int(6))))
    );
}

#[test]
fn reply_callback_calling_host_member_is_gated_at_reply_time() {
    let mut source = session();
    let make = checked(&mut source, MAKE);
    let code = checked(&mut source, GIVE);
    let fuel = Some(1_000_000);
    let mut owner = CheckedMachine::new(profile(ALL, &["tcp"], None), fuel);
    owner.begin(&make, RunLimits::default()).unwrap();
    let (function, _) = drive_checked(&mut owner, &mut Host::default());
    let function = function.unwrap();
    owner.profile = profile(ALL, &["give", "tcp"], None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let hosts = owner.installed.as_ref().unwrap().hosts.len();
    let mut host = Host {
        callback: Some(function),
        ..Host::default()
    };
    let (call, reply) = dispatched(&mut owner, &mut host);
    let next = owner.reply(&call, reply, RunLimits::default()).unwrap();
    let Outcome::Request(Request::Call { arguments, .. }) = &next else {
        panic!("the callback calls tcp: {next:?}")
    };
    assert_eq!(arguments, &[Value::Int(12)]);
    assert_eq!(
        owner.installed.as_ref().unwrap().hosts.len(),
        hosts + 1,
        "the reply's new code bound tcp when it was accepted"
    );
    let (call, reply) = owner
        .dispatch(&mut host, RunLimits::default())
        .unwrap()
        .into_parts();
    let done = owner.reply(&call, reply, RunLimits::default()).unwrap();
    assert_eq!(done, Outcome::Done(Ok(Value::Int(1012))));
    assert_eq!(host.tcp, 1);
}

#[test]
fn begin_next_stop_dispatch_reply_matches_the_ordinary_machine() {
    let mut source = session();
    let code = checked(
        &mut source,
        "use io\nuse net\nf: Integer -> Integer = x => net.tcp (x + (io.read ()))\nf",
    );
    let profile = profile(ALL, &["read", "tcp"], None);
    let mut owner = CheckedMachine::new(Rc::clone(&profile), Some(1_000_000));
    owner
        .begin_with_input(&code, Value::Int(5), RunLimits::default())
        .unwrap();
    let mut host = Host::default();
    let mut control = Machine::new(Some(1_000_000));
    let mut outcome = control
        .run_with_input(&code.0.program, Value::Int(5))
        .unwrap();
    request(&mut owner);
    loop {
        let (call, reply) = owner
            .dispatch(&mut host, RunLimits::default())
            .unwrap()
            .into_parts();
        let checked = owner
            .reply(&call, reply.clone(), RunLimits::default())
            .unwrap();
        assert!(matches!(outcome, Outcome::Request(_)));
        outcome = control.reply(&code.0.program, reply);
        assert_eq!(checked, outcome);
        assert_eq!(owner.machine.charged(), control.charged());
        if matches!(checked, Outcome::Done(_)) {
            break;
        }
    }
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(1006))));
    assert_eq!((host.reads, host.tcp, host.seen.len()), (1, 1, 2));
}
