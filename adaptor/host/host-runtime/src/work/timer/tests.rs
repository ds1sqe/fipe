use super::*;
use crate::work::{Execution, Observer};
use crate::{
    time::{ClockSource, Gate},
    work::{
        ClockAdvanceError, Context, Join, Limits, OperationOptions, Progress,
        ScopedProgress, Selection, TaskEnd, TimeGroups,
    },
};
use fipe_base::token;
use fipe_library::library;
use fipe_value::value::{Reason, Value};
use std::{
    sync::mpsc::{channel, Receiver, Sender},
    time::Instant,
};

mod stops;

const WATCHDOG: Duration = Duration::from_secs(5);
const STEP: Duration = Duration::from_millis(10);
const TIMER: TimeGroups = TimeGroups {
    monotonic: false,
    wall: false,
    timer: true,
};
const SLEEP: &str = "time.sleep (time.Duration 25000000)";
const LONG: &str = "time.sleep (time.Duration 3600000000000)";

fn context() -> Context {
    Context::new(
        &Selection {
            time: Some(TIMER),
            ..Selection::default()
        },
        library::time::SOURCES,
        "use std.time\nuse time_types",
    )
    .unwrap()
}

fn host() -> Host {
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(100, 1000).unwrap(),
    )
    .unwrap();
    host.advance_clock(110).unwrap();
    host.grant_time(TIMER);
    host.grant_cancel(true);
    host
}

fn gate() -> (Gate, Receiver<()>, Sender<()>) {
    let (arrived, at_gate) = channel();
    let (resume, release) = channel();
    (Gate { arrived, release }, at_gate, resume)
}

fn pending(
    context: &mut Context,
    host: &mut Host,
    checked: &super::super::Checked,
) -> (Execution, Observer) {
    let (execution, progress) = context.execute(host, checked, None).unwrap();
    let Progress::Pending(observer) = progress else {
        panic!("expected a pending timer");
    };
    (execution, observer)
}

fn drive_until(host: &mut Host, mut done: impl FnMut(&Host) -> bool) {
    let watchdog = Instant::now() + WATCHDOG;
    loop {
        host.drive();
        if done(host) {
            return;
        }
        assert!(Instant::now() < watchdog, "host drive watchdog");
        if host.state.borrow().any_timer(TimerJob::can_wake) {
            host.wait_for_event(Some(STEP));
        } else {
            thread::sleep(STEP);
        }
    }
}

fn drain(host: &mut Host) {
    drive_until(host, |host| host.physical() == 0);
}

fn counters(host: &Host) -> (usize, usize, usize, usize) {
    host.state.borrow().clock.native.probes(|probe| {
        (
            probe.waits,
            probe.notifications,
            probe.spawned,
            probe.joined,
        )
    })
}

#[test]
fn timer_race_connected_custom_wait() {
    let mut host = host();
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    drive_until(&mut host, |host| counters(host).0 == 1);
    let parked = counters(&host);
    thread::sleep(STEP * 2);
    assert_eq!(counters(&host), parked);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Pending(_))
    ));
    let clock = host.state.borrow().clock.native.clone();
    clock.spurious_wake();
    drive_until(&mut host, |host| counters(host).0 == 2);
    host.advance_clock(134).unwrap();
    drive_until(&mut host, |host| counters(host).0 == 3);
    let early = counters(&host);
    assert_eq!(early.1, parked.1 + 1);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Pending(_))
    ));
    assert_eq!(host.state.borrow().park_timeout(None), None);
    thread::sleep(STEP * 2);
    assert_eq!(counters(&host), early);
    host.advance_clock(135).unwrap();
    drain(&mut host);
    assert_eq!(counters(&host), (3, early.1 + 1, 1, 1));
    assert_eq!(
        host.retirement().status()[0].terminal,
        Some(Terminal::Timer(Ok(())))
    );
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(_)))
    ));
    assert!(host.retirement().status().is_empty());
}

#[test]
fn timer_race_completion_before_exit_keeps_publication_and_occupancy_pending() {
    let mut host = host();
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    let (hook, reached, resume) = gate();
    host.state
        .borrow()
        .clock
        .native
        .probes(|probe| probe.after_signal = Some(hook));
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    host.advance_clock(135).unwrap();
    reached.recv_timeout(WATCHDOG).unwrap();
    let report = host.drive();
    assert_eq!(
        (report.pending, report.retired, report.published),
        (1, 0, 0)
    );
    assert_eq!(host.accounting().unwrap().used(Dimension::PhysicalJobs), 1);
    assert_eq!(
        host.state.borrow().park_timeout(None),
        Some(Duration::from_millis(1))
    );
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Pending(_))
    ));
    host.wait_for_event(None); // consume the durable completion wake
    let before = Instant::now();
    host.wait_for_event(Some(WATCHDOG));
    assert!(before.elapsed() >= Duration::from_millis(1));
    assert_eq!(counters(&host).3, 0);
    let sibling = context.prepare("42").unwrap();
    assert!(matches!(
        context.execute(&mut host, &sibling, None).unwrap().1,
        Progress::Done(Ok(Value::Int(42)))
    ));
    resume.send(()).unwrap();
    drain(&mut host);
    assert_eq!(counters(&host).3, 1);
    assert_eq!(host.accounting().unwrap().used(Dimension::PhysicalJobs), 0);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(_)))
    ));
}

#[test]
fn timer_race_cancel_between_check_and_park_is_durable() {
    let mut host = host();
    let mut context = context();
    let checked = context.prepare(LONG).unwrap();
    let (hook, reached, resume) = gate();
    let clock = host.state.borrow().clock.native.clone();
    let (exit, exited, release_exit) = gate();
    release_exit.send(()).unwrap();
    clock.probes(|probe| {
        probe.before_park = Some(hook);
        probe.after_signal = Some(exit);
    });
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    let cancel = execution.timer_cancel(&host, &observer).unwrap();
    reached.recv_timeout(WATCHDOG).unwrap();
    let (stop, stopping) = channel();
    clock.transition_probe(stop);
    let release = thread::spawn(move || {
        stopping.recv_timeout(WATCHDOG).unwrap();
        resume.send(()).unwrap();
    });
    let request = cancel.request().unwrap();
    release.join().unwrap();
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Err(_)))
    ));
    assert!(request.status().acknowledged);
    exited
        .recv_timeout(WATCHDOG)
        // Wake a stranded worker so teardown can join it on failure.
        .inspect_err(|_| clock.spurious_wake())
        .expect("cancel must wake the parked timer worker");
    drain(&mut host);
    assert!(!request.status().physical);
    assert_eq!(counters(&host).3, 1);
    assert_eq!(host.clock_now().unwrap().nanoseconds(), 10_000_000);
}

fn make_bad(host: &Host, reason: Error) {
    match reason {
        Error::ClockRollback => assert_eq!(
            host.advance_clock(134),
            Err(ClockAdvanceError::Clock(reason))
        ),
        Error::Provider => assert_eq!(host.clock_provider_failed(), reason),
        Error::Retired => host.retire_clock(),
        Error::Unavailable => host.set_clock_available(false),
        _ => unreachable!("test clock failure"),
    }
}

#[test]
fn timer_race_checkpoint_pairs_follow_cancel_clock_deadline_wake_order() {
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    for reason in [
        Error::ClockRollback,
        Error::Provider,
        Error::Retired,
        Error::Unavailable,
    ] {
        for (cancel, bad, deadline) in [
            (true, true, false),
            (true, false, true),
            (true, false, false),
            (false, true, true),
            (false, true, false),
            (false, false, true),
            (false, false, false),
        ] {
            let mut host = host();
            let mut scope = host.scope(Limits::default()).unwrap();
            let (hook, reached, resume) = gate();
            host.state
                .borrow()
                .clock
                .native
                .probes(|probe| probe.after_signal = Some(hook));
            let options = if deadline {
                OperationOptions::After(Duration::from_millis(25))
            } else {
                OperationOptions::None
            };
            let (task, _) = scope
                .execute(&mut context, &mut host, &checked, None, options)
                .unwrap();
            let watchdog = Instant::now() + WATCHDOG;
            while host.physical() == 0 {
                assert!(Instant::now() < watchdog, "scope admission watchdog");
                scope.drive(&mut host).unwrap();
            }
            host.advance_clock(135).unwrap();
            reached.recv_timeout(WATCHDOG).unwrap();
            if bad {
                make_bad(&host, reason);
            }
            if cancel {
                scope.cancel(&mut host).unwrap();
            }
            let _ = scope.observe(&mut host, &task).unwrap();
            assert_eq!(host.physical(), 1);
            resume.send(()).unwrap();
            let report = loop {
                assert!(Instant::now() < watchdog, "scope retirement watchdog");
                match scope.observe(&mut host, &task).unwrap() {
                    ScopedProgress::Done(report) => break report,
                    _ => scope.wait_for_event(&host, Some(STEP)).unwrap(),
                }
            };
            match report.end {
                TaskEnd::Cancelled { .. } => assert!(cancel),
                TaskEnd::Fault { fault, .. } => {
                    assert!(!cancel && bad && deadline);
                    assert_eq!(
                        fault.reason,
                        Reason::Host(format!("{reason:?}"))
                    );
                }
                TaskEnd::TimedOut { .. } => {
                    assert!(!cancel && !bad && deadline);
                }
                TaskEnd::Computed {
                    value: Value::Record(record),
                    ..
                } => {
                    assert!(!cancel && !deadline);
                    assert_eq!(record.constructor, usize::from(bad));
                }
                ended @ TaskEnd::Computed { .. } => {
                    panic!("unexpected outcome: {ended:?}")
                }
            }
            assert_eq!(report.publications, 1);
            drain(&mut host);
            assert_eq!(counters(&host).3, 1);
            assert!(matches!(scope.join(&mut host), Ok(Join::Done(_))));
        }
    }
}

#[test]
fn timer_race_reset_freezes_reply_and_retires_full_occupancy_once() {
    let mut context = context();
    let mut host = host();
    let long = context.prepare(LONG).unwrap();
    let short = context.prepare(SLEEP).unwrap();
    let mut timers = (0..3)
        .map(|_| pending(&mut context, &mut host, &long))
        .collect::<Vec<_>>();
    let (hook, reached, resume) = gate();
    host.state
        .borrow()
        .clock
        .native
        .probes(|probe| probe.after_signal = Some(hook));
    timers.push(pending(&mut context, &mut host, &short));
    assert_eq!(host.physical(), 4);
    assert!(matches!(
        context.execute(&mut host, &long, None).unwrap().1,
        Progress::Done(Err(_))
    ));
    host.advance_clock(135).unwrap();
    reached.recv_timeout(WATCHDOG).unwrap();
    let abandoned = context.reset(&mut host).unwrap();
    assert_eq!(abandoned.len(), 4);
    assert!(abandoned.iter().all(|s| s.physical
        && s.deliveries == 0
        && s.terminal == Some(Terminal::Abandoned)));
    assert_eq!(host.retirement().pending().len(), 4);
    for (execution, observer) in &mut timers {
        assert_eq!(
            execution.observe(&mut host, observer).err(),
            Some(Refusal::Association)
        );
    }
    resume.send(()).unwrap();
    drain(&mut host);
    assert_eq!(counters(&host).3, 4);
    assert_eq!(host.drive().retired, 0);
    assert_eq!(host.clock_now().unwrap().nanoseconds(), 35_000_000);
    let next = context.prepare(SLEEP).unwrap();
    let (mut execution, observer) = pending(&mut context, &mut host, &next);
    assert_eq!(
        execution.observe(&mut host, &timers[0].1).err(),
        Some(Refusal::Association)
    );
    host.advance_clock(160).unwrap();
    drain(&mut host);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(_)))
    ));
}

#[test]
fn timer_race_wrong_source_run_and_duplicate_observers_leave_jobs_intact() {
    let mut context = context();
    let mut host = host();
    let one = context.prepare(SLEEP).unwrap();
    let two = context.prepare(&format!("{{ a = 1\n {SLEEP} }}")).unwrap();
    let (mut first, ticket) = pending(&mut context, &mut host, &one);
    let (mut second, other) = pending(&mut context, &mut host, &two);
    assert_eq!(
        first.observe(&mut host, &other).err(),
        Some(Refusal::Association)
    );
    assert_eq!(
        second.observe(&mut host, &ticket).err(),
        Some(Refusal::Association)
    );
    host.advance_clock(135).unwrap();
    drain(&mut host);
    assert!(matches!(
        first.observe(&mut host, &ticket),
        Ok(Progress::Done(Ok(_)))
    ));
    assert_eq!(
        first.observe(&mut host, &ticket).err(),
        Some(Refusal::Association)
    );
    let Progress::Pending(next) =
        first.run(&context, &mut host, &one, None).unwrap()
    else {
        panic!("next run");
    };
    assert_eq!(
        first.observe(&mut host, &ticket).err(),
        Some(Refusal::Association)
    );
    // Removing the first entry shifts the second one. Its opaque identity still resolves.
    assert!(matches!(
        second.observe(&mut host, &other),
        Ok(Progress::Done(Ok(_)))
    ));
    host.advance_clock(160).unwrap();
    drain(&mut host);
    assert!(matches!(
        first.observe(&mut host, &next),
        Ok(Progress::Done(Ok(_)))
    ));
}

#[test]
fn timer_zero_denied_unavailable_and_overflow_spawn_nothing() {
    let mut context = context();
    let mut host = host();
    let zero = context.prepare("time.sleep (time.Duration 0)").unwrap();
    let overflow = context.prepare("time.sleep (time.Duration 18446744073709551615) | { Err e => if e == time_types.Overflow { 1 } else { 0 }, Ok _ => 0 }").unwrap();
    assert!(
        matches!(context.execute(&mut host, &zero, None).unwrap().1, Progress::Done(Ok(Value::Record(record))) if record.fields == [Value::Unit])
    );
    assert!(matches!(
        context.execute(&mut host, &overflow, None).unwrap().1,
        Progress::Done(Ok(Value::Int(1)))
    ));
    let denied = context.prepare("time.sleep (time.Duration 0) | { Err e => if e == time_types.Denied { 1 } else { 0 }, Ok _ => 0 }").unwrap();
    let unavailable = context.prepare("time.sleep (time.Duration 0) | { Err e => if e == time_types.Unavailable { 1 } else { 0 }, Ok _ => 0 }").unwrap();
    host.set_timer_available(false);
    host.grant_time(TimeGroups::default());
    assert!(matches!(
        context.execute(&mut host, &denied, None).unwrap().1,
        Progress::Done(Ok(Value::Int(1)))
    ));
    host.grant_time(TIMER);
    assert!(matches!(
        context.execute(&mut host, &unavailable, None).unwrap().1,
        Progress::Done(Ok(Value::Int(1)))
    ));
    assert_eq!(counters(&host).2, 0);
    assert_eq!(host.physical(), 0);
}

#[test]
fn timer_standard_waits_for_its_own_clock_and_joins() {
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.grant_time(TIMER);
    let admitted = host.clock_now().unwrap().nanoseconds();
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    drain(&mut host);
    assert!(host.clock_now().unwrap().nanoseconds() >= admitted + 25_000_000);
    assert_eq!(counters(&host).3, 1);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(_)))
    ));
}

#[test]
fn timer_race_unscoped_cancel_after_signal_wins_before_publication() {
    let mut context = context();
    let mut host = host();
    let checked = context.prepare(SLEEP).unwrap();
    let (hook, reached, resume) = gate();
    host.state
        .borrow()
        .clock
        .native
        .probes(|probe| probe.after_signal = Some(hook));
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    host.advance_clock(135).unwrap();
    reached.recv_timeout(WATCHDOG).unwrap();
    let cancel = execution.timer_cancel(&host, &observer).unwrap();
    cancel.request().unwrap();
    resume.send(()).unwrap();
    let watchdog = Instant::now() + WATCHDOG;
    while !matches!(&host.state.borrow().operations.works[0].job, Some(Job::Timer(job)) if job.is_finished())
    {
        assert!(Instant::now() < watchdog, "timer exit watchdog");
        host.wait_for_event(Some(STEP));
    }
    drain(&mut host);
    assert_eq!(
        host.retirement().status()[0].terminal,
        Some(Terminal::Cancelled)
    );
    assert!(
        matches!(execution.observe(&mut host, &observer), Ok(Progress::Done(Err(fault))) if fault.reason == Reason::Host("Cancelled".into()))
    );
}

#[test]
fn timer_service_loss_survives_recovery_without_poisoning_monotonic() {
    let mut context = context();
    let checked = context.prepare("time.sleep (time.Duration 25000000) | { Err e => if e == time_types.Unavailable { 1 } else { 0 }, Ok _ => 0 }").unwrap();
    let mut host = host();
    let (mut execution, ticket) = pending(&mut context, &mut host, &checked);
    host.set_timer_available(false);
    host.set_timer_available(true);
    drain(&mut host);
    assert!(matches!(
        execution.observe(&mut host, &ticket),
        Ok(Progress::Done(Ok(Value::Int(1))))
    ));
    assert_eq!(host.clock_now().unwrap().nanoseconds(), 10_000_000);
    let (mut execution, ticket) = pending(&mut context, &mut host, &checked);
    host.advance_clock(135).unwrap();
    drain(&mut host);
    assert!(matches!(
        execution.observe(&mut host, &ticket),
        Ok(Progress::Done(Ok(Value::Int(0))))
    ));
}

#[test]
fn timer_scope_join_stays_pending_with_cancelled_worker_and_releases_local_charge(
) {
    let mut host = host();
    let mut context = context();
    let checked = context.prepare(LONG).unwrap();
    let mut scope = host
        .scope(Limits::default().with(Dimension::PhysicalJobs, 1))
        .unwrap();
    let (hook, reached, resume) = gate();
    host.state
        .borrow()
        .clock
        .native
        .probes(|probe| probe.after_signal = Some(hook));
    let (first, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    let watchdog = Instant::now() + WATCHDOG;
    while host.physical() == 0 {
        assert!(Instant::now() < watchdog, "first timer admission watchdog");
        scope.drive(&mut host).unwrap();
    }
    let (second, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::None,
        )
        .unwrap();
    loop {
        assert!(Instant::now() < watchdog, "local limit watchdog");
        if let ScopedProgress::Done(report) =
            scope.observe(&mut host, &second).unwrap()
        {
            assert!(
                matches!(report.end, TaskEnd::Fault { fault, .. } if fault.reason == Reason::Host("Budget(PhysicalJobs)".into()))
            );
            break;
        }
    }
    reached.recv_timeout(WATCHDOG).unwrap();
    assert!(
        matches!(scope.observe(&mut host, &first), Ok(ScopedProgress::Done(report)) if matches!(report.end, TaskEnd::Cancelled { .. }))
    );
    assert!(
        matches!(scope.join(&mut host), Ok(Join::Pending(status)) if status.physical == 1)
    );
    assert_eq!(scope.accounting().used(Dimension::PhysicalJobs), 1);
    resume.send(()).unwrap();
    drain(&mut host);
    assert!(
        matches!(scope.join(&mut host), Ok(Join::Done(status)) if status.physical == 0)
    );
    assert_eq!(scope.accounting().used(Dimension::PhysicalJobs), 0);
}

#[cfg(feature = "native-io")]
#[test]
fn timer_and_reads_share_capacity_and_read_observer_survives_slot_removal() {
    use super::super::Withheld;
    use std::{io::Write, os::unix::net::UnixStream};

    let mut context = Context::new(
        &Selection {
            time: Some(TIMER),
            work: Some(Withheld(&[])),
            ..Selection::default()
        },
        library::time::SOURCES,
        "use std.time\nuse app.work",
    )
    .unwrap();
    let mut host = host();
    let (stream, mut writer) = UnixStream::pair().unwrap();
    host.register_stream("s", stream).unwrap();
    host.grant_start("s", true).unwrap();
    host.grant_observe(true);
    let sleep = context.prepare(SLEEP).unwrap();
    let (mut first, ticket) = pending(&mut context, &mut host, &sleep);
    let read = context
        .prepare("work.wait (work.start_stream_read (work.stream \"s\"))")
        .unwrap();
    let (mut readable, read_ticket) = pending(&mut context, &mut host, &read);
    let jobs = (0..2)
        .map(|_| pending(&mut context, &mut host, &sleep))
        .collect::<Vec<_>>();
    assert_eq!(host.physical(), 4);
    assert!(
        matches!(context.execute(&mut host, &sleep, None).unwrap().1, Progress::Done(Err(fault)) if fault.reason == Reason::Host("Limit".into()))
    );
    host.advance_clock(135).unwrap();
    drive_until(&mut host, |host| host.physical() == 1);
    assert!(matches!(
        first.observe(&mut host, &ticket),
        Ok(Progress::Done(Ok(_)))
    ));
    writer.write_all(b"abc").unwrap();
    drain(&mut host);
    let Progress::Done(value) =
        readable.observe(&mut host, &read_ticket).unwrap()
    else {
        panic!("read reply after slot removal");
    };
    assert_eq!(value.unwrap(), Value::text("abc"));
    drop(jobs);
}

#[test]
fn timer_race_worker_panic_signals_and_retires_as_provider_error() {
    let mut context = context();
    let checked = context.prepare(
        "time.sleep (time.Duration 25000000) | { Err e => if e == time_types.Provider { 1 } else { 0 }, Ok _ => 0 }",
    ).unwrap();
    let mut host = host();
    let (hook, reached, resume) = gate();
    // Disconnecting the pre-park gate panics while the native mutex is held,
    // before the normal return. The exit guard recovers poison and signals.
    drop(resume);
    host.state
        .borrow()
        .clock
        .native
        .probes(|probe| probe.before_park = Some(hook));
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    reached.recv_timeout(WATCHDOG).unwrap();
    drain(&mut host);
    assert_eq!(counters(&host).3, 1);
    assert_eq!(host.clock_now(), Err(Error::Provider));
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(Value::Int(1))))
    ));
}

#[test]
fn timer_grant_revocation_and_wrapper_drop_preserve_retirement() {
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    let mut host = host();
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    let cancel = execution.timer_cancel(&host, &observer).unwrap();
    host.grant_time(TimeGroups::default());
    host.advance_clock(135).unwrap();
    drain(&mut host);
    let request = cancel.request().unwrap();
    assert_eq!(request.status().requested, None);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(_)))
    ));

    host.grant_time(TIMER);
    let (execution, _) = pending(&mut context, &mut host, &checked);
    drop(execution);
    drain(&mut host);
    assert!(host.retirement().status().is_empty());

    let (execution, _) = pending(&mut context, &mut host, &checked);
    let retirement = host.retirement();
    drop(host);
    assert_eq!(retirement.pending().len(), 1);
    let deadline = Instant::now() + WATCHDOG;
    let mut retired = 0;
    while retirement.physical() > 0 {
        assert!(Instant::now() < deadline, "timer shutdown watchdog");
        retired += retirement.drive().retired;
        if retirement.physical() > 0 {
            retirement.wait_for_event(Some(STEP));
        }
    }
    assert_eq!(retired, 1);
    assert_eq!(
        retirement
            .accounting()
            .unwrap()
            .used(Dimension::PhysicalJobs),
        0
    );
    drop(execution);
}

#[test]
fn timer_race_owner_thread_wait_returns_while_custom_time_is_stopped() {
    let (finished, result) = channel();
    let driver = thread::spawn(move || {
        let mut context = context();
        let mut host = host();
        let checked = context.prepare(SLEEP).unwrap();
        let (mut execution, observer) =
            pending(&mut context, &mut host, &checked);
        drive_until(&mut host, |host| counters(host).0 == 1);
        // Consume the wake from setup so it cannot mask an incorrect park.
        host.state.borrow().clock.native.park(Some(Duration::ZERO));
        let timeout = Duration::from_secs(2);
        let idle = Instant::now();
        host.wait_for_event(Some(timeout));
        assert!(idle.elapsed() < timeout, "owner parked on a stopped clock");
        assert_eq!(host.drive().pending, 1);
        assert!(matches!(
            execution.observe(&mut host, &observer),
            Ok(Progress::Pending(_))
        ));
        finished.send(()).unwrap();
        host.advance_clock(135).unwrap();
        drain(&mut host);
        assert_eq!(counters(&host).3, 1);
        assert!(matches!(
            execution.observe(&mut host, &observer),
            Ok(Progress::Done(Ok(_)))
        ));
    });
    result
        .recv_timeout(WATCHDOG * 2)
        .expect("driver must return while only its owner can advance");
    driver.join().unwrap();
}

#[test]
fn timer_race_tick_between_check_and_park_is_durable() {
    let mut host = host();
    let mut context = context();
    let checked = context.prepare(SLEEP).unwrap();
    let (hook, reached, resume) = gate();
    let clock = host.state.borrow().clock.native.clone();
    clock.probes(|probe| probe.before_park = Some(hook));
    let (mut execution, observer) = pending(&mut context, &mut host, &checked);
    reached.recv_timeout(WATCHDOG).unwrap();
    let (advance, advancing) = channel();
    clock.transition_probe(advance);
    let release = thread::spawn(move || {
        advancing.recv_timeout(WATCHDOG).unwrap();
        resume.send(()).unwrap();
    });
    host.advance_clock(135).unwrap();
    release.join().unwrap();
    drain(&mut host);
    assert_eq!(counters(&host).3, 1);
    assert!(matches!(
        execution.observe(&mut host, &observer),
        Ok(Progress::Done(Ok(_)))
    ));
}

fn site() -> Site {
    Site {
        source: Rc::from(""),
        namespace: 0,
        span: token::Span::default(),
    }
}

#[test]
fn timer_external_sleep_publishes_once_and_drop_stops_and_joins_it() {
    let mut host = host();
    let sleep = host.start_sleep(25_000_000, site()).unwrap();
    assert_eq!(host.physical(), 1);
    assert_eq!(host.accounting().unwrap().used(Dimension::PhysicalJobs), 1);
    assert_eq!(sleep.outcome(), None);
    host.advance_clock(135).unwrap();
    drain(&mut host);
    assert_eq!(host.accounting().unwrap().used(Dimension::PhysicalJobs), 0);
    assert_eq!(sleep.outcome(), Some(Ok(())));
    assert!(host.retirement().status().is_empty());
    assert_eq!(sleep.outcome(), None);
    drop(sleep);

    // Dropped before its due: a stop, the worker retained, one join.
    let sleep = host.start_sleep(25_000_000, site()).unwrap();
    let control = host.state.borrow().operations.works[0].control.clone();
    drop(sleep);
    assert_eq!(control.borrow().status.requested, Some(Cause::ScopeExit));
    assert_eq!(host.physical(), 1);
    assert_eq!(host.accounting().unwrap().used(Dimension::PhysicalJobs), 1);
    drain(&mut host);
    assert_eq!(counters(&host).3, 2);
    assert_eq!(host.accounting().unwrap().used(Dimension::PhysicalJobs), 0);
    assert!(host.retirement().status().is_empty());
}

#[test]
fn timer_external_sleep_refusals_spawn_nothing() {
    let mut host = host();
    host.grant_time(TimeGroups::default());
    assert_eq!(
        host.start_sleep(1, site()).err(),
        Some(Failure::Error(Error::Denied))
    );
    host.grant_time(TIMER);
    assert_eq!(
        host.start_sleep(u64::MAX, site()).err(),
        Some(Failure::Error(Error::Overflow))
    );
    assert_eq!(counters(&host).2, 0);
    // Out of operation slots, the timer service is unavailable.
    let sleeps: Vec<_> = (0..super::super::operations::LIMIT)
        .map(|_| host.start_sleep(1_000_000, site()).unwrap())
        .collect();
    assert_eq!(
        host.start_sleep(1_000_000, site()).err(),
        Some(Failure::Error(Error::Unavailable))
    );
    assert_eq!(counters(&host).2, sleeps.len());
    drop(sleeps);
    drain(&mut host);
}

#[test]
fn timer_park_timeout_includes_an_external_timer_due() {
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.grant_time(TIMER);
    assert_eq!(host.park_timeout(), None);
    let sleep = host.start_sleep(3_600_000_000_000, site()).unwrap();
    let timeout = host.park_timeout().unwrap();
    assert!(timeout > Duration::from_secs(3500), "{timeout:?}");
    assert!(timeout <= Duration::from_secs(3600), "{timeout:?}");
    drop(sleep);
    drain(&mut host);
    assert_eq!(host.park_timeout(), None);
}

#[test]
fn timer_park_timeout_is_never_zero_past_due_before_the_join() {
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.grant_time(TIMER);
    let (hook, reached, resume) = gate();
    host.state
        .borrow()
        .clock
        .native
        .probes(|probe| probe.before_park = Some(hook));
    let sleep = host.start_sleep(100_000_000, site()).unwrap();
    // The worker holds at its first wait; let the due pass meanwhile.
    reached.recv_timeout(WATCHDOG).unwrap();
    thread::sleep(Duration::from_millis(110));
    resume.send(()).unwrap();
    // Its wait still runs the old remainder: past due, not published.
    let watchdog = Instant::now() + WATCHDOG;
    let outcome = loop {
        assert_eq!(host.park_timeout(), Some(RECHECK));
        host.drive();
        if let Some(outcome) = sleep.outcome() {
            break outcome;
        }
        assert!(Instant::now() < watchdog, "sleep watchdog");
    };
    assert_eq!(outcome, Ok(()));
    assert_eq!(host.park_timeout(), None);
}
