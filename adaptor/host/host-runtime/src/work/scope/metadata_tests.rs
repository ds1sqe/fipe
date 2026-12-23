use super::*;
use crate::data::{DataGrants, DataLimits, MetadataError, SharedRecord};
use fipe_value::value;
fn setup() -> (SharedRecord, Context, Host, Scope, Task) {
    let r = SharedRecord::new([2, 7], DataLimits::default()).unwrap();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    h.register_data(
        "r",
        r.attach(DataGrants {
            schema: true,
            read: true,
            write: true,
            atomic: true,
        })
        .unwrap()
        .0,
    )
    .unwrap();
    let mut c = Context::default();
    let mut scope = h.scope(Limits::default()).unwrap();
    let checked = c.prepare("data.read_schema (data.request_schema (data.record \"r\")) \"counter\"").unwrap();
    let (task, _) = scope
        .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
        .unwrap();
    for _ in 0..100 {
        if scope.metadata_ticket(&h, &task).is_ok() {
            return (r, c, h, scope, task);
        }
        scope.drive(&mut h).unwrap();
    }
    panic!("metadata stop")
}
#[test]
fn queued_metadata_requires_both_budgets_and_cancellation_wins() {
    for cause in [
        Cause::Requested,
        Cause::Deadline,
        Cause::SiblingFailed,
        Cause::ScopeExit,
    ] {
        let (r, _c, mut h, mut scope, task) = setup();
        let ticket = scope.metadata_ticket(&h, &task).unwrap();
        let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
        assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
        for (observations, deliveries) in [(0, 1), (1, 0)] {
            scope.limits.observations = observations;
            scope.limits.deliveries = deliveries;
            scope.drive(&mut h).unwrap();
            assert_eq!(r.status().unwrap().successful_reads(), 0);
            assert!(scope.entries[0].running.borrow().pending.is_some());
            assert!(h.state.borrow().active_scope.is_none());
        }
        scope.limits.observations = 1;
        scope.limits.deliveries = 1;
        if cause == Cause::Deadline {
            scope.entries[0].deadline =
                Some(h.deadline_after(std::time::Duration::ZERO).unwrap());
        } else {
            scope.entries[0].requested = Some(cause);
        }
        scope.drive(&mut h).unwrap();
        assert!(scope.entries[0].running.borrow().pending.is_none());
        assert_eq!(
            r.status().unwrap().accounting().live(Dimension::CopyBytes),
            0
        );
        assert_eq!(r.status().unwrap().successful_reads(), 0);
        assert!(scope.metadata_ticket(&h, &task).is_err());
    }
}
#[test]
fn metadata_clock_fault_abandons_queued_reply_before_delivery() {
    let (record, _context, mut host, mut scope, task) = setup();
    scope.entries[0].deadline = Some(
        host.deadline_after(std::time::Duration::from_secs(60))
            .unwrap(),
    );
    let ticket = scope.metadata_ticket(&host, &task).unwrap();
    let reply = scope.take_metadata_reply(&host, &task, &ticket).unwrap();
    assert!(scope.publish_metadata(&mut host, &task, reply).is_ok());
    host.set_clock_available(false);
    scope.drive(&mut host).unwrap();
    let ScopedProgress::Done(result) = scope.observe(&mut host, &task).unwrap()
    else {
        panic!("published task fault")
    };
    let TaskEnd::Fault { fault, .. } = &result.end else {
        panic!("clock fault")
    };
    assert_eq!(fault.reason, value::Reason::Host("Unavailable".into()));
    assert_eq!(result.publications, 1);
    assert!(scope.entries[0].running.borrow().pending.is_none());
    assert_eq!(record.status().unwrap().successful_reads(), 0);
    assert_eq!(
        record
            .status()
            .unwrap()
            .accounting()
            .live(Dimension::CopyBytes),
        0
    );
    assert!(scope.metadata_ticket(&host, &task).is_err());
    host.set_clock_available(true);
    let ScopedProgress::Done(recovered) =
        scope.observe(&mut host, &task).unwrap()
    else {
        panic!("retained task fault")
    };
    assert_eq!(recovered, result);
}

#[test]
fn scope_stop_abandons_the_waiting_run() {
    let (_r, _c, mut h, mut scope, _task) = setup();
    assert!(!scope.entries[0]
        .running
        .borrow()
        .machine
        .frames()
        .is_empty());
    scope.close(&mut h).unwrap();
    // Clearing the fixture's own call is not enough: Core's run ends too.
    assert!(scope.entries[0]
        .running
        .borrow()
        .machine
        .frames()
        .is_empty());
    assert!(!scope.entries[0].running.borrow_mut().machine.abandon());
}
#[test]
fn a_call_core_refuses_ends_the_pass_with_a_clear_refusal() {
    let (_r, _c, mut h, mut scope, task) = setup();
    let ticket = scope.metadata_ticket(&h, &task).unwrap();
    let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
    assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
    // The fixture still holds the call, but Core no longer owes it.
    scope.entries[0].running.borrow_mut().machine.abandon();
    assert_eq!(scope.drive(&mut h), Err(Refusal::Association));
    let state = h.state.borrow();
    assert!(state.active_scope.is_none());
    assert!(state.pass_attempts.is_none());
}
#[test]
fn driving_after_an_answer_refusal_cancels_only_the_refused_task() {
    let (_r, mut c, mut h, mut scope, task) = setup();
    let checked = c.prepare("3").unwrap();
    let (sibling, _) = scope
        .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
        .unwrap();
    let ticket = scope.metadata_ticket(&h, &task).unwrap();
    let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
    assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
    scope.entries[0].running.borrow_mut().machine.abandon();
    assert_eq!(scope.drive(&mut h), Err(Refusal::Association));
    for _ in 0..100 {
        scope.drive(&mut h).unwrap();
        if scope.status().tasks == 0 {
            break;
        }
    }
    assert!(matches!(
        scope.observe(&mut h, &task).unwrap(),
        ScopedProgress::Done(TaskReport {
            end: TaskEnd::Cancelled { .. },
            publications: 1,
            ..
        })
    ));
    assert!(matches!(
        scope.observe(&mut h, &sibling).unwrap(),
        ScopedProgress::Done(TaskReport {
            end: TaskEnd::Computed {
                value: Value::Int(3),
                ..
            },
            ..
        })
    ));
    assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
}
#[test]
fn scope_drop_and_missing_reply_have_no_implicit_publication() {
    let (r, _c, mut h, mut scope, task) = setup();
    let before = r.status().unwrap();
    for _ in 0..3 {
        scope.drive(&mut h).unwrap();
    }
    assert_eq!(r.status().unwrap(), before);
    let ticket = scope.metadata_ticket(&h, &task).unwrap();
    let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
    let history = reply.snapshot().clone();
    assert!(scope.publish_metadata(&mut h, &task, reply).is_ok());
    drop(scope);
    assert_eq!(r.status().unwrap().successful_reads(), 0);
    assert!(r.status().unwrap().accounting().live(Dimension::CopyBytes) > 0);
    drop(history);
    assert_eq!(
        r.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
}
#[test]
fn metadata_task_pairing_preserves_rejected_reply() {
    let (_r, mut c, mut h, mut scope, task) = setup();
    let ticket = scope.metadata_ticket(&h, &task).unwrap();
    let reply = scope.take_metadata_reply(&h, &task, &ticket).unwrap();
    let checked = c.prepare("3").unwrap();
    let (other, _) = scope
        .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
        .unwrap();
    let Err(error) = scope.publish_metadata(&mut h, &other, reply) else {
        panic!("wrong task")
    };
    assert_eq!(error.error(), &MetadataError::Association);
    assert!(scope
        .publish_metadata(&mut h, &task, error.into_reply())
        .is_ok());
    for _ in 0..100 {
        scope.drive(&mut h).unwrap();
        if scope.entries[0].end.is_some() {
            break;
        }
    }
    assert!(matches!(
        scope.entries[0].end,
        Some(TaskEnd::Computed {
            value: Value::Int(2),
            ..
        })
    ));
}
/// A machine that looks calls up as it reaches them starts a task whose
/// member is withheld, so `dispatch` itself refuses.
#[test]
fn a_call_that_dispatch_refuses_ends_the_task() {
    let mut host = Host::with_limits(Limits::default()).unwrap();
    let mut context = Context::withholding(&["record"]);
    let mut scope = host.scope(Limits::default()).unwrap();
    let fine = context.prepare("1").unwrap();
    let options = OperationOptions::None;
    let (task, _) = scope
        .execute(&mut context, &mut host, &fine, None, options)
        .unwrap();
    let record = context.prepare("data.record \"r\"").unwrap();
    let offers = context.offers.clone();
    let mut machine =
        crate::work::interface::Machine::new(offers, None).at_call();
    machine.begin(&record.code, RunLimits::default()).unwrap();
    scope.entries[0].running.borrow_mut().machine = machine;
    let refused = (0..100).find_map(|_| scope.drive(&mut host).err());
    assert_eq!(refused, Some(Refusal::Member));
    assert!(host.state.borrow().active_scope.is_none());
    let ScopedProgress::Done(done) = scope.observe(&mut host, &task).unwrap()
    else {
        panic!("the task ends")
    };
    assert!(matches!(done.end, TaskEnd::Cancelled { .. }));
}
