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
mod native {
    use super::*;
    use fipe_host_runtime::work::{Join, Progress, Terminal, WorkOutcome};
    use std::{
        fs::OpenOptions, io::Write, os::unix::net::UnixStream,
        process::Command, time::Instant,
    };

    fn stop_producer(host: &Host, work: &Value, terminal: &Terminal) {
        match terminal {
            Terminal::TimedOut => {
                host.advance_clock(10).unwrap();
            }
            Terminal::Cancelled => {
                host.cancel_handle(work).unwrap().request().unwrap();
            }
            Terminal::ClockFault(_) => {
                host.clock_provider_failed();
            }
            _ => unreachable!(),
        }
    }

    #[test]
    fn file_terminal_outcomes_never_count_as_published_reads() {
        for (tag, terminal) in [
            ("timeout", Terminal::TimedOut),
            ("cancel", Terminal::Cancelled),
            ("fault", Terminal::ClockFault(Error::Provider)),
        ] {
            let dir = std::env::var_os("TMPDIR").expect("disk-backed TMPDIR");
            let dir = std::path::PathBuf::from(dir)
                .join(format!("clock-file-{tag}-{}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let fifo = dir.join("fifo");
            assert!(Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .unwrap()
                .success());
            // Keeping a writer open lets admission proceed with the read blocked.
            let mut writer = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&fifo)
                .unwrap();
            let mut host = host(0);
            host.register_file("f", fifo).unwrap();
            host.grant_start("f", true).unwrap();
            host.grant_observe(true);
            host.grant_cancel(true);
            let mut context = Context::default();
            let checked = context
                .prepare("work.start_read (work.file \"f\")")
                .unwrap();
            let mut scope = scope(&mut host);
            let (owner, _) = scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::After(Duration::from_nanos(10)),
                )
                .unwrap();
            let original = report(&mut scope, &mut host, &owner);
            let TaskEnd::Computed { value: work, .. } = &original.end else {
                panic!("computed Work")
            };
            stop_producer(&host, work, &terminal);
            let mut published = host.drive().published;
            let stopped = host.outcome(work).unwrap();
            assert_eq!(stopped.status.terminal, Some(terminal));
            assert_eq!(stopped.status.publications, 1);
            assert!(stopped.status.physical);
            writer.write_all(b"abc").unwrap();
            drop(writer);
            let start = Instant::now();
            while host.physical() > 0 {
                assert!(start.elapsed() < Duration::from_secs(30));
                published += host.drive().published;
                std::thread::yield_now();
            }
            assert_eq!(published, 0, "abandoned physical read");
            let retired = host.outcome(work).unwrap();
            assert_eq!(retired.outcome, stopped.outcome);
            assert_eq!(retired.status.publications, 1);
            assert!(!retired.status.physical);
            assert_eq!(
                host.accounting().unwrap().live(Dimension::PhysicalJobs),
                0
            );
            assert_eq!(report(&mut scope, &mut host, &owner), original);
            drop(scope);
            drop(context);
            drop(host);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn scope_join_waits_for_file_debt_after_reset() {
        let dir = std::path::PathBuf::from(
            std::env::var_os("TMPDIR").expect("disk-backed TMPDIR"),
        )
        .join(format!("scope-file-debt-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let fifo = dir.join("fifo");
        assert!(Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let mut writer = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&fifo)
            .unwrap();
        let mut host = host(0);
        host.register_file("f", fifo).unwrap();
        host.grant_start("f", true).unwrap();
        let mut context = Context::default();
        let mut scope = scope(&mut host);
        let checked = context
            .prepare("work.start_read (work.file \"f\")")
            .unwrap();
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::None,
            )
            .unwrap();
        assert!(matches!(
            report(&mut scope, &mut host, &task).end,
            TaskEnd::Computed {
                value: Value::Resource(_),
                ..
            }
        ));
        let abandoned = context.reset(&mut host).unwrap();
        let pending = scope.join(&mut host).unwrap();
        writer.write_all(b"abc").unwrap();
        drop(writer);
        let started = Instant::now();
        let done = loop {
            let joined = scope.join(&mut host).unwrap();
            if host.physical() == 0 {
                let Join::Done(status) = joined else {
                    panic!("scope still pending after debt retirement");
                };
                break status;
            }
            assert!(started.elapsed() < Duration::from_secs(30));
            std::thread::yield_now();
        };
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(abandoned.len(), 1);
        assert!(abandoned[0].physical);
        assert!(
            matches!(pending, Join::Pending(status) if status.closed && status.tasks == 0 && status.physical == 1)
        );
        assert_eq!((done.physical, host.physical()), (0, 0));
    }

    #[test]
    fn stream_terminal_outcomes_release_without_publishing_reads() {
        for terminal in [
            Terminal::TimedOut,
            Terminal::Cancelled,
            Terminal::ClockFault(Error::Provider),
        ] {
            let mut host = host(0);
            let (stream, mut peer) = UnixStream::pair().unwrap();
            host.register_stream("a", stream).unwrap();
            host.grant_start("a", true).unwrap();
            host.grant_observe(true);
            host.grant_cancel(true);
            let mut context = Context::default();
            let checked = context
                .prepare("work.start_stream_read (work.stream \"a\")")
                .unwrap();
            let mut scope = scope(&mut host);
            let (owner, _) = scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::After(Duration::from_nanos(10)),
                )
                .unwrap();
            let original = report(&mut scope, &mut host, &owner);
            let TaskEnd::Computed { value: work, .. } = &original.end else {
                panic!("computed Work")
            };
            stop_producer(&host, work, &terminal);
            assert_eq!(host.drive().published, 0);
            let stopped = host.outcome(work).unwrap();
            assert_eq!(stopped.status.terminal, Some(terminal));
            assert_eq!(stopped.status.publications, 1);
            assert_eq!(host.physical(), 0);
            assert_eq!(
                host.accounting().unwrap().live(Dimension::PhysicalJobs),
                0
            );
            peer.write_all(b"abc").unwrap();
            assert_eq!(host.drive().published, 0);
            assert_eq!(host.outcome(work).unwrap().outcome, stopped.outcome);
        }
    }

    #[test]
    fn waiting_owner_keeps_producer_fault_across_both_recovery_orders() {
        let mut outcomes = vec![];
        for recover_before_scope in [false, true] {
            let mut host = host(0);
            let (stream, _peer) = UnixStream::pair().unwrap();
            host.register_stream("a", stream).unwrap();
            host.grant_start("a", true).unwrap();
            host.grant_observe(true);
            let mut context = Context::default();
            let checked = context
                .prepare(
                    "work.wait (work.start_stream_read (work.stream \"a\"))",
                )
                .unwrap();
            let mut scope = scope(&mut host);
            let (owner, _) = scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::After(Duration::from_nanos(10)),
                )
                .unwrap();
            let mut waiting = false;
            for _ in 0..100 {
                if matches!(
                    scope.observe(&mut host, &owner).unwrap(),
                    ScopedProgress::Waiting
                ) {
                    waiting = true;
                    break;
                }
            }
            assert!(waiting, "owner must be waiting on its own producer");
            let checked = context.prepare("40 + 2").unwrap();
            let (sibling, _) = scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::None,
                )
                .unwrap();
            host.set_clock_available(false);
            assert_eq!(host.drive().published, 0);
            assert_eq!(host.physical(), 0);
            if recover_before_scope {
                host.set_clock_available(true);
            }
            let result = report(&mut scope, &mut host, &owner);
            let TaskEnd::Fault { fault, source } = &result.end else {
                panic!("owner must get the producer fault: {:?}", result.end)
            };
            assert_eq!(fault.reason, Reason::Host("Unavailable".into()));
            assert_eq!(
                &source[fault.span.start..fault.span.end],
                "work.start_stream_read (work.stream \"a\")"
            );
            assert_eq!(result.publications, 1);
            assert!(matches!(
                report(&mut scope, &mut host, &sibling).end,
                TaskEnd::Cancelled { .. }
            ));
            assert_eq!(
                scope.status().failures,
                vec![FailureClassification::ExecutionFault { task: result.id }]
            );
            host.set_clock_available(true);
            assert_eq!(report(&mut scope, &mut host, &owner), result);
            assert!(matches!(
                scope.join(&mut host).unwrap(),
                fipe_host_runtime::work::Join::Done(_)
            ));
            outcomes.push(result.end);
        }
        assert_eq!(outcomes[0], outcomes[1]);
    }

    #[test]
    fn producer_clock_fault_preserves_computed_task_and_independent_sibling() {
        let mut host = host(0);
        let (stream, mut peer) = UnixStream::pair().unwrap();
        host.register_stream("a", stream).unwrap();
        host.grant_start("a", true).unwrap();
        host.grant_observe(true);
        let mut context = Context::default();
        let checked = context
            .prepare("work.start_stream_read (work.stream \"a\")")
            .unwrap();
        let mut scope = scope(&mut host);
        let (owner, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::After(Duration::from_nanos(10)),
            )
            .unwrap();
        let original = report(&mut scope, &mut host, &owner);
        let TaskEnd::Computed { value: work, .. } = &original.end else {
            panic!("computed Work")
        };
        let initial = host.status(work).unwrap();
        let checked = context.prepare("42").unwrap();
        let (sibling, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::None,
            )
            .unwrap();
        host.advance_clock(10).unwrap();
        assert_eq!(
            host.advance_clock(9),
            Err(ClockAdvanceError::Clock(Error::ClockRollback))
        );
        assert!(matches!(
            report(&mut scope, &mut host, &sibling).end,
            TaskEnd::Computed {
                value: Value::Int(42),
                ..
            }
        ));
        assert_eq!(report(&mut scope, &mut host, &owner), original);
        let result = host.outcome(work).unwrap();
        let Some(WorkOutcome::Fault { fault, source }) = &result.outcome else {
            panic!("located Work fault")
        };
        assert_eq!(fault.reason, Reason::Host("ClockRollback".into()));
        assert_eq!(fault.span, initial.start.span);
        assert_eq!(fault.namespace, initial.start.namespace);
        assert_eq!(source, &initial.start.source);
        assert_eq!(
            result.status.terminal,
            Some(Terminal::ClockFault(Error::ClockRollback))
        );
        assert_eq!(result.timing.deadline.as_ref().unwrap().nanoseconds(), 10);
        assert_eq!(result.timing.checkpoint, Some(Err(Error::ClockRollback)));
        assert_eq!(result.status.attempts, initial.attempts);
        assert_eq!(result.status.publications, 1);
        assert_eq!(host.physical(), 0);
        assert_eq!(host.accounting().unwrap().live(Dimension::PhysicalJobs), 0);
        assert!(scope.status().failures.is_empty());
        peer.write_all(b"abc").unwrap();
        host.drive();
        assert_eq!(host.outcome(work).unwrap().outcome, result.outcome);
        let checked = context.prepare("work.wait").unwrap();
        let Progress::Done(Err(fault)) = context
            .execute(&mut host, &checked, Some(work.clone()))
            .unwrap()
            .1
        else {
            panic!("legacy waiter fault")
        };
        assert_eq!(fault.reason, Reason::Host("ClockRollback".into()));
    }

    fn waiting_owners(
        count: usize,
    ) -> (Host, Context, Scope, Vec<Task>, Vec<UnixStream>, usize) {
        let mut host = host(0);
        host.grant_observe(true);
        host.grant_cancel(true);
        let mut peers = vec![];
        for name in ["a", "b", "c"].into_iter().take(count) {
            let (stream, peer) = UnixStream::pair().unwrap();
            host.register_stream(name, stream).unwrap();
            host.grant_start(name, true).unwrap();
            peers.push(peer);
        }
        let mut context = Context::default();
        let mut scope = scope(&mut host);
        let mut tasks = vec![];
        let mut cursor = 0;
        for name in ["a", "b", "c"].into_iter().take(count) {
            let checked = context.prepare(&format!("work.wait (work.start_stream_read (work.stream \"{name}\"))")).unwrap();
            let (owner, _) = scope
                .execute(
                    &mut context,
                    &mut host,
                    &checked,
                    None,
                    OperationOptions::After(Duration::from_nanos(10)),
                )
                .unwrap();
            tasks.push(owner);
            let mut waiting = false;
            for _ in 0..100 {
                let progress =
                    scope.observe(&mut host, tasks.last().unwrap()).unwrap();
                cursor = (cursor + 1) % tasks.len();
                if matches!(progress, ScopedProgress::Waiting) {
                    waiting = true;
                    break;
                }
            }
            assert!(waiting);
        }
        (host, context, scope, tasks, peers, cursor)
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn owners_fail_once(count: usize, live_sibling: bool) {
        for first in 0..count {
            for recover in [false, true] {
                let (
                    mut host,
                    mut context,
                    mut scope,
                    tasks,
                    _peers,
                    mut cursor,
                ) = waiting_owners(count);
                let sibling = live_sibling.then(|| {
                    let checked = context.prepare("40 + 2").unwrap();
                    scope
                        .execute(
                            &mut context,
                            &mut host,
                            &checked,
                            None,
                            OperationOptions::None,
                        )
                        .unwrap()
                        .0
                });
                // Rotate only while all owners are blocked, choosing the next first task.
                while cursor != first {
                    scope.drive(&mut host).unwrap();
                    cursor = (cursor + 1) % (count + usize::from(live_sibling));
                }
                host.set_clock_available(false);
                host.drive();
                if recover {
                    host.set_clock_available(true);
                }
                scope.drive(&mut host).unwrap();
                let mut fault_id = None;
                for (i, task) in tasks.iter().enumerate() {
                    let result = report(&mut scope, &mut host, task);
                    assert_eq!(result.publications, 1);
                    if i == first {
                        let TaskEnd::Fault { fault, source } = &result.end
                        else {
                            panic!("first owner must fault")
                        };
                        assert_eq!(
                            fault.reason,
                            Reason::Host("Unavailable".into())
                        );
                        let name = ["a", "b", "c"][i];
                        assert_eq!(&source[fault.span.start..fault.span.end], format!("work.start_stream_read (work.stream \"{name}\")"));
                        fault_id = Some(result.id);
                    } else {
                        assert!(matches!(
                            result.end,
                            TaskEnd::Cancelled { .. }
                        ));
                    }
                }
                if let Some(sibling) = sibling {
                    assert!(matches!(
                        report(&mut scope, &mut host, &sibling).end,
                        TaskEnd::Cancelled { .. }
                    ));
                }
                assert_eq!(
                    scope.status().failures,
                    vec![FailureClassification::ExecutionFault {
                        task: fault_id.unwrap()
                    }]
                );
                host.set_clock_available(true);
                scope.drive(&mut host).unwrap();
                assert_eq!(
                    scope.status().failures,
                    vec![FailureClassification::ExecutionFault {
                        task: fault_id.unwrap()
                    }]
                );
            }
        }
    }

    #[test]
    fn two_owners_with_faulted_producers_publish_one_failure() {
        owners_fail_once(2, false);
    }

    #[test]
    fn three_owners_with_faulted_producers_publish_one_failure() {
        owners_fail_once(3, false);
    }

    #[test]
    fn two_faulted_owners_cancel_their_live_sibling() {
        owners_fail_once(2, true);
    }

    #[test]
    fn queued_owner_cancel_wins_before_or_after_producer_fault() {
        for cancel_first in [false, true] {
            let (mut host, _context, mut scope, tasks, _peers, _) =
                waiting_owners(1);
            if cancel_first {
                scope.cancel(&mut host).unwrap();
            }
            host.set_clock_available(false);
            host.drive();
            if !cancel_first {
                scope.cancel(&mut host).unwrap();
            }
            host.set_clock_available(true);
            let result = report(&mut scope, &mut host, &tasks[0]);
            assert!(matches!(result.end, TaskEnd::Cancelled { .. }));
            assert_eq!(result.publications, 1);
            assert!(scope.status().failures.is_empty());
            assert_eq!(report(&mut scope, &mut host, &tasks[0]), result);
            assert!(scope.status().failures.is_empty());
        }
    }

    #[test]
    fn work_clock_fault_status_keeps_the_original_reason() {
        use fipe_host_runtime::work::Cause;
        for error in [
            Error::Unavailable,
            Error::Provider,
            Error::Retired,
            Error::ClockRollback,
        ] {
            let mut host = host(0);
            let (stream, _peer) = UnixStream::pair().unwrap();
            host.register_stream("a", stream).unwrap();
            host.grant_start("a", true).unwrap();
            host.grant_observe(true);
            host.grant_cancel(true);
            let mut context = Context::default();
            let checked = context
                .prepare("work.start_stream_read (work.stream \"a\")")
                .unwrap();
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
            let original = report(&mut scope, &mut host, &task);
            let TaskEnd::Computed { value: work, .. } = &original.end else {
                panic!("computed Work")
            };
            let cancel = host.cancel_handle(work).unwrap();
            match error {
                Error::Unavailable => host.set_clock_available(false),
                Error::Provider => {
                    host.clock_provider_failed();
                }
                Error::Retired => {
                    host.retire_clock();
                }
                Error::ClockRollback => {
                    host.advance_clock(1).unwrap();
                    assert!(host.advance_clock(0).is_err());
                }
                _ => unreachable!(),
            }
            host.drive();
            let outcome = host.outcome(work).unwrap();
            let Some(WorkOutcome::Fault { fault, .. }) = &outcome.outcome
            else {
                panic!("producer fault")
            };
            assert_eq!(fault.reason, Reason::Host(format!("{error:?}")));
            assert_eq!(
                outcome.status.terminal,
                Some(Terminal::ClockFault(error))
            );
            let status = cancel.status();
            assert_eq!(status.requested, Some(Cause::ClockFault(error)));
            assert!(status.acknowledged);
            assert!(!status.physical);
            let request = cancel.request().unwrap();
            assert_eq!(request.status(), status);
            host.set_clock_available(true);
            host.drive();
            assert_eq!(host.outcome(work).unwrap().outcome, outcome.outcome);
            assert_eq!(report(&mut scope, &mut host, &task), original);
            assert!(scope.status().failures.is_empty());
        }
    }

    #[test]
    fn work_cancel_wins_over_clock_failure_and_due() {
        let mut host = host(0);
        let (stream, _peer) = UnixStream::pair().unwrap();
        host.register_stream("a", stream).unwrap();
        host.grant_start("a", true).unwrap();
        host.grant_observe(true);
        host.grant_cancel(true);
        let mut context = Context::default();
        let checked = context
            .prepare("work.start_stream_read (work.stream \"a\")")
            .unwrap();
        let mut scope = scope(&mut host);
        let (owner, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::After(Duration::from_nanos(10)),
            )
            .unwrap();
        let original = report(&mut scope, &mut host, &owner);
        let TaskEnd::Computed { value: work, .. } = &original.end else {
            panic!("Work")
        };
        let cancel = host.cancel_handle(work).unwrap();
        cancel.request().unwrap();
        host.advance_clock(10).unwrap();
        host.clock_provider_failed();
        host.drive();
        let result = host.outcome(work).unwrap();
        assert_eq!(result.outcome, Some(WorkOutcome::Cancelled));
        assert_eq!(result.timing.checkpoint, Some(Err(Error::Provider)));
        assert!(cancel.status().acknowledged);
        assert_eq!(result.status.publications, 1);
        assert_eq!(report(&mut scope, &mut host, &owner), original);
    }
}
