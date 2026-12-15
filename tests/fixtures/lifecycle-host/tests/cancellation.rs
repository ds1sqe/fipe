//! Scoped cancellation, task outcomes, deadlines, error classification, progress and fuel.
// Short names track Context, Host, scope, task and buffer. Each test keeps
// cancellation, peer progress and retirement assertions together.
#![allow(clippy::many_single_char_names)]
#![expect(clippy::too_many_lines)]
mod fifo;
#[path = "cancellation/limits.rs"]
mod limits;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[path = "cancellation/native.rs"]
mod native;
#[path = "cancellation/unscoped.rs"]
mod unscoped;

use fipe::{value::Value, vm::Fault};
use fipe_lifecycle_host_proof::work::*;
use std::{io::Write, os::unix::net::UnixStream, time::Duration};

fn finish(scope: &mut Scope, host: &mut Host, task: &Task) -> TaskReport {
    for _ in 0..2000 {
        if let ScopedProgress::Done(report) = scope.observe(host, task).unwrap()
        {
            return report;
        }
    }
    panic!("task failed to make bounded progress")
}
fn value(report: TaskReport) -> Value {
    match report.end {
        TaskEnd::Computed { value, .. } => value,
        end => panic!("computed: {end:?}"),
    }
}
fn start(
    context: &mut Context,
    host: &mut Host,
) -> (Scope, Task, Value, UnixStream) {
    let (stream, peer) = UnixStream::pair().unwrap();
    host.register_stream("a", stream).unwrap();
    host.grant_start("a", true).unwrap();
    host.grant_observe(true);
    host.grant_cancel(true);
    let mut scope = host.scope(Limits::default()).unwrap();
    let checked = context
        .prepare("work.start_stream_read (work.stream \"a\")")
        .unwrap();
    let (task, _) = scope
        .execute(context, host, &checked, None, OperationOptions::None)
        .unwrap();
    let work = value(finish(&mut scope, host, &task));
    (scope, task, work, peer)
}
#[test]
fn request_ack_stops_stream_attempts_without_replacing_computed_task_or_republishing(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (mut s, task, work, mut peer) = start(&mut c, &mut h);
    let computed = finish(&mut s, &mut h, &task);
    let cancel = h.cancel_handle(&work).unwrap();
    let request = cancel.request().unwrap();
    assert_eq!(request.status().requested, Some(Cause::Requested));
    assert!(!request.status().acknowledged);
    let attempts = h.status(&work).unwrap().attempts;
    h.drive();
    assert!(request.status().acknowledged);
    assert!(!request.status().physical);
    assert_eq!(h.status(&work).unwrap().attempts, attempts);
    assert_eq!(
        h.outcome(&work).unwrap().outcome,
        Some(WorkOutcome::Cancelled)
    );
    let wait = c.prepare("work.wait").unwrap();
    let Progress::Done(Err(legacy)) =
        c.execute(&mut h, &wait, Some(work.clone())).unwrap().1
    else {
        panic!("legacy cancellation fault")
    };
    assert_eq!(legacy.reason, fipe::value::Reason::Host("Cancelled".into()));
    assert_eq!(&c.source()[legacy.span.start..legacy.span.end], "work.wait");
    peer.write_all(b"abc").unwrap();
    h.drive();
    assert_eq!(h.status(&work).unwrap().publications, 1);
    assert_eq!(finish(&mut s, &mut h, &task), computed);
    assert!(matches!(s.join(&mut h).unwrap(), Join::Done(_)));
}
#[test]
fn actual_err_is_immutable_and_classification_is_separate_idempotent_and_scoped(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let mut s = h.scope(Limits::default()).unwrap();
    let err = c.prepare("Err \"recoverable\"").unwrap();
    let waiting = c.prepare("7").unwrap();
    let (failed, _) = s
        .execute(&mut c, &mut h, &err, None, OperationOptions::None)
        .unwrap();
    let before = finish(&mut s, &mut h, &failed);
    let (sibling, _) = s
        .execute(&mut c, &mut h, &waiting, None, OperationOptions::None)
        .unwrap();
    let status = s.report_err(&mut h, &failed).unwrap();
    assert_eq!(status.failures.len(), 1);
    assert!(
        matches!(&status.failures[0], FailureClassification::RecoverableErr { payload, .. } if payload == &Value::text("recoverable"))
    );
    assert_eq!(s.report_err(&mut h, &failed).unwrap().failures.len(), 1);
    assert_eq!(finish(&mut s, &mut h, &failed), before);
    assert!(matches!(
        finish(&mut s, &mut h, &sibling).end,
        TaskEnd::Cancelled { .. }
    ));
    s.close(&mut h).unwrap();
    assert_eq!(s.report_err(&mut h, &failed).err(), Some(Refusal::Closed));
}
#[test]
fn fault_keeps_original_span_and_stops_siblings_while_err_is_ordinary_data() {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let mut s = h.scope(Limits::default()).unwrap();
    let err = c.prepare("Err \"data\"").unwrap();
    let (t, _) = s
        .execute(&mut c, &mut h, &err, None, OperationOptions::None)
        .unwrap();
    assert!(matches!(
        finish(&mut s, &mut h, &t).end,
        TaskEnd::Computed { .. }
    ));
    assert!(!s.status().closed);
    let fault = c.prepare("work.file \"missing\"").unwrap();
    let Progress::Done(Err(expected)) =
        c.execute(&mut h, &fault, None).unwrap().1
    else {
        panic!("legacy fault")
    };
    let (t, _) = s
        .execute(&mut c, &mut h, &fault, None, OperationOptions::None)
        .unwrap();
    let report = finish(&mut s, &mut h, &t);
    let TaskEnd::Fault {
        fault: Fault { span, .. },
        source,
    } = &report.end
    else {
        panic!("Fault")
    };
    assert_eq!(span, &expected.span);
    assert_eq!(&source[span.start..span.end], "work.file \"missing\"");
    assert_eq!(s.status().failures.len(), 1);
    assert_eq!(finish(&mut s, &mut h, &t), report);
}
#[test]
fn zero_deadline_never_starts_and_foreign_or_overflow_clock_refuses() {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let other = Host::with_limits(Limits::default()).unwrap();
    let mut s = h.scope(Limits::default()).unwrap();
    let p = c
        .prepare("work.start_stream_read (work.stream \"unregistered\")")
        .unwrap();
    assert_eq!(
        s.execute(
            &mut c,
            &mut h,
            &p,
            None,
            OperationOptions::At(other.deadline_after(Duration::ZERO).unwrap())
        )
        .err(),
        Some(Refusal::Clock)
    );
    assert_eq!(
        s.execute(
            &mut c,
            &mut h,
            &p,
            None,
            OperationOptions::After(Duration::MAX)
        )
        .err(),
        Some(Refusal::Clock)
    );
    let (task, progress) = s
        .execute(
            &mut c,
            &mut h,
            &p,
            None,
            OperationOptions::After(Duration::ZERO),
        )
        .unwrap();
    assert!(matches!(
        progress,
        ScopedProgress::Done(TaskReport {
            end: TaskEnd::TimedOut { .. },
            ..
        })
    ));
    assert!(matches!(
        finish(&mut s, &mut h, &task).end,
        TaskEnd::TimedOut { .. }
    ));
    assert_eq!(h.physical(), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::InputBytes), 0);
}

#[test]
fn external_waiter_cancellation_preserves_producer_and_computed_work_is_owned_until_close(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (mut owner, task, work, mut peer) = start(&mut c, &mut h);
    let immutable = finish(&mut owner, &mut h, &task);
    let mut waiter = h.scope(Limits::default()).unwrap();
    let p = c.prepare("work.wait").unwrap();
    let (waiting, _) = waiter
        .execute(
            &mut c,
            &mut h,
            &p,
            Some(work.clone()),
            OperationOptions::None,
        )
        .unwrap();
    for _ in 0..50 {
        if matches!(
            waiter.observe(&mut h, &waiting).unwrap(),
            ScopedProgress::Waiting
        ) {
            break;
        }
    }
    waiter.close(&mut h).unwrap();
    assert!(matches!(
        finish(&mut waiter, &mut h, &waiting).end,
        TaskEnd::Cancelled { .. }
    ));
    assert_eq!(h.outcome(&work).unwrap().outcome, None);
    peer.write_all(b"abc").unwrap();
    h.drive();
    owner.close(&mut h).unwrap();
    assert_eq!(finish(&mut owner, &mut h, &task), immutable);
    assert!(matches!(
        h.outcome(&work).unwrap().outcome,
        Some(WorkOutcome::Read(_))
    ));
}

#[test]
fn scoped_input_rejects_nested_or_ordinary_graphs_and_fuel_fault_is_not_cancellation(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let mut scope = h.scope(Limits::default()).unwrap();
    let p = c.prepare("{ x => x }").unwrap();
    for input in [
        Value::Int(7),
        Value::seq(vec![Value::Int(1)]),
        Value::Tuple(std::rc::Rc::new(vec![
            Value::Tuple(std::rc::Rc::new(vec![])),
            Value::Unit,
        ])),
    ] {
        assert_eq!(
            scope
                .execute(
                    &mut c,
                    &mut h,
                    &p,
                    Some(input),
                    OperationOptions::None
                )
                .err(),
            Some(Refusal::Input)
        );
    }
    assert_eq!(h.accounting().unwrap().live(Dimension::Tasks), 0);
    let mut limits = Limits::default();
    limits.fuel = 0;
    let mut fuel = h.scope(limits).unwrap();
    let p = c.prepare("7").unwrap();
    let (task, _) = fuel
        .execute(&mut c, &mut h, &p, None, OperationOptions::None)
        .unwrap();
    assert!(matches!(
        finish(&mut fuel, &mut h, &task).end,
        TaskEnd::Fault { .. }
    ));
    assert_eq!(fuel.status().failures.len(), 1);
}
#[test]
fn err_policy_rejects_ok_spoofed_nominal_schema_and_foreign_task_without_cancelling(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let mut scope = h.scope(Limits::default()).unwrap();
    for source in ["Ok 7", "\"Err(fake)\""] {
        let p = c.prepare(source).unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        finish(&mut scope, &mut h, &task);
        assert_eq!(scope.report_err(&mut h, &task).err(), Some(Refusal::Type));
        assert!(!scope.status().closed);
        assert!(scope.status().failures.is_empty());
    }
    let mut foreign = h.scope(Limits::default()).unwrap();
    let p = c.prepare("Err \"foreign\"").unwrap();
    let (task, _) = foreign
        .execute(&mut c, &mut h, &p, None, OperationOptions::None)
        .unwrap();
    finish(&mut foreign, &mut h, &task);
    assert_eq!(
        scope.report_err(&mut h, &task).err(),
        Some(Refusal::Association)
    );
    assert!(!scope.status().closed);
}

#[test]
fn bounded_round_robin_progress_and_pending_attempts_do_not_spin_or_step_owed_calls(
) {
    fn run(global: bool) {
        let mut c = Context::default();
        let mut limits = Limits::default();
        limits.stops = 1;
        limits.attempts = 1;
        limits.observations = 1;
        limits.deliveries = 1;
        let mut h = Host::with_limits(if global {
            limits.clone()
        } else {
            Limits::default()
        })
        .unwrap();
        h.grant_observe(true);
        h.grant_cancel(true);
        let (a, mut peer_a) = UnixStream::pair().unwrap();
        let (b, mut peer_b) = UnixStream::pair().unwrap();
        h.register_stream("a", a).unwrap();
        h.register_stream("b", b).unwrap();
        h.grant_start("a", true).unwrap();
        h.grant_start("b", true).unwrap();
        let mut s = h
            .scope(if global { Limits::default() } else { limits })
            .unwrap();
        let a = c
            .prepare("work.start_stream_read (work.stream \"a\")")
            .unwrap();
        let b = c
            .prepare("work.start_stream_read (work.stream \"b\")")
            .unwrap();
        let (a, pa) = s
            .execute(&mut c, &mut h, &a, None, OperationOptions::None)
            .unwrap();
        let (b, pb) = s
            .execute(&mut c, &mut h, &b, None, OperationOptions::None)
            .unwrap();
        assert!(matches!(pa, ScopedProgress::Yielded));
        assert!(matches!(pb, ScopedProgress::Yielded));
        let wa = value(finish(&mut s, &mut h, &a));
        let wb = value(finish(&mut s, &mut h, &b));
        let wait = c.prepare("work.wait").unwrap();
        let (waiting_a, _) = s
            .execute(
                &mut c,
                &mut h,
                &wait,
                Some(wa.clone()),
                OperationOptions::None,
            )
            .unwrap();
        let (waiting_b, _) = s
            .execute(
                &mut c,
                &mut h,
                &wait,
                Some(wb.clone()),
                OperationOptions::None,
            )
            .unwrap();
        for _ in 0..100 {
            let before = h.status(&wa).unwrap().attempts
                + h.status(&wb).unwrap().attempts;
            s.drive(&mut h).unwrap();
            let after = h.status(&wa).unwrap().attempts
                + h.status(&wb).unwrap().attempts;
            assert!(after - before <= 1);
        }
        assert!(matches!(
            s.observe(&mut h, &waiting_a).unwrap(),
            ScopedProgress::Waiting
        ));
        assert!(matches!(
            s.observe(&mut h, &waiting_b).unwrap(),
            ScopedProgress::Waiting
        ));
        let pure_a = c.prepare("41 + 1").unwrap();
        let pure_b = c.prepare("6 * 7").unwrap();
        let (pure_a, _) = s
            .execute(&mut c, &mut h, &pure_a, None, OperationOptions::None)
            .unwrap();
        let (pure_b, _) = s
            .execute(&mut c, &mut h, &pure_b, None, OperationOptions::None)
            .unwrap();
        assert_eq!(value(finish(&mut s, &mut h, &pure_a)), Value::Int(42));
        assert_eq!(value(finish(&mut s, &mut h, &pure_b)), Value::Int(42));
        s.cancel(&mut h).unwrap();
        let before =
            h.status(&wa).unwrap().attempts + h.status(&wb).unwrap().attempts;
        s.drive(&mut h).unwrap();
        peer_a.write_all(b"aaa").unwrap();
        peer_b.write_all(b"bbb").unwrap();
        for _ in 0..10 {
            s.drive(&mut h).unwrap();
        }
        assert_eq!(
            h.status(&wa).unwrap().attempts + h.status(&wb).unwrap().attempts,
            before
        );
        assert!(matches!(
            finish(&mut s, &mut h, &waiting_a).end,
            TaskEnd::Cancelled { .. }
        ));
        assert!(matches!(
            finish(&mut s, &mut h, &waiting_b).end,
            TaskEnd::Cancelled { .. }
        ));
        assert_eq!(h.physical(), 0);
    }
    run(true);
    run(false);
}

#[cfg(target_os = "linux")]
#[test]
fn real_native_directory_error_remains_distinct_and_conservatively_consumes_view_revision(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    h.grant_observe(true);
    h.register_file("directory", std::env::temp_dir()).unwrap();
    h.grant_start("directory", true).unwrap();
    let buffer = h.buffer(b"!old?").unwrap();
    h.register_view("bytes", &buffer, 1, 3).unwrap();
    h.grant_view("bytes", true).unwrap();
    let p = c.prepare("work.start_read_into (work.file \"directory\") (work.view \"bytes\")").unwrap();
    h.inject_setup_failure();
    let Progress::Done(Err(setup)) = c.execute(&mut h, &p, None).unwrap().1
    else {
        panic!("controlled setup refusal")
    };
    assert_eq!(setup.reason, fipe::value::Reason::Host("Setup".into()));
    assert_eq!(&*buffer.snapshot().unwrap(), b"!old?");
    assert_eq!(buffer.revision(), Ok(0));
    assert_eq!(h.accounting().unwrap().live(Dimension::PhysicalJobs), 0);
    assert_eq!(h.accounting().unwrap().reserved(Dimension::InputBytes), 0);
    assert_eq!(
        h.accounting().unwrap().committed(Dimension::HandoffBytes),
        0
    );
    assert!(!h
        .native_retirement("directory")
        .unwrap()
        .status()
        .events
        .contains(&fipe_lifecycle_host_proof::Event::Start));
    let Progress::Done(Ok(work)) = c.execute(&mut h, &p, None).unwrap().1
    else {
        panic!("accepted native read")
    };
    while h.physical() != 0 {
        h.drive();
        std::thread::yield_now();
    }
    let report = h.outcome(&work).unwrap();
    assert_eq!(
        report.outcome,
        Some(WorkOutcome::Read(ReadOutcome::NativeError(
            std::io::ErrorKind::IsADirectory
        )))
    );
    assert_eq!(
        report.physical_read(),
        Some(&NativeRead::Error(std::io::ErrorKind::IsADirectory))
    );
    assert_eq!(
        report.native.unwrap().status().primary_error,
        Some(std::io::ErrorKind::IsADirectory)
    );
    assert_eq!(&*buffer.snapshot().unwrap(), b"!old?");
    assert_eq!(buffer.revision(), Ok(1));
    assert_eq!(h.accounting().unwrap().committed(Dimension::InputBytes), 0);
    assert_eq!(h.accounting().unwrap().reserved(Dimension::InputBytes), 0);
    assert_eq!(h.accounting().unwrap().live(Dimension::PhysicalJobs), 0);
}

#[test]
fn exact_total_vm_fuel_succeeds_and_one_less_preserves_original_budget_fault() {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let p = c.prepare("41 + 1").unwrap();
    let mut measuring = h.scope(Limits::default()).unwrap();
    let (task, _) = measuring
        .execute(&mut c, &mut h, &p, None, OperationOptions::None)
        .unwrap();
    let measured = finish(&mut measuring, &mut h, &task);
    let full = measured.fuel_used;
    assert!(full > 0);
    assert_eq!(value(measured), Value::Int(42));
    for allowance in [full, full - 1] {
        let mut limits = Limits::default();
        limits.fuel = allowance;
        let mut scope = h.scope(limits).unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        let report = finish(&mut scope, &mut h, &task);
        if allowance == full {
            assert_eq!(value(report), Value::Int(42));
        } else {
            assert!(matches!(
                report.end,
                TaskEnd::Fault {
                    fault: Fault {
                        reason: fipe::value::Reason::Budget,
                        ..
                    },
                    ..
                }
            ));
        }
    }
}
