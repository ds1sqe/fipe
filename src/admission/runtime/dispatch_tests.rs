//! Checked `next_stop`/`dispatch` (C7): the owed call keeps its emitted
//! Request and original binding, and its handler runs at most once.
use super::{
    test_host::{
        declarations, drive, drive_checked, profile, Host, GEN, IO, NET, RES,
    },
    CallId, CheckedMachine, RunError,
};
use crate::{
    admission::{
        producer::{CheckedSession, Executable},
        profile::{Entry, Invocation, Profile, Transport},
        Interface, Limits, ProducerLimits, ProfileLimits, RunLimits,
    },
    embed::{Outcome, Reply, Request},
    value::{Reason, Value},
    vm::{Machine, Stop},
};
use alloc::{format, rc::Rc, string::String, vec, vec::Vec};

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
/// Step to the next owed Host call.
fn request<H, R>(owner: &mut CheckedMachine<'_, H, R>) -> Request {
    loop {
        match owner.next_stop(RunLimits::default()).unwrap() {
            Stop::Request(request) => return request,
            Stop::Done(result) => panic!("the run asks the Host: {result:?}"),
            _ => (),
        }
    }
}
fn selector<H, R>(profile: &Profile<'_, H, R>, name: &str) -> usize {
    profile
        .interface()
        .members()
        .iter()
        .position(|source| source.member.name == name)
        .unwrap()
}
fn writer(source: &mut CheckedSession) -> CheckedMachine<'static, Host, Reply> {
    let code = checked(source, "use io\n(io.write 7, io.write 8)");
    let mut owner = CheckedMachine::new(
        profile(&[("io", IO)], &["read", "write"], None),
        None,
    );
    owner.begin(&code, RunLimits::default()).unwrap();
    owner
}
fn current(owner: &CheckedMachine<'_, Host, Reply>) -> CallId {
    owner.owed.as_ref().unwrap().call.clone()
}

#[test]
fn next_stop_reports_owed_host_call_with_bound_entry() {
    let mut source = session(&[("io", IO)]);
    let mut owner = writer(&mut source);
    let mut unbegun = CheckedMachine::new(Rc::clone(&owner.profile), None);
    assert_eq!(
        unbegun.next_stop(RunLimits::default()),
        Err(RunError::InvalidCall)
    );
    let emitted = request(&mut owner);
    let Request::Call {
        declaration,
        arguments,
        ..
    } = &emitted
    else {
        panic!("a Host call")
    };
    assert_eq!(arguments, &[Value::Int(7)]);
    let owed = owner.owed.as_ref().unwrap();
    assert_eq!(owed.request, emitted, "the emitted owned Request is kept");
    assert_eq!(owed.declaration, *declaration);
    assert_eq!(owed.selector, selector(&owner.profile, "write"));
    assert!(
        Rc::ptr_eq(&owed.profile, &owner.profile),
        "bound to its original profile"
    );
    assert!(!owed.dispatched);
    // Reported again from the retained Request; the run does not step.
    let before = format!("{:?}", owner.machine);
    assert_eq!(
        owner.next_stop(RunLimits::default()),
        Ok(Stop::Request(emitted))
    );
    assert_eq!(format!("{:?}", owner.machine), before);
    // A later profile change does not retarget the owed call.
    owner.profile = profile(&[("io", IO)], &["write"], None);
    let mut host = Host::default();
    owner.dispatch(&mut host, RunLimits::default()).unwrap();
    let write = selector(&owner.owed.as_ref().unwrap().profile, "write");
    assert_eq!(host.seen[0].0, write);
    assert_eq!(host.file, [7]);
}

#[test]
fn dispatch_invokes_handler_once_with_current_call_id() {
    let mut source = session(&[("io", IO)]);
    let mut owner = writer(&mut source);
    let mut host = Host::default();
    request(&mut owner);
    assert_eq!(host.seen.len(), 0, "reaching a stop invokes nothing");
    let dispatched = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    assert_eq!(dispatched.call_id(), &current(&owner));
    assert!(owner.current(dispatched.call_id()).is_ok());
    assert_eq!(dispatched.result(), &Reply::Value(Ok(Value::Unit)));
    assert_eq!((host.writes, host.file.as_slice()), (1, &[7][..]));
    let (selector, site, arguments) = &host.seen[0];
    assert_eq!(*selector, selector_of_write(&owner));
    assert_ne!(*site, crate::token::Span::default(), "the original site");
    assert_eq!(arguments, &[Value::Int(7)]);
    let first = dispatched.call_id().clone();
    owner.legacy_answer(dispatched.into_parts().1);
    request(&mut owner);
    let second = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    assert_ne!(second.call_id(), &first, "each request has its own CallId");
    owner.legacy_answer(second.into_parts().1);
    let (result, _) = drive_checked(&mut owner, &mut host);
    assert!(result.is_ok());
    assert_eq!(host.file, [7, 8]);
}
fn selector_of_write(owner: &CheckedMachine<'_, Host, Reply>) -> usize {
    selector(&owner.profile, "write")
}

#[test]
fn repeated_dispatch_is_already_dispatched() {
    let mut source = session(&[("io", IO)]);
    let mut owner = writer(&mut source);
    let mut host = Host::default();
    assert_eq!(
        owner.dispatch(&mut host, RunLimits::default()).err(),
        Some(RunError::InvalidCall),
        "nothing is owed before the first stop"
    );
    request(&mut owner);
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    let before = format!("{:?}", owner.machine);
    for _ in 0..2 {
        assert_eq!(
            owner.dispatch(&mut host, RunLimits::default()).err(),
            Some(RunError::AlreadyDispatched)
        );
    }
    assert_eq!(format!("{:?}", owner.machine), before);
    assert_eq!((host.writes, host.seen.len()), (1, 1), "invoked once");
    owner.legacy_answer(reply.into_parts().1);
    assert_eq!(
        owner.dispatch(&mut host, RunLimits::default()).err(),
        Some(RunError::InvalidCall),
        "a replied call cannot be dispatched"
    );
    assert_eq!(host.seen.len(), 1);
}

#[test]
fn foreign_or_stale_call_id_is_invalid_call() {
    let mut source = session(&[("io", IO)]);
    let code = checked(&mut source, "use io\n(io.write 7, io.write 8)");
    let mut owner = writer(&mut source);
    let mut other = writer(&mut source);
    request(&mut owner);
    request(&mut other);
    let mine = current(&owner);
    let theirs = current(&other);
    assert!(owner.current(&mine).is_ok());
    assert_eq!(owner.current(&theirs).err(), Some(RunError::InvalidCall));
    // Equal run/request/profile numbers on another owner are not this call.
    let forged = CallId {
        machine: Rc::new(()),
        ..mine.clone()
    };
    assert_eq!(owner.current(&forged).err(), Some(RunError::InvalidCall));
    let mut host = Host::default();
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    owner.legacy_answer(reply.into_parts().1);
    request(&mut owner);
    assert_eq!(
        owner.current(&mine).err(),
        Some(RunError::InvalidCall),
        "a retired request's id is stale"
    );
    let next = current(&owner);
    owner.begin(&code, RunLimits::default()).unwrap();
    request(&mut owner);
    assert_eq!(
        owner.current(&next).err(),
        Some(RunError::InvalidCall),
        "a new run makes every earlier id stale"
    );
    assert!(owner.current(&current(&owner)).is_ok());
}

/// A native result that can report its service unavailable without a reply.
#[derive(Debug, PartialEq)]
enum Native {
    Reply(Reply),
    Unavailable,
}

#[test]
fn native_unavailable_is_distinct_from_runtime_fault() {
    let mut source = session(&[("io", IO)]);
    let code = checked(&mut source, "use io\nio.read ()");
    let interface =
        Interface::check(&declarations(&[("io", IO)]), &[], Limits::default())
            .unwrap();
    let read = interface
        .members()
        .iter()
        .position(|source| source.member.name == "read")
        .unwrap();
    let entries = vec![Entry::new(
        read,
        Transport::Scalar,
        |down: &mut bool, _: Invocation<'_>| {
            if *down {
                Native::Unavailable
            } else {
                Native::Reply(Reply::Value(Err(String::from("disk failed"))))
            }
        },
    )];
    let profile = Rc::new(
        Profile::new(interface, entries, ProfileLimits::default()).unwrap(),
    );
    let mut owner = CheckedMachine::new(profile, None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let emitted = request(&mut owner);
    let mut down = true;
    let unavailable = owner.dispatch(&mut down, RunLimits::default()).unwrap();
    assert_eq!(unavailable.result(), &Native::Unavailable);
    assert_eq!(
        owner.next_stop(RunLimits::default()),
        Ok(Stop::Request(emitted)),
        "an unavailable native leaves the call owed, not faulted"
    );
    let mut owner = CheckedMachine::new(Rc::clone(&owner.profile), None);
    owner.begin(&code, RunLimits::default()).unwrap();
    request(&mut owner);
    down = false;
    let failed = owner.dispatch(&mut down, RunLimits::default()).unwrap();
    let (_, Native::Reply(reply)) = failed.into_parts() else {
        panic!("a native reply")
    };
    owner.machine.answer(reply);
    owner.owed = None;
    let Ok(Stop::Done(Err(fault))) = owner.next_stop(RunLimits::default())
    else {
        panic!("a runtime Fault ends the run")
    };
    assert_eq!(fault.reason, Reason::Host(String::from("disk failed")));
}

#[test]
fn missing_grant_refuses_per_effect() {
    let mut source = session(&[("io", IO)]);
    let mut owner = writer(&mut source);
    let mut host = Host::default();
    request(&mut owner);
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    owner.legacy_answer(reply.into_parts().1);
    // Admission held; the grant is revoked between the two effects.
    host.write_revoked = true;
    request(&mut owner);
    let refused = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    assert_eq!(
        refused.result(),
        &Reply::Value(Err(String::from("NoGrant: write")))
    );
    assert_eq!((host.writes, host.file.as_slice()), (1, &[7][..]));
    assert_eq!(host.seen.len(), 2, "the second handler ran and refused");
    owner.legacy_answer(refused.into_parts().1);
    let Ok(Stop::Done(Err(fault))) = owner.next_stop(RunLimits::default())
    else {
        panic!("the refused effect Faults at its own call")
    };
    assert_eq!(fault.reason, Reason::Host(String::from("NoGrant: write")));
}

#[test]
fn generic_member_integer_and_string_dispatch_in_both_orders() {
    let mut source = session(&[("gen", GEN)]);
    for (text, first, second) in [
        (
            "use gen\n(gen.echo 1, gen.echo \"x\")",
            Value::Int(1),
            Value::Text(Rc::new(String::from("x"))),
        ),
        (
            "use gen\n(gen.echo \"x\", gen.echo 1)",
            Value::Text(Rc::new(String::from("x"))),
            Value::Int(1),
        ),
    ] {
        let code = checked(&mut source, text);
        let profile = profile(&[("gen", GEN)], &["echo"], None);
        let mut owner = CheckedMachine::new(Rc::clone(&profile), None);
        owner.begin(&code, RunLimits::default()).unwrap();
        let mut host = Host::default();
        let checked = drive_checked(&mut owner, &mut host);
        let seen: Vec<_> =
            host.seen.iter().map(|(_, _, args)| args.clone()).collect();
        assert_eq!(seen, [vec![first.clone()], vec![second.clone()]]);
        assert_eq!(checked.0, Ok(Value::Tuple(Rc::new(vec![first, second]))));
        let mut control = Machine::new(None);
        control.begin(&code.0.program);
        assert_eq!(
            checked,
            drive(&mut control, &profile, &mut Host::default())
        );
    }
}

#[test]
fn resource_composite_dispatch_keeps_issuer() {
    let mut source = session(&[("res", RES)]);
    let code = checked(&mut source, "use res\nres.pair ()");
    let profile = profile(&[("res", RES)], &["pair"], None);
    let mut owner = CheckedMachine::new(profile, None);
    owner.begin(&code, RunLimits::default()).unwrap();
    let mut host = Host::default();
    request(&mut owner);
    let fuel = owner.machine.charged();
    let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
    assert_eq!(
        owner.machine.charged(),
        fuel,
        "the pending projection charges no VM fuel"
    );
    owner.legacy_answer(reply.into_parts().1);
    let (result, _) = drive_checked(&mut owner, &mut host);
    let Ok(Value::Tuple(parts)) = result else {
        panic!("a composite result: {result:?}")
    };
    assert_eq!(parts[1], Value::Int(42));
    let Value::Resource(issued) = &parts[0] else {
        panic!("a genuine resource")
    };
    assert_eq!(issued.domain(), &host.domain, "the issuer is kept");
    assert_eq!(parts[0], host.issued[0]);
    let registered = crate::value::resource::ResourceType::registered(
        &code.0.program.tables.borrow(),
        "res",
        "Handle",
    )
    .unwrap();
    assert_eq!(issued.resource_type(), &registered);
}

#[test]
fn begin_next_stop_dispatch_matches_the_ordinary_machine() {
    let both = &[("io", IO), ("net", NET)];
    let mut source = session(both);
    let code = checked(
        &mut source,
        "use io\nuse net\nf: Integer -> Integer = x => net.tcp (x + (io.read ()))\nf",
    );
    let profile = profile(both, &["read", "tcp"], None);
    let mut owner = CheckedMachine::new(Rc::clone(&profile), Some(1_000_000));
    owner
        .begin_with_input(&code, Value::Int(5), RunLimits::default())
        .unwrap();
    let mut host = Host::default();
    let checked = drive_checked(&mut owner, &mut host);
    let mut control = Machine::new(Some(1_000_000));
    control
        .begin_with_input(&code.0.program, Value::Int(5))
        .unwrap();
    let legacy = drive(&mut control, &profile, &mut Host::default());
    assert_eq!(checked, legacy, "same result and fuel");
    assert_eq!(checked.0, Ok(Value::Int(1006)));
    assert_eq!((host.reads, host.tcp, host.seen.len()), (1, 1, 2));
    assert_eq!(
        owner.next_stop(RunLimits::default()),
        Err(RunError::InvalidCall),
        "an ended run has no further stop"
    );
}

#[test]
fn deferred_generic_transport_is_checked_against_actual_arguments() {
    let mut source = session(&[("gen", GEN)]);
    for (text, actual) in [
        ("3", Value::Int(3)),
        ("\"t\"", Value::Text(Rc::new(String::from("t")))),
    ] {
        let code = checked(
            &mut source,
            &format!(
                "use gen\nrelay: a -> a = v => gen.echo v\n(relay, gen.echo {text})"
            ),
        );
        let profile = profile(&[("gen", GEN)], &["echo"], None);
        let mut owner = CheckedMachine::new(Rc::clone(&profile), None);
        owner.begin(&code, RunLimits::default()).unwrap();
        request(&mut owner);
        let owed = owner.owed.as_mut().unwrap();
        assert_eq!(
            owed.deferred.len(),
            2,
            "the retained relay defers its argument and result"
        );
        // An actual non-scalar argument fails the deferred transport before
        // the handler runs, and leaves the call undispatched.
        let Request::Call { arguments, .. } = &mut owed.request else {
            unreachable!()
        };
        let original = core::mem::replace(
            &mut arguments[0],
            Value::Seq(Rc::new(vec![Value::Int(1)])),
        );
        let mut host = Host::default();
        assert!(matches!(
            owner.dispatch(&mut host, RunLimits::default()),
            Err(RunError::UnsupportedTransport { .. })
        ));
        assert_eq!(host.seen.len(), 0);
        let owed = owner.owed.as_mut().unwrap();
        assert!(!owed.dispatched);
        let Request::Call { arguments, .. } = &mut owed.request else {
            unreachable!()
        };
        arguments[0] = original;
        let reply = owner.dispatch(&mut host, RunLimits::default()).unwrap();
        assert_eq!(reply.result(), &Reply::Value(Ok(actual.clone())));
        owner.legacy_answer(reply.into_parts().1);
        let (result, _) = drive_checked(&mut owner, &mut host);
        let Ok(Value::Tuple(parts)) = result else {
            panic!("the run completes: {result:?}")
        };
        assert_eq!(parts[1], actual);
    }
}
