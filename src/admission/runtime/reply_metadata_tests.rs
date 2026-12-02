use super::*;

#[test]
fn reply_collection_refusal_stays_invalid_reply_and_keeps_waiting() {
    use super::test_host::{declarations, profile, Host, CB};
    use crate::admission::{CheckedSession, Limits, ProducerLimits, RunLimits};
    let modules = &[("cb", CB)];
    let mut source = CheckedSession::new(
        declarations(modules),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let publish = |source: &mut CheckedSession, text| {
        let Outcome::Done(report) = source.line(text) else {
            panic!("no files")
        };
        report.unwrap().into_executable().unwrap()
    };
    let mut owner =
        CheckedMachine::new(profile(modules, &["give"], None), None);
    let limits = RunLimits::default();
    let make = publish(&mut source, "f: Integer -> Integer = n => n + 1\nf");
    let Outcome::Done(Ok(callback)) = owner.run(&make, limits).unwrap() else {
        panic!("callback")
    };
    let code = publish(&mut source, "use cb\nrun: ((Integer -> Integer) * Integer) -> Integer = (f, n) => f n\nrun (cb.give ())");
    let Outcome::Request(request) = owner.run(&code, limits).unwrap() else {
        panic!("owed reply")
    };
    let mut host = Host {
        callback: Some(callback),
        ..Host::default()
    };
    let (call, reply) = owner.dispatch(&mut host, limits).unwrap().into_parts();
    // Keep the frozen reply domain valid while corrupting only its root
    // collection metadata, so this refusal cannot come from the first fit.
    let original = crate::admission::machine::replace_pending_result(
        &mut owner.machine,
        crate::hir::Type::Unit,
    );
    let before = alloc::format!("{:?}", owner.machine);
    assert_eq!(
        owner.reply(&call, reply.clone(), limits),
        Err(RunError::InvalidReply)
    );
    assert_eq!(alloc::format!("{:?}", owner.machine), before);
    assert_eq!(owner.next_stop(limits).unwrap(), Stop::Request(request));
    crate::admission::machine::replace_pending_result(
        &mut owner.machine,
        original,
    );
    assert_eq!(
        owner.reply(&call, reply, limits).unwrap(),
        Outcome::Done(Ok(Value::Int(6)))
    );
}
