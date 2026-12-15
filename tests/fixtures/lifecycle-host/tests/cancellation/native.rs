//! Native I/O reservations and storage lifetime through faults, timeouts and cancellation.

use super::*;
use fipe_lifecycle_host_proof::Event;
use std::{
    fs::{self, File, OpenOptions},
    path::PathBuf,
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
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("fifo");
        fifo::create(&path);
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
                            && parse(1) == Some(u64::from(fd.cast_unsigned()))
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
            s.physical && self.job.is_none_or(|job| job == (s.generation, s.id))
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
    assert_eq!(h.accounting().unwrap().committed(Dimension::OutputBytes), 1);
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
fn wrapper_loss_retains_native_backing_and_debt_until_actual_return_and_join() {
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
    assert_eq!(h.accounting().unwrap().committed(Dimension::OutputBytes), 0);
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
    let p = c
        .prepare(
            "work.start_read_into (work.file \"native\") (work.view \"bytes\")",
        )
        .unwrap();
    let Progress::Done(Err(fault)) = c.execute(&mut h, &p, None).unwrap().1
    else {
        panic!("stale view")
    };
    assert_eq!(fault.reason, fipe::value::Reason::Host("Stale".into()));
    h.grant_view("bytes", false).unwrap();
    let Progress::Done(Err(denied)) = c.execute(&mut h, &p, None).unwrap().1
    else {
        panic!("revoked view")
    };
    assert_eq!(denied.reason, fipe::value::Reason::Host("Grant".into()));
    h.grant_view("bytes", true).unwrap();
    h.register_view("fresh", &buffer, 1, 3).unwrap();
    h.grant_view("fresh", true).unwrap();
    fifo.write(b"xyz");
    let p = c
        .prepare(
            "work.start_read_into (work.file \"native\") (work.view \"fresh\")",
        )
        .unwrap();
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
fn blocked_monotonic_deadline_retains_original_view_and_first_logical_timeout()
{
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
    assert_eq!(&c.source()[legacy.span.start..legacy.span.end], "work.wait");
    c.reset(&mut h).unwrap();
    assert!(matches!(scope.join(&mut h).unwrap(), Join::Done(_)));
}
