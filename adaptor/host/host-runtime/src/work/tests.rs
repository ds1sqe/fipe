// Short names track Context, Host, streams and Work. Each test keeps
// one complete Work protocol scenario and its assertions together.
#![allow(clippy::many_single_char_names)]

use super::*;
use crate::work::interface::Machine;
use fipe_base::meter::{RunError, RunLimits};
use fipe_embed::embed::Outcome;
use fipe_value::value;
use std::os::unix::net::UnixStream;
fn done(progress: Progress) -> Value {
    match progress {
        Progress::Done(Ok(value)) => value,
        _ => panic!("value"),
    }
}
fn fault(progress: Progress, message: &str) -> Fault {
    let Progress::Done(Err(fault)) = progress else {
        panic!("fault")
    };
    assert_eq!(fault.reason, value::Reason::Host(message.into()));
    fault
}
fn started() -> (Context, Host, UnixStream, Value) {
    let mut c = Context::default();
    let mut h = Host::default();
    let (stream, peer) = UnixStream::pair().unwrap();
    h.register_stream("a", stream).unwrap();
    h.grant_start("a", true).unwrap();
    h.grant_observe(true);
    let checked = c
        .prepare("work.start_stream_read (work.stream \"a\")")
        .unwrap();
    let w = done(c.execute(&mut h, &checked, None).unwrap().1);
    (c, h, peer, w)
}
#[test]
fn all_checked_counter_overflows_preserve_state_and_followup_owed_call_terminates(
) {
    use std::io::Write;
    let (mut c, mut h, mut peer, w) = started();
    let old = c.source().to_string();
    c.serial = u64::MAX;
    assert_eq!(c.prepare("7").err(), Some(Refusal::Exhausted));
    assert_eq!(c.source(), old);
    assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
    assert_eq!(h.physical(), 1);
    c.serial = 1;
    h.state.borrow_mut().generation = u64::MAX;
    assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
    assert_eq!(h.physical(), 1);
    h.state.borrow_mut().generation = 1;
    h.state.borrow_mut().operations.next = u64::MAX;
    let p = c.prepare("work.start_stream_read").unwrap();
    let acquire = c.prepare("work.stream \"a\"").unwrap();
    let alias = done(c.execute(&mut h, &acquire, None).unwrap().1);
    // Busy precedes identity capacity for this already active endpoint.
    fault(
        c.execute(&mut h, &p, Some(alias.clone())).unwrap().1,
        "Busy",
    );
    peer.write_all(b"abc").unwrap();
    h.drive();
    fault(c.execute(&mut h, &p, Some(alias)).unwrap().1, "Exhausted");
    assert_eq!(h.physical(), 0);
    let checked = c.prepare("{ w => (work.wait w, work.wait w) }").unwrap();
    let (mut e, progress) =
        c.execute(&mut h, &checked, Some(w.clone())).unwrap();
    // This all-inline program is terminal and has performed two cached waits.
    done(progress);
    // Run and request identity is Core's CallId now; a rerun's calls are
    // fresh and owe nothing afterwards.
    let before = h.status(&w).unwrap();
    done(e.run(&c, &mut h, &checked, Some(w.clone())).unwrap());
    assert!(e.0.borrow().pending.is_none());
    assert_eq!(h.status(&w).unwrap().deliveries, before.deliveries + 2);
    let simple = c.prepare("7").unwrap();
    assert_eq!(
        done(e.run(&c, &mut h, &simple, None).unwrap()),
        Value::Int(7)
    );
}
#[test]
fn pending_witness_comes_through_the_invocation() {
    let (mut c, mut h, _peer, work) = started();
    let checked = c.prepare("work.stream \"a\"").unwrap();
    // At dispatch the handler reads the result type from the pending call.
    let limits = RunLimits::default();
    let mut machine = Machine::new(c.offers.clone(), Some(100_000));
    assert!(matches!(
        machine.run(&checked.code, limits).unwrap(),
        Outcome::Request(_)
    ));
    let (_, call) = machine.dispatch(&mut (), limits).unwrap().into_parts();
    assert_eq!(call.op, interface::Op::Work(interface::WorkOp::Stream));
    let witness = call.witness.expect("an owed resource");
    // The routed run issues the endpoint with that same witness.
    let Value::Resource(alias) =
        done(c.execute(&mut h, &checked, None).unwrap().1)
    else {
        panic!("issued endpoint")
    };
    assert_eq!(alias.resource_type(), &witness);
    // A call whose result is no resource sees no witness.
    let wait = c.prepare("work.wait").unwrap();
    let mut machine = Machine::new(c.offers.clone(), Some(100_000));
    assert!(matches!(
        machine.run_with_input(&wait.code, work, limits).unwrap(),
        Outcome::Request(_)
    ));
    let (_, call) = machine.dispatch(&mut (), limits).unwrap().into_parts();
    assert!(call.witness.is_none());
}
#[test]
fn malformed_identity_precedes_grants_and_leaves_native_effect_unchanged() {
    let (mut c, mut h, _peer, w) = started();
    let checked = c.prepare("work.wait").unwrap();
    h.grant_observe(false);
    let Value::Resource(reference) = &w else {
        unreachable!()
    };
    let ty = reference.resource_type().clone();
    let cases = [
        (
            ResourceDomain::new().issue(&ty, Rc::from(reference.key())),
            "Issuer",
        ),
        (reference.domain().issue(&ty, Rc::from(&b"bad"[..])), "Key"),
        (h.state.borrow().key(&ty, 99), "Key"),
    ];
    let before = h.status(&w).unwrap();
    for (alias, error) in cases {
        fault(c.execute(&mut h, &checked, Some(alias)).unwrap().1, error);
    }
    let endpoint = c.prepare("work.stream \"a\"").unwrap();
    let alias = done(c.execute(&mut h, &endpoint, None).unwrap().1);
    let Value::Resource(endpoint) = alias else {
        unreachable!()
    };
    let wrong_type = endpoint
        .domain()
        .issue(endpoint.resource_type(), Rc::from(reference.key()));
    assert_eq!(
        h.state.borrow().work(&wrong_type).err(),
        Some(Refusal::Type)
    );
    let mut key = 2_u64.to_le_bytes().to_vec();
    key.extend(1_u64.to_le_bytes());
    let stale = reference.domain().issue(&ty, Rc::from(key));
    fault(
        c.execute(&mut h, &checked, Some(stale)).unwrap().1,
        "Session",
    );
    assert_eq!(h.status(&w).unwrap(), before);
    assert_eq!(h.physical(), 1);
}
#[test]
fn fresh_session_nominal_types_refuse_original_work_before_admission() {
    use std::io::Write;
    let (mut c, mut h, mut peer, w) = started();
    peer.write_all(b"abc").unwrap();
    h.drive();
    let p = c.prepare("work.wait").unwrap();
    let before = h.status(&w).unwrap();
    let mut fresh = Context::default();
    let checked = fresh.prepare("work.wait").unwrap();
    let mut machine = Machine::new(fresh.offers.clone(), Some(100_000));
    // The original Work is not the fresh session's nominal Work: the input
    // gate refuses it before any handler runs.
    assert!(matches!(
        machine.run_with_input(&checked.code, w.clone(), RunLimits::default()),
        Err(RunError::InvalidInputReference { .. })
    ));
    assert_eq!(h.status(&w).unwrap(), before);
    assert_eq!(
        done(c.execute(&mut h, &p, Some(w)).unwrap().1),
        Value::text("abc")
    );
}
#[test]
fn original_nonprelude_err_schema_and_scope_counter_overflow_refuse() {
    let mut context = Context::default();
    let Outcome::Done(report) =
        context.session.line("type Pretend { Err(e: String) }")
    else {
        panic!("type definition")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let checked = context.prepare("Err \"fake\"").unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let (task, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    let mut completed = false;
    for _ in 0..100 {
        if let ScopedProgress::Done(report) =
            scope.observe(&mut host, &task).unwrap()
        {
            assert!(matches!(
                report.end,
                TaskEnd::Computed {
                    value: Value::Record(_),
                    ..
                }
            ));
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert_eq!(
        scope.report_err(&mut host, &task).err(),
        Some(Refusal::Type)
    );
    assert!(scope.status().failures.is_empty());
    assert!(!scope.status().closed);
    let before = host.accounting().unwrap();
    host.state.borrow_mut().next_scope = u64::MAX;
    assert_eq!(
        host.scope(Limits::default()).err(),
        Some(Refusal::Exhausted)
    );
    assert_eq!(host.accounting().unwrap(), before);
}

#[cfg(feature = "data")]
#[test]
fn data_epoch_reset_refusal_preserves_live_work_observer_machine_and_context() {
    use std::io::Write;
    let (mut c, mut h, mut peer, w) = started();
    let checked = c.prepare("work.wait").unwrap();
    let (mut execution, progress) =
        c.execute(&mut h, &checked, Some(w.clone())).unwrap();
    let Progress::Pending(observer) = progress else {
        panic!("pending original observer")
    };
    let status = h.status(&w).unwrap();
    let source = c.source().to_owned();
    let serial = c.serial;
    let generation = h.state.borrow().generation;
    h.state
        .borrow()
        .data
        .registry
        .borrow_mut()
        .exhaust_generation_for_test();
    assert_eq!(c.reset(&mut h).err(), Some(Refusal::Exhausted));
    assert_eq!(h.status(&w).unwrap(), status);
    assert_eq!(c.source(), source);
    assert_eq!(c.serial, serial);
    assert_eq!(h.state.borrow().generation, generation);
    assert!(execution.0.borrow().valid);
    assert!(execution.0.borrow().pending.is_some());
    peer.write_all(b"abc").unwrap();
    h.drive();
    assert_eq!(
        done(execution.observe(&mut h, &observer).unwrap()),
        Value::text("abc")
    );
}
