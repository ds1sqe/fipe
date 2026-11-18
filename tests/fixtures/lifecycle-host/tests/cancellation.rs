//! Scoped cancellation and retained native storage qualification.
// Short names track Context, Host, scope, task and buffer. Each test keeps
// cancellation, peer progress and retirement assertions together.
#![allow(clippy::many_single_char_names, clippy::too_many_lines)]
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
fn two_scopes_share_global_backing_limits_and_snapshots_keep_their_own_charge()
{
    let h = &mut Host::with_limits(
        Limits::default().with(Dimension::BackingBytes, 5),
    )
    .unwrap();
    let first = h.scope(Limits::default()).unwrap();
    let second = h.scope(Limits::default()).unwrap();
    let buffer = first.buffer(h, b"abcde").unwrap();
    assert_eq!(
        second.buffer(h, b"x").err(),
        Some(Refusal::Budget(Dimension::BackingBytes))
    );
    let alias = buffer.clone();
    let snapshot = buffer.snapshot().unwrap();
    assert_eq!(&*snapshot, b"abcde");
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 5);
    drop(buffer);
    drop(first);
    assert_eq!(h.accounting().unwrap().used(Dimension::BackingBytes), 5);
    drop(alias);
    assert_eq!(h.accounting().unwrap().used(Dimension::BackingBytes), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 5);
    drop(snapshot);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopiedBytes), 5);
}
#[test]
fn default_profile_and_independent_descriptor_capacity_refuse_before_retention()
{
    assert_eq!(
        Host::default().scope(Limits::default()).err(),
        Some(Refusal::Profile)
    );
    for (dimension, amount) in [
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 5),
        (Dimension::Views, 1),
        (Dimension::CopyBytes, 5),
        (Dimension::CopiedBytes, 5),
    ] {
        let mut h =
            Host::with_limits(Limits::default().with(dimension, amount))
                .unwrap();
        let buffer = h.buffer(b"abcde").unwrap();
        h.register_view("view", &buffer, 1, 3).unwrap();
        let snapshot = buffer.snapshot().unwrap();
        assert_eq!(&*snapshot, b"abcde");
        let mut limited =
            Host::with_limits(Limits::default().with(dimension, amount - 1))
                .unwrap();
        match dimension {
            Dimension::Backings | Dimension::BackingBytes => assert_eq!(
                limited.buffer(b"abcde").err(),
                Some(Refusal::Budget(dimension))
            ),
            Dimension::Views => {
                let b = limited.buffer(b"abcde").unwrap();
                assert_eq!(
                    limited.register_view("view", &b, 1, 3),
                    Err(Refusal::Budget(dimension))
                );
            }
            _ => {
                let b = limited.buffer(b"abcde").unwrap();
                assert_eq!(
                    b.snapshot().err(),
                    Some(Refusal::Budget(dimension))
                );
            }
        }
    }
}

#[test]
fn independent_io_reservations_precede_effect_and_exact_boundary_succeeds() {
    use std::io::Read;
    for (dimension, exact) in [
        (Dimension::PhysicalJobs, 1),
        (Dimension::InFlightBytes, 3),
        (Dimension::InputBytes, 3),
        (Dimension::OutputBytes, 3),
        (Dimension::HandoffBytes, 3),
        (Dimension::CopyBytes, 6),
        (Dimension::CopiedBytes, 6),
    ] {
        for (ceiling, succeeds) in [(exact, true), (exact - 1, false)] {
            let mut c = Context::default();
            let mut h =
                Host::with_limits(Limits::default().with(dimension, ceiling))
                    .unwrap();
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let mut untouched = stream.try_clone().unwrap();
            h.register_stream("a", stream).unwrap();
            h.grant_start("a", true).unwrap();
            h.grant_observe(true);
            peer.write_all(b"abc").unwrap();
            let p = c
                .prepare("work.start_stream_read (work.stream \"a\")")
                .unwrap();
            let result = c.execute(&mut h, &p, None).unwrap().1;
            if succeeds {
                let Progress::Done(Ok(w)) = result else {
                    panic!("exact admission {dimension:?}")
                };
                assert_eq!(
                    h.outcome(&w).unwrap().outcome,
                    Some(WorkOutcome::Read(ReadOutcome::Text("abc".into())))
                );
            } else {
                let Progress::Done(Err(fault)) = result else {
                    panic!("one-less refusal {dimension:?}")
                };
                assert_eq!(
                    fault.reason,
                    fipe::value::Reason::Host(format!("Budget({dimension:?})"))
                );
                let mut bytes = [0; 3];
                assert_eq!(untouched.read(&mut bytes).unwrap(), 3);
                assert_eq!(&bytes, b"abc");
                assert_eq!(
                    h.accounting().unwrap().used(Dimension::InputBytes),
                    0
                );
                assert_eq!(h.physical(), 0);
            }
        }
    }
}
#[test]
fn cumulative_global_input_does_not_refill_on_scope_change_or_reset() {
    let mut c = Context::default();
    let mut h =
        Host::with_limits(Limits::default().with(Dimension::InputBytes, 3))
            .unwrap();
    let (mut scope, _, work, mut peer) = start(&mut c, &mut h);
    peer.write_all(b"abc").unwrap();
    h.drive();
    assert!(matches!(
        h.outcome(&work).unwrap().outcome,
        Some(WorkOutcome::Read(_))
    ));
    scope.close(&mut h).unwrap();
    c.reset(&mut h).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    h.register_stream("b", stream).unwrap();
    h.grant_start("b", true).unwrap();
    peer.write_all(b"def").unwrap();
    let mut new_scope = h.scope(Limits::default()).unwrap();
    let p = c
        .prepare("work.start_stream_read (work.stream \"b\")")
        .unwrap();
    let (task, _) = new_scope
        .execute(&mut c, &mut h, &p, None, OperationOptions::None)
        .unwrap();
    let TaskEnd::Fault { fault, .. } =
        finish(&mut new_scope, &mut h, &task).end
    else {
        panic!("global limit")
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Host("Budget(InputBytes)".into())
    );
    assert_eq!(h.accounting().unwrap().used(Dimension::InputBytes), 3);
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

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod native {
    use super::*;
    use fipe_lifecycle_host_proof::Event;
    use std::{
        fs::{self, File, OpenOptions},
        path::PathBuf,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
        thread::{self, JoinHandle},
        time::Instant,
    };
    static SERIAL: AtomicU64 = AtomicU64::new(0);
    struct Fifo {
        dir: PathBuf,
        opening: Option<JoinHandle<File>>,
        peer: Option<File>,
        retirement: Retirement,
        native: fipe_lifecycle_host_proof::Retirement,
        job: Option<(u64, u64)>,
    }
    impl Fifo {
        fn new(host: &mut Host) -> Self {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!(
                "fipe-cancellation-{}-{}",
                std::process::id(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&dir).unwrap();
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                .unwrap();
            let path = dir.join("fifo");
            assert!(Command::new("mkfifo")
                .arg(&path)
                .status()
                .unwrap()
                .success());
            let peer_path = path.clone();
            let opening = thread::spawn(move || {
                OpenOptions::new().write(true).open(peer_path).unwrap()
            });
            host.register_file("native", path).unwrap();
            host.grant_start("native", true).unwrap();
            Self {
                dir,
                opening: Some(opening),
                peer: None,
                retirement: host.retirement(),
                native: host.native_retirement("native").unwrap(),
                job: None,
            }
        }
        fn attach(&mut self) {
            self.peer = Some(self.opening.take().unwrap().join().unwrap());
        }
        fn blocked(&self, address: usize, len: usize) {
            let limit = Instant::now() + Duration::from_secs(10);
            loop {
                for event in self.native.status().events {
                    if let Event::Worker { task, fd } = event {
                        if let Ok(syscall) =
                            fs::read_to_string(format!("/proc/{task}/syscall"))
                        {
                            let fields: Vec<_> =
                                syscall.split_whitespace().collect();
                            let parse = |i: usize| {
                                fields.get(i).and_then(|s| {
                                    u64::from_str_radix(
                                        s.trim_start_matches("0x"),
                                        16,
                                    )
                                    .ok()
                                })
                            };
                            if fields.first() == Some(&"0")
                                && parse(1)
                                    == Some(u64::from(fd.cast_unsigned()))
                                && parse(2) == Some(address as u64)
                                && parse(3) == Some(len as u64)
                            {
                                println!("original View blocked pid={} task={task} fd={fd} address={address:#x} len={len} syscall={syscall}", std::process::id());
                                return;
                            }
                        }
                    }
                }
                assert!(
                    Instant::now() < limit,
                    "original buffer address/length in actual read"
                );
                thread::yield_now();
            }
        }
        fn write(&mut self, bytes: &[u8]) {
            self.peer.as_mut().unwrap().write_all(bytes).unwrap();
        }
        fn drain(&self, host: &mut Host) {
            while self.native.status().active || host.physical() != 0 {
                host.drive();
                thread::yield_now();
            }
        }
    }
    impl Drop for Fifo {
        fn drop(&mut self) {
            let rescue = OpenOptions::new()
                .read(true)
                .write(true)
                .open(self.dir.join("fifo"))
                .ok();
            if let Some(opening) = self.opening.take() {
                self.peer = Some(opening.join().unwrap());
            }
            if let Some(mut peer) = self.peer.take().or(rescue) {
                let _ = peer.write_all(b"end");
            }
            while self.native.status().active {
                self.retirement.drive();
                thread::yield_now();
            }
            while self.retirement.status().iter().any(|s| {
                s.physical
                    && self.job.is_none_or(|job| job == (s.generation, s.id))
            }) {
                self.retirement.drive();
                thread::yield_now();
            }
            self.retirement.drive();
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
    fn setup(
        options: OperationOptions,
    ) -> (Context, Host, Scope, Task, Value, Buffer, Fifo, usize) {
        setup_limits(options, Limits::default())
    }
    fn setup_limits(
        options: OperationOptions,
        limits: Limits,
    ) -> (Context, Host, Scope, Task, Value, Buffer, Fifo, usize) {
        let mut c = Context::default();
        let mut h = Host::with_limits(limits).unwrap();
        h.grant_observe(true);
        h.grant_cancel(true);
        let mut scope = h.scope(Limits::default()).unwrap();
        let buffer = scope.buffer(&h, b"!old?").unwrap();
        let address = buffer.address().unwrap() + 1;
        scope.register_view(&mut h, "bytes", &buffer, 1, 3).unwrap();
        h.grant_view("bytes", true).unwrap();
        let mut fifo = Fifo::new(&mut h);
        let get_view = c.prepare("work.view \"bytes\"").unwrap();
        let Progress::Done(Ok(view)) =
            c.execute(&mut h, &get_view, None).unwrap().1
        else {
            panic!("original checked View")
        };
        let checked = c
            .prepare("{ v => work.start_read_into (work.file \"native\") v }")
            .unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &checked, Some(view), options)
            .unwrap();
        let work = value(finish(&mut scope, &mut h, &task));
        let status = h.status(&work).unwrap();
        fifo.job = Some((status.generation, status.id));
        fifo.attach();
        fifo.blocked(address, 3);
        (c, h, scope, task, work, buffer, fifo, address)
    }
    #[test]
    fn original_short_read_refunds_unused_native_reservations_without_refunding_handoff(
    ) {
        let (_c, mut h, _scope, _task, work, buffer, mut fifo, _) =
            setup(OperationOptions::None);
        assert_eq!(h.accounting().unwrap().reserved(Dimension::InputBytes), 3);
        assert_eq!(h.accounting().unwrap().committed(Dimension::InputBytes), 0);
        fifo.write(b"x");
        fifo.drain(&mut h);
        assert_eq!(&*buffer.snapshot().unwrap(), b"!xld?");
        assert_eq!(h.accounting().unwrap().reserved(Dimension::InputBytes), 0);
        assert_eq!(h.accounting().unwrap().committed(Dimension::InputBytes), 1);
        assert_eq!(
            h.accounting().unwrap().committed(Dimension::OutputBytes),
            1
        );
        assert_eq!(
            h.accounting().unwrap().committed(Dimension::HandoffBytes),
            3
        );
        assert_eq!(h.accounting().unwrap().live(Dimension::InFlightBytes), 0);
        assert_eq!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::Read(ReadOutcome::Text("x".into())))
        );
    }
    #[test]
    fn physical_return_before_owner_publication_still_obeys_expired_deadline() {
        let (_c, mut h, _scope, _task, work, buffer, mut fifo, _) =
            setup(OperationOptions::After(Duration::from_secs(1)));
        let at = h.outcome(&work).unwrap().timing.deadline.unwrap();
        fifo.write(b"end");
        let guard = Instant::now() + Duration::from_secs(10);
        while fifo.native.status().active {
            assert!(Instant::now() < guard);
            thread::yield_now();
        }
        assert_eq!(h.outcome(&work).unwrap().outcome, None);
        assert!(h.status(&work).unwrap().physical);
        while !h.deadline_reached(&at).unwrap() {
            thread::yield_now();
        }
        fifo.drain(&mut h);
        let report = h.outcome(&work).unwrap();
        assert_eq!(report.outcome, Some(WorkOutcome::TimedOut));
        assert!(
            matches!(report.physical_read(), Some(NativeRead::Bytes(bytes)) if bytes.as_slice() == b"end")
        );
        assert_eq!(report.status.publications, 1);
        assert!(
            report.timing.checkpoint.unwrap().unwrap().nanoseconds()
                >= at.nanoseconds()
        );
        assert_eq!(&*buffer.snapshot().unwrap(), b"!end?");
    }
    #[test]
    fn reset_cannot_refill_global_physical_or_backing_debt_and_old_cancel_never_targets_fresh_work(
    ) {
        let (mut c, mut h, mut scope, _task, work, buffer, mut fifo, address) =
            setup_limits(
                OperationOptions::None,
                Limits::default().with(Dimension::PhysicalJobs, 1),
            );
        let cancel = h.cancel_handle(&work).unwrap();
        cancel.request().unwrap();
        h.drive();
        let before = h.accounting().unwrap();
        c.reset(&mut h).unwrap();
        fifo.blocked(address, 3);
        for dimension in [
            Dimension::PhysicalJobs,
            Dimension::BackingBytes,
            Dimension::InFlightBytes,
            Dimension::InputBytes,
        ] {
            assert_eq!(
                h.accounting().unwrap().used(dimension),
                before.used(dimension)
            );
        }
        assert_eq!(h.accounting().unwrap().live(Dimension::BackingBytes), 5);
        let (stream, mut peer) = UnixStream::pair().unwrap();
        h.register_stream("fresh", stream).unwrap();
        h.grant_start("fresh", true).unwrap();
        h.grant_observe(true);
        let mut fresh = h.scope(Limits::default()).unwrap();
        let p = c
            .prepare("work.start_stream_read (work.stream \"fresh\")")
            .unwrap();
        let (task, _) = fresh
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        assert!(
            matches!(finish(&mut fresh, &mut h, &task).end, TaskEnd::Fault { fault: Fault { reason: fipe::value::Reason::Host(message), .. }, .. } if message == "Budget(PhysicalJobs)")
        );
        fifo.write(b"old");
        fifo.drain(&mut h);
        assert_eq!(&*buffer.snapshot().unwrap(), b"!old?");
        assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
        assert_eq!(h.accounting().unwrap().live(Dimension::PhysicalJobs), 0);
        let mut healthy = h.scope(Limits::default()).unwrap();
        let (task, _) = healthy
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        let new_work = value(finish(&mut healthy, &mut h, &task));
        assert_eq!(h.status(&new_work).unwrap().generation, 2);
        cancel.request().unwrap();
        cancel.retire();
        assert_eq!(h.outcome(&new_work).unwrap().outcome, None);
        peer.write_all(b"new").unwrap();
        h.drive();
        assert_eq!(
            h.outcome(&new_work).unwrap().outcome,
            Some(WorkOutcome::Read(ReadOutcome::Text("new".into())))
        );
        assert_eq!(h.status(&new_work).unwrap().publications, 1);
    }
    #[test]
    fn wrapper_loss_retains_native_backing_and_debt_until_actual_return_and_join(
    ) {
        let (_c, mut h, scope, _task, work, buffer, mut fifo, address) =
            setup(OperationOptions::None);
        let cancel = h.cancel_handle(&work).unwrap();
        let retirement = h.retirement();
        cancel.request().unwrap();
        h.drive();
        assert!(cancel.status().acknowledged);
        h.grant_observe(false);
        h.grant_start("native", false).unwrap();
        h.grant_view("bytes", false).unwrap();
        assert_eq!(
            h.outcome(&work).err().map(|_| Refusal::Grant),
            Some(Refusal::Grant)
        );
        drop(buffer);
        drop(scope);
        drop(h);
        fifo.blocked(address, 3);
        assert_eq!(
            retirement
                .accounting()
                .unwrap()
                .live(Dimension::BackingBytes),
            5
        );
        assert_eq!(
            retirement
                .accounting()
                .unwrap()
                .live(Dimension::PhysicalJobs),
            1
        );
        assert_eq!(
            retirement
                .accounting()
                .unwrap()
                .reserved(Dimension::InputBytes),
            3
        );
        fifo.write(b"old");
        while cancel.status().physical {
            cancel.retire();
            thread::yield_now();
        }
        assert_eq!(
            retirement
                .accounting()
                .unwrap()
                .live(Dimension::BackingBytes),
            0
        );
        assert_eq!(
            retirement
                .accounting()
                .unwrap()
                .live(Dimension::PhysicalJobs),
            0
        );
        assert_eq!(
            retirement
                .accounting()
                .unwrap()
                .committed(Dimension::InputBytes),
            3
        );
        assert_eq!(
            retirement.accounting().unwrap().live(Dimension::CopyBytes),
            3
        );
        assert_eq!(
            fifo.native.status().cleanup,
            fipe_lifecycle_host_proof::Cleanup::Closed
        );
        drop(cancel);
        assert_eq!(
            retirement.accounting().unwrap().live(Dimension::CopyBytes),
            0
        );
        println!("wrapper loss original address={address:#x} retained until return/join; events={:?}", fifo.native.status().events);
    }
    #[test]
    fn actual_sibling_fault_cancels_blocked_work_and_cancellation_keeps_late_invalid_bytes(
    ) {
        let (mut c, mut h, mut scope, task, work, buffer, mut fifo, address) =
            setup(OperationOptions::None);
        let original = finish(&mut scope, &mut h, &task);
        let p = c.prepare("work.file \"absent\"").unwrap();
        let (failed, _) = scope
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        assert!(matches!(
            finish(&mut scope, &mut h, &failed).end,
            TaskEnd::Fault { .. }
        ));
        assert_eq!(scope.status().failures.len(), 1);
        fifo.blocked(address, 3);
        assert_eq!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::Cancelled)
        );
        fifo.write(&[0xff, b'x', b'y']);
        fifo.drain(&mut h);
        assert_eq!(
            &*buffer.snapshot().unwrap(),
            &[b'!', 0xff, b'x', b'y', b'?']
        );
        let report = h.outcome(&work).unwrap();
        assert_eq!(report.outcome, Some(WorkOutcome::Cancelled));
        assert!(
            matches!(report.physical_read(), Some(NativeRead::Bytes(bytes)) if bytes.as_slice() == [0xff, b'x', b'y'])
        );
        assert_eq!(report.status.publications, 1);
        assert_eq!(h.accounting().unwrap().committed(Dimension::InputBytes), 3);
        assert_eq!(
            h.accounting().unwrap().committed(Dimension::OutputBytes),
            0
        );
        assert_eq!(finish(&mut scope, &mut h, &task), original);
    }
    #[test]
    fn original_view_survives_sibling_err_ack_then_late_bytes_and_fresh_use() {
        let (mut c, mut h, mut scope, task, work, buffer, mut fifo, address) =
            setup(OperationOptions::None);
        let computed = finish(&mut scope, &mut h, &task);
        assert_eq!(buffer.snapshot().err(), Some(Refusal::Busy));
        let p = c.prepare("Err \"sibling\"").unwrap();
        let (failed, _) = scope
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        finish(&mut scope, &mut h, &failed);
        scope.report_err(&mut h, &failed).unwrap();
        fifo.blocked(address, 3);
        assert!(matches!(scope.join(&mut h).unwrap(), Join::Pending(_)));
        assert_eq!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::Cancelled)
        );
        assert_eq!(h.accounting().unwrap().used(Dimension::PhysicalJobs), 1);
        assert_eq!(h.accounting().unwrap().used(Dimension::BackingBytes), 5);
        assert_eq!(buffer.snapshot().err(), Some(Refusal::Busy));
        fifo.write(b"abc");
        fifo.drain(&mut h);
        assert_eq!(&*buffer.snapshot().unwrap(), b"!abc?");
        assert_eq!(buffer.revision().unwrap(), 1);
        let report = h.outcome(&work).unwrap();
        assert_eq!(report.outcome, Some(WorkOutcome::Cancelled));
        assert!(
            matches!(report.physical_read(), Some(NativeRead::Bytes(bytes)) if bytes.as_slice() == b"abc")
        );
        assert_eq!(report.status.publications, 1);
        assert_eq!(h.accounting().unwrap().used(Dimension::PhysicalJobs), 0);
        assert_eq!(h.accounting().unwrap().used(Dimension::InputBytes), 3);
        assert_eq!(finish(&mut scope, &mut h, &task), computed);
        assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
        let p = c.prepare("work.start_read_into (work.file \"native\") (work.view \"bytes\")").unwrap();
        let Progress::Done(Err(fault)) = c.execute(&mut h, &p, None).unwrap().1
        else {
            panic!("stale view")
        };
        assert_eq!(fault.reason, fipe::value::Reason::Host("Stale".into()));
        h.grant_view("bytes", false).unwrap();
        let Progress::Done(Err(denied)) =
            c.execute(&mut h, &p, None).unwrap().1
        else {
            panic!("revoked view")
        };
        assert_eq!(denied.reason, fipe::value::Reason::Host("Grant".into()));
        h.grant_view("bytes", true).unwrap();
        h.register_view("fresh", &buffer, 1, 3).unwrap();
        h.grant_view("fresh", true).unwrap();
        fifo.write(b"xyz");
        let p = c.prepare("work.start_read_into (work.file \"native\") (work.view \"fresh\")").unwrap();
        let Progress::Done(Ok(fresh)) = c.execute(&mut h, &p, None).unwrap().1
        else {
            panic!("fresh")
        };
        fifo.drain(&mut h);
        assert_eq!(&*buffer.snapshot().unwrap(), b"!xyz?");
        assert_eq!(
            h.outcome(&fresh).unwrap().outcome,
            Some(WorkOutcome::Read(ReadOutcome::Text("xyz".into())))
        );
        println!("late original bytes, one publication, physical retirement and fresh read verified; events={:?}", fifo.native.status().events);
    }
    #[test]
    fn actual_invalid_utf8_retains_original_storage_and_distinguishes_semantics_from_native_error(
    ) {
        let (mut c, mut h, _scope, _task, work, buffer, mut fifo, _) =
            setup(OperationOptions::None);
        fifo.write(&[0xff, b'x', b'y']);
        fifo.drain(&mut h);
        assert_eq!(
            &*buffer.snapshot().unwrap(),
            &[b'!', 0xff, b'x', b'y', b'?']
        );
        let report = h.outcome(&work).unwrap();
        assert_eq!(
            report.outcome,
            Some(WorkOutcome::Read(ReadOutcome::InvalidUtf8))
        );
        assert!(
            matches!(report.physical_read(), Some(NativeRead::Bytes(bytes)) if bytes.as_slice() == [0xff, b'x', b'y'])
        );
        assert_eq!(report.native.unwrap().status().primary_error, None);
        let p = c.prepare("work.wait").unwrap();
        let Progress::Done(Err(fault)) =
            c.execute(&mut h, &p, Some(work)).unwrap().1
        else {
            panic!("located legacy fault")
        };
        assert_eq!(
            fault.reason,
            fipe::value::Reason::Host("InvalidData".into())
        );
        assert_eq!(&c.source()[fault.span.start..fault.span.end], "work.wait");
    }
    #[test]
    fn blocked_monotonic_deadline_retains_original_view_and_first_logical_timeout(
    ) {
        let (mut c, mut h, mut scope, task, work, buffer, mut fifo, address) =
            setup(OperationOptions::After(Duration::from_secs(1)));
        let original = finish(&mut scope, &mut h, &task);
        let until = Instant::now() + Duration::from_secs(3);
        while h.outcome(&work).unwrap().outcome.is_none() {
            h.drive();
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        fifo.blocked(address, 3);
        assert_eq!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::TimedOut)
        );
        let cancel = h.cancel_handle(&work).unwrap();
        cancel.request().unwrap();
        fifo.write(b"out");
        fifo.drain(&mut h);
        assert_eq!(&*buffer.snapshot().unwrap(), b"!out?");
        assert_eq!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::TimedOut)
        );
        assert_eq!(h.status(&work).unwrap().publications, 1);
        assert_eq!(finish(&mut scope, &mut h, &task), original);
        let wait = c.prepare("work.wait").unwrap();
        let Progress::Done(Err(legacy)) =
            c.execute(&mut h, &wait, Some(work)).unwrap().1
        else {
            panic!("legacy timeout fault")
        };
        assert_eq!(legacy.reason, fipe::value::Reason::Host("TimedOut".into()));
        assert_eq!(
            &c.source()[legacy.span.start..legacy.span.end],
            "work.wait"
        );
        c.reset(&mut h).unwrap();
        assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
    }
}

#[test]
fn typed_payload_clones_keep_independent_copy_occupancy_after_reset() {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (mut scope, _, work, mut peer) = start(&mut c, &mut h);
    peer.write_all(b"abc").unwrap();
    h.drive();
    let report = h.outcome(&work).unwrap();
    let native = report.physical_read().unwrap().clone();
    let text = report.outcome.clone().unwrap();
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 6);
    scope.close(&mut h).unwrap();
    c.reset(&mut h).unwrap();
    drop(scope);
    drop(report);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 6);
    drop(native);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 3);
    drop(text);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopiedBytes), 6);
}
#[test]
fn local_and_global_tasks_and_delivery_budgets_are_independent() {
    for local in [false, true] {
        let restricted = Limits::default().with(Dimension::Tasks, 1);
        let mut h = Host::with_limits(if local {
            Limits::default()
        } else {
            restricted.clone()
        })
        .unwrap();
        let mut c = Context::default();
        let mut scope = h
            .scope(if local { restricted } else { Limits::default() })
            .unwrap();
        let p = c.prepare("7").unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        assert_eq!(
            scope
                .execute(&mut c, &mut h, &p, None, OperationOptions::None)
                .err(),
            Some(Refusal::Budget(Dimension::Tasks))
        );
        assert_eq!(value(finish(&mut scope, &mut h, &task)), Value::Int(7));
    }
    for ceiling in [3, 2] {
        let mut c = Context::default();
        let mut h = Host::with_limits(
            Limits::default().with(Dimension::DeliveryBytes, ceiling),
        )
        .unwrap();
        let (_scope, _, work, mut peer) = start(&mut c, &mut h);
        peer.write_all(b"abc").unwrap();
        h.drive();
        let p = c.prepare("work.wait").unwrap();
        let result = c.execute(&mut h, &p, Some(work.clone())).unwrap().1;
        if ceiling == 3 {
            assert!(
                matches!(result, Progress::Done(Ok(v)) if v == Value::text("abc"))
            );
            assert_eq!(h.status(&work).unwrap().deliveries, 1);
        } else {
            assert!(
                matches!(result, Progress::Done(Err(Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "Budget(DeliveryBytes)")
            );
            assert_eq!(h.status(&work).unwrap().deliveries, 0);
        }
        assert!(matches!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::Read(_))
        ));
    }
}
#[test]
fn malformed_views_cannot_gain_authority_and_range_and_cross_host_refusals_do_not_retain(
) {
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let other = Host::with_limits(Limits::default()).unwrap();
    let b = h.buffer(b"!abc?").unwrap();
    assert_eq!(h.register_view("zero", &b, 0, 0), Err(Refusal::Range));
    assert_eq!(h.register_view("four", &b, 0, 4), Err(Refusal::Range));
    assert_eq!(
        h.register_view("overflow", &b, usize::MAX, 3),
        Err(Refusal::Range)
    );
    assert_eq!(
        h.register_view("foreign", &other.buffer(b"abc").unwrap(), 0, 3),
        Err(Refusal::Issuer)
    );
    assert_eq!(h.accounting().unwrap().used(Dimension::Views), 0);
    h.register_view("valid", &b, 1, 3).unwrap();
    let mut c = Context::default();
    let p = c.prepare("work.view \"valid\"").unwrap();
    assert!(
        matches!(c.execute(&mut h, &p, None).unwrap().1, Progress::Done(Err(Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "Grant")
    );
    h.grant_view("valid", true).unwrap();
    let Progress::Done(Ok(original)) = c.execute(&mut h, &p, None).unwrap().1
    else {
        panic!("checked View")
    };
    let mut fresh = Context::default();
    let p = fresh
        .prepare("{ v => work.start_read_into (work.file \"a\") v }")
        .unwrap();
    assert_eq!(
        fresh.execute(&mut h, &p, Some(original)).err(),
        Some(Refusal::Context)
    );
    assert_eq!(h.physical(), 0);
}

#[test]
fn each_local_io_dimension_refuses_independently_with_generous_global_limits() {
    use std::io::Read;
    for (dimension, exact) in [
        (Dimension::PhysicalJobs, 1),
        (Dimension::InFlightBytes, 3),
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 3),
        (Dimension::InputBytes, 3),
        (Dimension::OutputBytes, 3),
        (Dimension::HandoffBytes, 3),
        (Dimension::CopyBytes, 6),
        (Dimension::CopiedBytes, 6),
    ] {
        for ceiling in [exact, exact - 1] {
            let mut c = Context::default();
            let mut h = Host::with_limits(Limits::default()).unwrap();
            h.grant_observe(true);
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let mut untouched = stream.try_clone().unwrap();
            h.register_stream("local", stream).unwrap();
            h.grant_start("local", true).unwrap();
            peer.write_all(b"abc").unwrap();
            let mut scope =
                h.scope(Limits::default().with(dimension, ceiling)).unwrap();
            let p = c
                .prepare("work.start_stream_read (work.stream \"local\")")
                .unwrap();
            let (task, _) = scope
                .execute(&mut c, &mut h, &p, None, OperationOptions::None)
                .unwrap();
            let report = finish(&mut scope, &mut h, &task);
            if ceiling == exact {
                let work = value(report);
                assert!(matches!(
                    h.outcome(&work).unwrap().outcome,
                    Some(WorkOutcome::Read(_))
                ));
            } else {
                assert!(
                    matches!(report.end, TaskEnd::Fault { fault: Fault { reason: fipe::value::Reason::Host(message), .. }, .. } if message == format!("Budget({dimension:?})"))
                );
                let mut bytes = [0; 3];
                assert_eq!(untouched.read(&mut bytes).unwrap(), 3);
                assert_eq!(&bytes, b"abc");
                assert_eq!(
                    h.accounting().unwrap().used(Dimension::InputBytes),
                    0
                );
            }
        }
    }
}
#[test]
fn local_view_snapshot_and_delivery_reservations_do_not_borrow_global_capacity()
{
    for (dimension, exact) in [
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 5),
        (Dimension::Views, 1),
        (Dimension::CopyBytes, 5),
        (Dimension::CopiedBytes, 5),
    ] {
        for ceiling in [exact, exact - 1] {
            let mut h = Host::with_limits(Limits::default()).unwrap();
            let scope =
                h.scope(Limits::default().with(dimension, ceiling)).unwrap();
            let buffer = scope.buffer(&h, b"abcde");
            if matches!(
                dimension,
                Dimension::Backings | Dimension::BackingBytes
            ) && ceiling != exact
            {
                assert_eq!(buffer.err(), Some(Refusal::Budget(dimension)));
                continue;
            }
            let buffer = buffer.unwrap();
            let view = scope.register_view(&mut h, "v", &buffer, 1, 3);
            if dimension == Dimension::Views && ceiling != exact {
                assert_eq!(view, Err(Refusal::Budget(dimension)));
                continue;
            }
            view.unwrap();
            let snapshot = buffer.snapshot();
            if matches!(
                dimension,
                Dimension::CopyBytes | Dimension::CopiedBytes
            ) && ceiling != exact
            {
                assert_eq!(snapshot.err(), Some(Refusal::Budget(dimension)));
            } else {
                assert_eq!(&*snapshot.unwrap(), b"abcde");
            }
        }
    }
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (_owner, _, work, mut peer) = start(&mut c, &mut h);
    peer.write_all(b"abc").unwrap();
    h.drive();
    let p = c.prepare("work.wait").unwrap();
    let mut scope = h
        .scope(Limits::default().with(Dimension::DeliveryBytes, 2))
        .unwrap();
    let (task, _) = scope
        .execute(
            &mut c,
            &mut h,
            &p,
            Some(work.clone()),
            OperationOptions::None,
        )
        .unwrap();
    assert!(
        matches!(finish(&mut scope, &mut h, &task).end, TaskEnd::Fault { fault: Fault { reason: fipe::value::Reason::Host(message), .. }, .. } if message == "Budget(DeliveryBytes)")
    );
    assert!(matches!(
        h.outcome(&work).unwrap().outcome,
        Some(WorkOutcome::Read(_))
    ));
    assert_eq!(
        h.accounting().unwrap().committed(Dimension::DeliveryBytes),
        0
    );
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

#[test]
fn unscoped_reset_retires_stream_controls_without_cancellation_publication() {
    for requested_before_reset in [false, true] {
        let mut c = Context::default();
        let mut h = Host::with_limits(Limits::default()).unwrap();
        let (stream, mut peer) = UnixStream::pair().unwrap();
        h.register_stream("old", stream).unwrap();
        h.grant_start("old", true).unwrap();
        h.grant_observe(true);
        h.grant_cancel(true);
        let checked = c
            .prepare("work.start_stream_read (work.stream \"old\")")
            .unwrap();
        let Progress::Done(Ok(work)) =
            c.execute(&mut h, &checked, None).unwrap().1
        else {
            panic!("computed Work")
        };
        let cancel = h.cancel_handle(&work).unwrap();
        assert!(cancel.status().physical);
        let request = requested_before_reset.then(|| cancel.request().unwrap());
        let old = c.reset(&mut h).unwrap();
        assert_eq!(old[0].terminal, Some(Terminal::Abandoned));
        assert_eq!(old[0].publications, 0);
        assert!(!old[0].physical);
        assert!(!cancel.status().physical);
        assert_eq!(h.physical(), 0);
        assert_eq!(h.accounting().unwrap().live(Dimension::PhysicalJobs), 0);
        assert!(peer.write_all(b"late").is_err());
        let request = request.unwrap_or_else(|| cancel.request().unwrap());
        assert_eq!(request.status().requested, Some(Cause::Requested));
        assert!(!request.status().acknowledged);
        assert!(!request.status().physical);
        let (stream, mut peer) = UnixStream::pair().unwrap();
        h.register_stream("fresh", stream).unwrap();
        h.grant_start("fresh", true).unwrap();
        h.grant_observe(true);
        let checked = c
            .prepare("work.start_stream_read (work.stream \"fresh\")")
            .unwrap();
        let Progress::Done(Ok(fresh)) =
            c.execute(&mut h, &checked, None).unwrap().1
        else {
            panic!("fresh Work")
        };
        for _ in 0..3 {
            assert!(!cancel.retire().physical);
        }
        assert_eq!(h.outcome(&fresh).unwrap().outcome, None);
        peer.write_all(b"yes").unwrap();
        h.drive();
        assert_eq!(
            h.outcome(&fresh).unwrap().outcome,
            Some(WorkOutcome::Read(ReadOutcome::Text("yes".into())))
        );
        assert_eq!(h.status(&fresh).unwrap().publications, 1);
        assert_eq!(h.status(&fresh).unwrap().generation, 2);
        assert!(!request.status().acknowledged);
    }
}
#[test]
fn unscoped_host_drop_retires_stream_controls_without_acknowledging_abandonment(
) {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    h.register_stream("old", stream).unwrap();
    h.grant_start("old", true).unwrap();
    h.grant_cancel(true);
    let checked = c
        .prepare("work.start_stream_read (work.stream \"old\")")
        .unwrap();
    let Progress::Done(Ok(work)) = c.execute(&mut h, &checked, None).unwrap().1
    else {
        panic!("computed Work")
    };
    let cancel = h.cancel_handle(&work).unwrap();
    let request = cancel.request().unwrap();
    let retirement = h.retirement();
    drop(h);
    assert!(peer.write_all(b"late").is_err());
    assert_eq!(retirement.physical(), 0);
    assert_eq!(
        retirement
            .accounting()
            .unwrap()
            .live(Dimension::PhysicalJobs),
        0
    );
    assert!(!cancel.status().physical);
    assert!(!request.status().physical);
    assert!(!cancel.retire().physical);
    assert!(!request.status().acknowledged);
}
#[test]
fn default_unscoped_host_preserves_stream_abandonment_and_refuses_cancel_profile(
) {
    let mut c = Context::default();
    let mut h = Host::default();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    h.register_stream("old", stream).unwrap();
    h.grant_start("old", true).unwrap();
    let checked = c
        .prepare("work.start_stream_read (work.stream \"old\")")
        .unwrap();
    let Progress::Done(Ok(work)) = c.execute(&mut h, &checked, None).unwrap().1
    else {
        panic!("computed Work")
    };
    assert_eq!(h.cancel_handle(&work).err(), Some(Refusal::Profile));
    let old = c.reset(&mut h).unwrap();
    assert_eq!(old[0].terminal, Some(Terminal::Abandoned));
    assert!(!old[0].physical);
    assert_eq!(h.physical(), 0);
    assert!(peer.write_all(b"late").is_err());
}
