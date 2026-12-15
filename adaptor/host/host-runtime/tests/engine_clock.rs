//! Task clock readings, deadline admission, cancellation and fault recovery.
#![cfg(unix)]
use fipe_host_runtime::{
    time::{ClockSource, Error},
    work::{
        ClockAdvanceError, Context, Dimension, FailureClassification, Host,
        Limits, OperationOptions, Refusal, Scope, ScopedProgress, Task,
        TaskEnd, TaskReport,
    },
};
use fipe_value::value::{Reason, Value};
use std::time::Duration;

fn host(origin: u64) -> Host {
    Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(origin, 1_000_000_000).unwrap(),
    )
    .unwrap()
}
fn scope(host: &mut Host) -> Scope {
    let mut limits = Limits::default();
    limits.stops = 1;
    host.scope(limits).unwrap()
}
fn admit(
    scope: &mut Scope,
    host: &mut Host,
    options: OperationOptions,
) -> Task {
    let mut context = Context::default();
    let checked = context.prepare("40 + 2").unwrap();
    scope
        .execute(&mut context, host, &checked, None, options)
        .unwrap()
        .0
}
fn report(scope: &mut Scope, host: &mut Host, task: &Task) -> TaskReport {
    for _ in 0..100 {
        if let ScopedProgress::Done(report) = scope.observe(host, task).unwrap()
        {
            return report;
        }
    }
    panic!("task did not finish")
}
fn clock_fault(report: &TaskReport, error: Error) {
    let TaskEnd::Fault { fault, source } = &report.end else {
        panic!("expected {error:?}, got {:?}", report.end);
    };
    assert_eq!(fault.reason, Reason::Host(format!("{error:?}")));
    assert_eq!(&source[fault.span.start..fault.span.end], "40 + 2");
    assert_eq!(report.publications, 1);
    assert_eq!(report.timing.checkpoint, Some(Err(error)));
}

#[test]
fn standard_tick_control_refuses_without_poisoning_deadlines() {
    for mut host in [
        Host::with_limits(Limits::default()).unwrap(),
        Host::with_clock_source(Limits::default(), ClockSource::standard())
            .unwrap(),
    ] {
        assert_eq!(
            host.advance_clock(0),
            Err(ClockAdvanceError::StandardSource)
        );
        assert!(host.clock_now().is_ok());
        let mut scope = scope(&mut host);
        let mut context = Context::default();
        let checked = context.prepare("40 + 2").unwrap();
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::After(Duration::from_secs(60)),
            )
            .unwrap();
        assert!(matches!(
            report(&mut scope, &mut host, &task).end,
            TaskEnd::Computed {
                value: Value::Int(42),
                ..
            }
        ));
        let at = host.deadline_after(Duration::ZERO).unwrap();
        assert!(host.deadline_reached(&at).unwrap());
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::At(at),
            )
            .unwrap();
        assert!(matches!(
            report(&mut scope, &mut host, &task).end,
            TaskEnd::TimedOut { .. }
        ));
        assert!(scope.status().failures.is_empty());
    }
}

#[test]
fn admission_and_relative_deadline_use_one_reading() {
    let mut host = host(100);
    host.advance_clock(105).unwrap();
    let mut scope = scope(&mut host);
    let task = admit(
        &mut scope,
        &mut host,
        OperationOptions::After(Duration::from_nanos(10)),
    );
    let timing = report(&mut scope, &mut host, &task).timing;
    assert_eq!(timing.admitted.as_ref().unwrap().nanoseconds(), 5);
    assert_eq!(
        timing.admitted.unwrap().nanoseconds() + 10,
        timing.deadline.unwrap().nanoseconds()
    );

    let mut host = Host::with_limits(Limits::default()).unwrap();
    let mut context = Context::default();
    let checked = context.prepare("42").unwrap();
    for _ in 0..3000 {
        let mut scope = self::scope(&mut host);
        let (_, progress) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::After(Duration::ZERO),
            )
            .unwrap();
        let ScopedProgress::Done(result) = progress else {
            panic!("zero deadline is already due")
        };
        assert!(matches!(result.end, TaskEnd::TimedOut { .. }));
        assert_eq!(
            result.timing.admitted.unwrap().nanoseconds(),
            result.timing.deadline.unwrap().nanoseconds()
        );
    }
}

#[test]
fn after_is_admitted_once_and_equality_is_due() {
    let mut host = host(100);
    let mut scope = scope(&mut host);
    let task = admit(
        &mut scope,
        &mut host,
        OperationOptions::After(Duration::from_nanos(10)),
    );
    host.advance_clock(109).unwrap();
    assert!(!matches!(
        scope.observe(&mut host, &task).unwrap(),
        ScopedProgress::Done(_)
    ));
    host.advance_clock(110).unwrap();
    let result = report(&mut scope, &mut host, &task);
    assert!(matches!(result.end, TaskEnd::TimedOut { .. }));
    assert_eq!(result.timing.admitted.unwrap().nanoseconds(), 0);
    assert_eq!(result.timing.deadline.unwrap().nanoseconds(), 10);
    assert_eq!(result.timing.checkpoint.unwrap().unwrap().nanoseconds(), 10);
}

#[test]
fn absolute_deadline_keeps_its_original_domain_and_due() {
    let mut host = host(100);
    let at = host.deadline_after(Duration::from_nanos(10)).unwrap();
    host.advance_clock(105).unwrap();
    let mut scope = scope(&mut host);
    let task = admit(&mut scope, &mut host, OperationOptions::At(at.clone()));
    host.advance_clock(109).unwrap();
    assert!(!host.deadline_reached(&at).unwrap());
    assert!(!matches!(
        scope.observe(&mut host, &task).unwrap(),
        ScopedProgress::Done(_)
    ));
    host.advance_clock(110).unwrap();
    assert!(host.deadline_reached(&at).unwrap());
    assert!(matches!(
        report(&mut scope, &mut host, &task).end,
        TaskEnd::TimedOut { .. }
    ));
}

#[test]
fn foreign_absolute_deadline_refuses_without_accounting_or_dispatch() {
    let mut host = host(0);
    let other = self::host(0);
    let foreign = other.deadline_after(Duration::from_nanos(10)).unwrap();
    assert_eq!(host.deadline_reached(&foreign), Err(Error::Domain));
    let mut context = Context::default();
    let checked = context.prepare("42").unwrap();
    let mut scope = scope(&mut host);
    let before = host.accounting().unwrap();
    let local = scope.accounting();
    assert_eq!(
        scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::At(foreign)
            )
            .err(),
        Some(Refusal::Clock)
    );
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(scope.accounting(), local);
    assert_eq!(scope.status().tasks, 0);
    assert_eq!(host.physical(), 0);
}

#[test]
fn stopped_ticks_do_not_timeout_or_prevent_computation() {
    let mut host = host(100);
    let mut scope = scope(&mut host);
    let task = admit(
        &mut scope,
        &mut host,
        OperationOptions::After(Duration::from_nanos(1)),
    );
    for _ in 0..100 {
        host.advance_clock(100).unwrap();
        assert_eq!(host.clock_now().unwrap().nanoseconds(), 0);
    }
    let result = report(&mut scope, &mut host, &task);
    assert!(matches!(
        result.end,
        TaskEnd::Computed {
            value: Value::Int(42),
            ..
        }
    ));
    assert_eq!(result.timing.checkpoint.unwrap().unwrap().nanoseconds(), 0);
}

#[test]
fn rollback_fault_is_located_stable_and_fails_unfinished_siblings() {
    let mut host = host(100);
    let mut context = Context::default();
    let checked = context.prepare("40 + 2").unwrap();
    let mut scope = scope(&mut host);
    let (task, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::After(Duration::from_nanos(10)),
        )
        .unwrap();
    let (sibling, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    host.advance_clock(105).unwrap();
    assert_eq!(
        host.advance_clock(104),
        Err(ClockAdvanceError::Clock(Error::ClockRollback))
    );
    assert_eq!(host.clock_provider_failed(), Error::ClockRollback);
    let result = report(&mut scope, &mut host, &task);
    clock_fault(&result, Error::ClockRollback);
    assert_eq!(report(&mut scope, &mut host, &task), result);
    assert!(matches!(
        report(&mut scope, &mut host, &sibling).end,
        TaskEnd::Cancelled { .. }
    ));
    assert_eq!(
        scope.status().failures,
        vec![FailureClassification::ExecutionFault { task: result.id }]
    );
}

#[test]
fn overflow_refuses_before_task_reservation_even_when_capacity_is_zero() {
    for (origin, tick, duration) in [
        (0, 0, Duration::MAX),
        (0, u64::MAX, Duration::from_nanos(1)),
        (u64::MAX, u64::MAX, Duration::from_nanos(1)),
    ] {
        let mut host = Host::with_clock_source(
            Limits::default().with(Dimension::Tasks, 0),
            ClockSource::custom(origin, 1_000_000_000).unwrap(),
        )
        .unwrap();
        host.advance_clock(tick).unwrap();
        let mut scope = scope(&mut host);
        let mut context = Context::default();
        let checked = context.prepare("42").unwrap();
        let global = host.accounting().unwrap();
        let local = scope.accounting();
        assert_eq!(
            scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::After(duration)
                )
                .err(),
            Some(Refusal::Clock)
        );
        assert_eq!(host.accounting().unwrap(), global);
        assert_eq!(scope.accounting(), local);
        assert_eq!(global.live(Dimension::Tasks), 0);
        assert_eq!(scope.status().tasks, 0);
        assert_eq!(host.physical(), 0);
        assert_eq!(host.deadline_after(duration).err(), Some(Refusal::Clock));
        assert!(host.clock_now().is_ok());
    }
}

#[test]
fn explicit_cancel_wins_over_unusable_clock() {
    let mut host = host(0);
    host.grant_cancel(true);
    let mut scope = scope(&mut host);
    let task = admit(
        &mut scope,
        &mut host,
        OperationOptions::After(Duration::from_nanos(1)),
    );
    host.advance_clock(1).unwrap();
    host.clock_provider_failed();
    scope.cancel(&mut host).unwrap();
    let result = report(&mut scope, &mut host, &task);
    assert!(matches!(result.end, TaskEnd::Cancelled { .. }));
    assert_eq!(result.timing.checkpoint, Some(Err(Error::Provider)));
    assert!(scope.status().failures.is_empty());
}

#[test]
fn unusable_clock_wins_over_a_due_deadline() {
    let mut host = host(0);
    let mut scope = scope(&mut host);
    let task = admit(
        &mut scope,
        &mut host,
        OperationOptions::After(Duration::from_nanos(1)),
    );
    host.advance_clock(1).unwrap();
    host.clock_provider_failed();
    clock_fault(&report(&mut scope, &mut host, &task), Error::Provider);
}

#[test]
fn retired_and_unavailable_sources_fault_only_time_dependent_tasks() {
    for retired in [false, true] {
        let mut host = host(0);
        let mut scope = scope(&mut host);
        let mut context = Context::default();
        let checked = context.prepare("40 + 2").unwrap();
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::After(Duration::from_nanos(1)),
            )
            .unwrap();
        let error = if retired {
            host.retire_clock();
            Error::Retired
        } else {
            host.set_clock_available(false);
            Error::Unavailable
        };
        clock_fault(&report(&mut scope, &mut host, &task), error);
        drop(scope);
        let mut scope = self::scope(&mut host);
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::None,
            )
            .unwrap();
        let result = report(&mut scope, &mut host, &task);
        assert!(matches!(result.end, TaskEnd::Computed { .. }));
        assert_eq!(result.timing.admitted, Err(error));
        assert_eq!(result.timing.checkpoint, Some(Err(error)));
    }
}

#[test]
fn task_terminal_outcomes_publish_once_and_survive_clock_recovery() {
    for terminal in ["timeout", "cancel", "fault"] {
        let mut host = host(0);
        host.grant_cancel(true);
        let mut scope = scope(&mut host);
        let task = admit(
            &mut scope,
            &mut host,
            OperationOptions::After(Duration::from_nanos(10)),
        );
        match terminal {
            "timeout" => {
                host.advance_clock(10).unwrap();
            }
            "cancel" => {
                scope.cancel(&mut host).unwrap();
            }
            "fault" => host.set_clock_available(false),
            _ => unreachable!(),
        }
        let result = report(&mut scope, &mut host, &task);
        match terminal {
            "timeout" => {
                assert!(matches!(result.end, TaskEnd::TimedOut { .. }));
            }
            "cancel" => {
                assert!(matches!(result.end, TaskEnd::Cancelled { .. }));
            }
            "fault" => clock_fault(&result, Error::Unavailable),
            _ => unreachable!(),
        }
        assert_eq!(result.publications, 1);
        host.set_clock_available(true);
        assert_eq!(report(&mut scope, &mut host, &task), result);
    }
}

#[cfg(feature = "native-io")]
#[path = "engine_clock/native.rs"]
mod native;
