//! Checked `replace_offers` (C7, C8) rechecks a paused run against the
//! new offers before accepting them. An owed call keeps its handler.
use super::{
    test_host::{
        checked_run::{dispatch, finish},
        checked_with_source as checked, offers, request, session, Host, CB, IO,
        NET,
    },
    CallId, CheckedMachine, RunError,
};
use crate::{
    admit::{offers::Invocation, producer::Executable, RunLimits},
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::Machine,
};
use alloc::{format, rc::Rc, string::String, vec};

const ALL: &[(&str, &str)] = &[("io", IO), ("net", NET), ("cb", CB)];
/// The same members, except `read` answers String: incompatible with `read`.
const STRING_IO: &str = "pub type resource File\npub read: () -> String\npub write: Integer -> ()\npub open: () -> File";
const READS: &str = "use io\n(io.read ()) + (io.read ())";
const GIVE: &str = "use cb\nrun: ((Integer -> Integer) * Integer) -> Integer = (f, n) => f n\nrun (cb.give ())";

type Owner = CheckedMachine<'static, Host, Reply>;

/// The swapped `read` handler: observably different answers.
fn hundred(host: &mut Host, _: Invocation<'_>) -> Reply {
    host.reads += 1;
    Reply::Value(Ok(Value::Int(100)))
}
/// A refused replacement must preserve the whole legacy machine
/// (PCs, frames, waiting, stops, fuel), the owed call, the offers,
/// the run's epoch and its handler selections.
type State = (String, Option<(CallId, Request, bool)>, usize, u64, String);
fn state(owner: &Owner) -> State {
    let installed = owner.installed.as_ref().unwrap();
    (
        format!("{:?}", owner.machine),
        owner.owed.as_ref().map(|owed| {
            (owed.call.clone(), owed.request.clone(), owed.dispatched)
        }),
        Rc::as_ptr(&owner.offers).cast::<()>() as usize,
        installed.epoch,
        format!("{:?}", installed.hosts),
    )
}
fn selector(code: &Executable, name: &str) -> usize {
    code.0
        .catalog
        .checked_declarations
        .members()
        .iter()
        .position(|source| {
            // Not the intrinsic prelude member of the same name.
            source.member.name == name
                && source.member.origin != crate::resolve::Origin::Prelude
        })
        .unwrap()
}

#[test]
fn compatible_profile_change_then_reply_succeeds() {
    let mut source = session(ALL);
    let make = checked(
        &mut source,
        "use net\nmake: Integer -> (Integer -> Integer) = k => (x => net.tcp (x + k))\nmake 7",
    );
    let code = checked(&mut source, GIVE);
    let mut owner =
        CheckedMachine::new(offers(ALL, &["tcp"], None), Some(1_000_000));
    let stop = owner.run(&make, RunLimits::default()).unwrap();
    let Outcome::Done(Ok(function)) =
        finish(&mut owner, &mut Host::default(), stop)
    else {
        panic!("a genuine callback")
    };
    owner.offers = offers(ALL, &["give", "tcp"], None);
    let mut host = Host {
        callback: Some(function),
        ..Host::default()
    };
    let first = owner.run(&code, RunLimits::default()).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    let (call, reply) = dispatch(&mut owner, &mut host);
    let epoch = owner.installed.as_ref().unwrap().epoch;
    assert_eq!(call.offers, epoch);
    // Replace the offers with compatible ones while `give` is owed.
    let next = offers(ALL, &["give", "tcp"], None);
    owner
        .replace_offers(Rc::clone(&next), RunLimits::default())
        .unwrap();
    assert!(Rc::ptr_eq(&owner.installed.as_ref().unwrap().offers, &next));
    assert_eq!(owner.installed.as_ref().unwrap().epoch, epoch + 1);
    // The reply's callback finds tcp among the new offers.
    let outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    let Outcome::Request(Request::Call { arguments, .. }) = &outcome else {
        panic!("the callback calls tcp: {outcome:?}")
    };
    assert_eq!(arguments, &[Value::Int(12)]);
    let owed = owner.owed.as_ref().unwrap();
    assert!(Rc::ptr_eq(&owed.offers, &next));
    assert_eq!(owed.call.offers, epoch + 1, "issued under the new epoch");
    // The accepted callback is a live root. The host must still offer
    // tcp even though the run's own code never names it.
    let before = state(&owner);
    let refused = owner
        .replace_offers(offers(ALL, &["give"], None), RunLimits::default());
    assert!(
        matches!(refused, Err(RunError::MissingMember { required, .. }) if required == selector(&make, "tcp")),
        "{refused:?}"
    );
    assert_eq!(state(&owner), before);
    let done = finish(&mut owner, &mut host, outcome);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(1012))));
    assert_eq!(host.tcp, 1);
}

#[test]
fn incompatible_paused_replacement_keeps_pc_frames_and_profile() {
    let mut source = session(ALL);
    let code = checked(&mut source, READS);
    let original = offers(ALL, &["read"], None);
    let mut owner = CheckedMachine::new(Rc::clone(&original), Some(1_000_000));
    let mut host = Host::default();
    let first = owner.run(&code, RunLimits::default()).unwrap();
    assert!(matches!(first, Outcome::Request(_)), "{first:?}");
    let read = selector(&code, "read");
    let text = [("io", STRING_IO), ("net", NET), ("cb", CB)];
    let starved = RunLimits {
        work: 0,
        ..RunLimits::default()
    };
    // Paused before and after the owed call is dispatched.
    for dispatched in [false, true] {
        if dispatched {
            dispatch(&mut owner, &mut host);
        }
        let before = state(&owner);
        for _ in 0..2 {
            let missing = owner
                .replace_offers(offers(ALL, &[], None), RunLimits::default());
            assert!(
                matches!(missing, Err(RunError::MissingMember { required, .. }) if required == read),
                "{missing:?}"
            );
            assert_eq!(state(&owner), before);
            let changed = owner.replace_offers(
                offers(&text, &["read"], None),
                RunLimits::default(),
            );
            assert!(
                matches!(changed, Err(RunError::IncompatibleInterface { required, .. }) if required == read),
                "{changed:?}"
            );
            assert_eq!(state(&owner), before);
            let limited =
                owner.replace_offers(offers(ALL, &["read"], None), starved);
            assert!(
                matches!(limited, Err(RunError::LimitExceeded { .. })),
                "{limited:?}"
            );
            assert_eq!(state(&owner), before);
        }
    }
    assert!(Rc::ptr_eq(&owner.offers, &original));
    assert_eq!(host.reads, 1);
    let (call, reply) = (
        owner.owed.as_ref().unwrap().call.clone(),
        Reply::Value(Ok(Value::Int(1))),
    );
    let outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    let done = finish(&mut owner, &mut host, outcome);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(3))));
    assert_eq!(host.reads, 2);
}

#[test]
fn owed_call_keeps_original_binding_after_replacement() {
    let mut source = session(ALL);
    let code = checked(&mut source, READS);
    let original = offers(ALL, &["read"], None);
    let mut owner = CheckedMachine::new(Rc::clone(&original), None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    request(&mut owner);
    // The undispatched owed call was issued under epoch 0.
    let stale = owner.owed.as_ref().unwrap().call.clone();
    assert_eq!(stale.offers, 0);
    let swapped = offers(ALL, &["read"], Some(hundred));
    owner
        .replace_offers(Rc::clone(&swapped), RunLimits::default())
        .unwrap();
    let owed = owner.owed.as_ref().unwrap();
    assert_eq!(owed.call, stale, "the stale-epoch CallId stays current");
    assert!(Rc::ptr_eq(&owed.offers, &original), "never retargeted");
    // It dispatches through its original handler, then replies.
    let (call, reply) = dispatch(&mut owner, &mut host);
    assert_eq!(call, stale);
    assert_eq!(reply, Reply::Value(Ok(Value::Int(1))));
    let next = owner.reply(&call, reply, RunLimits::default()).unwrap();
    assert!(matches!(next, Outcome::Request(_)), "{next:?}");
    // The next request uses the new offers and epoch.
    let owed = owner.owed.as_ref().unwrap();
    assert!(Rc::ptr_eq(&owed.offers, &swapped));
    assert_eq!(owed.call.offers, 1);
    let done = finish(&mut owner, &mut host, next);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(101))));
    assert_eq!(host.reads, 2);
}

#[test]
fn replacement_drops_member_still_needed_later_is_refused() {
    let mut source = session(ALL);
    let code = checked(&mut source, "use io\nuse net\n(io.write 7, net.tcp 1)");
    let mut owner =
        CheckedMachine::new(offers(ALL, &["write", "tcp"], None), None);
    let mut host = Host::default();
    let first = owner.run(&code, RunLimits::default()).unwrap();
    let Outcome::Request(Request::Call { arguments, .. }) = &first else {
        panic!("the write: {first:?}")
    };
    assert_eq!(arguments, &[Value::Int(7)]);
    dispatch(&mut owner, &mut host);
    let before = state(&owner);
    let tcp = selector(&code, "tcp");
    for _ in 0..2 {
        // `write` is owed and kept; `tcp` is still ahead of the PC.
        let refused = owner.replace_offers(
            offers(ALL, &["write"], None),
            RunLimits::default(),
        );
        assert!(
            matches!(refused, Err(RunError::MissingMember { required, .. }) if required == tcp),
            "{refused:?}"
        );
        assert_eq!(state(&owner), before);
    }
    assert_eq!(host.tcp, 0);
    owner
        .replace_offers(
            offers(ALL, &["write", "tcp"], None),
            RunLimits::default(),
        )
        .unwrap();
    let call = owner.owed.as_ref().unwrap().call.clone();
    let outcome = owner
        .reply(&call, Reply::Value(Ok(Value::Unit)), RunLimits::default())
        .unwrap();
    let done = finish(&mut owner, &mut host, outcome);
    assert_eq!(
        done,
        Outcome::Done(Ok(Value::Tuple(Rc::new(vec![
            Value::Unit,
            Value::Int(1001)
        ]))))
    );
}

#[test]
fn idle_replacement_then_run_uses_new_profile() {
    let mut source = session(ALL);
    let code = checked(&mut source, READS);
    let mut owner = CheckedMachine::new(offers(ALL, &[], None), None);
    // Between runs the host can omit read without rechecking anything.
    let swapped = offers(ALL, &["read"], Some(hundred));
    owner
        .replace_offers(Rc::clone(&swapped), RunLimits::default())
        .unwrap();
    assert!(Rc::ptr_eq(&owner.offers, &swapped));
    let mut host = Host::default();
    let first = owner.run(&code, RunLimits::default()).unwrap();
    let done = finish(&mut owner, &mut host, first);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(200))));
    // After the run ended, a replacement is idle again; the next begin
    // proves against it.
    owner
        .replace_offers(offers(ALL, &[], None), RunLimits::default())
        .unwrap();
    assert!(matches!(
        owner.run(&code, RunLimits::default()),
        Err(RunError::MissingMember { .. })
    ));
    owner
        .replace_offers(offers(ALL, &["read"], None), RunLimits::default())
        .unwrap();
    let first = owner.run(&code, RunLimits::default()).unwrap();
    let done = finish(&mut owner, &mut Host::default(), first);
    assert_eq!(done, Outcome::Done(Ok(Value::Int(3))));
}

#[test]
fn run_replace_dispatch_reply_matches_the_ordinary_machine() {
    let mut source = session(ALL);
    let code = checked(&mut source, READS);
    let fuel = Some(1_000_000);
    let original = offers(ALL, &["read"], None);
    let swapped = offers(ALL, &["read"], Some(hundred));
    let mut owner = CheckedMachine::new(Rc::clone(&original), fuel);
    let mut control = Machine::new(fuel);
    let mut legacy = control.run(&code.0.program);
    let mut outcome = owner.run(&code, RunLimits::default()).unwrap();
    assert_eq!(outcome, legacy);
    let Outcome::Request(request) = &legacy else {
        panic!("the first read: {legacy:?}")
    };
    owner
        .replace_offers(Rc::clone(&swapped), RunLimits::default())
        .unwrap();
    assert_eq!(
        owner.machine.charged(),
        control.charged(),
        "pure replacement"
    );
    // The control also uses the original handler for the owed call
    // and the new offers for later calls.
    let (mut host, mut served) = (Host::default(), Host::default());
    let reply =
        super::test_host::dispatch(&original, &mut served, &control, request);
    legacy = control.reply(&code.0.program, reply);
    let (call, reply) = dispatch(&mut owner, &mut host);
    outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    while let Outcome::Request(request) = &legacy {
        assert_eq!(outcome, legacy);
        assert_eq!(owner.machine.charged(), control.charged());
        let reply = super::test_host::dispatch(
            &swapped,
            &mut served,
            &control,
            request,
        );
        legacy = control.reply(&code.0.program, reply);
        let (call, reply) = dispatch(&mut owner, &mut host);
        outcome = owner.reply(&call, reply, RunLimits::default()).unwrap();
    }
    assert_eq!(outcome, legacy);
    assert_eq!(owner.machine.charged(), control.charged());
    assert_eq!(outcome, Outcome::Done(Ok(Value::Int(101))));
    assert_eq!((host.reads, host.seen.len()), (2, 2));
}
