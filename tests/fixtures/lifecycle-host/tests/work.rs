#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
use fipe::{
    value::{Reason, Value},
    vm::Fault,
};
use fipe_lifecycle_host_proof::{
    work::{
        Checked, Context, Dimension, Execution, Host, Limits, Observer,
        OperationOptions, Progress, Refusal, Retirement, Terminal,
    },
    Cleanup, Event,
};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
fn value(p: Progress) -> Value {
    match p {
        Progress::Done(Ok(v)) => v,
        Progress::Done(Err(e)) => panic!("fault: {e:?}"),
        Progress::Metadata(_) => panic!("unexpected metadata request"),
        Progress::Pending(_) => panic!("pending"),
    }
}
fn fault(p: Progress, reason: &str) -> Fault {
    let Progress::Done(Err(f)) = p else {
        panic!("expected {reason}")
    };
    assert_eq!(f.reason, Reason::Host(reason.into()));
    f
}
fn pending(p: Progress) -> Observer {
    let Progress::Pending(o) = p else {
        panic!("expected pending")
    };
    o
}
fn run(c: &mut Context, h: &mut Host, s: &str) -> (Execution, Progress) {
    let p = c.prepare(s).unwrap();
    c.execute(h, &p, None).unwrap()
}
fn stream(h: &mut Host, name: &str) -> UnixStream {
    let (s, p) = UnixStream::pair().unwrap();
    h.register_stream(name, s).unwrap();
    h.grant_start(name, true).unwrap();
    p
}
fn start(c: &mut Context, h: &mut Host, name: &str) -> Value {
    value(
        run(
            c,
            h,
            &format!("work.start_stream_read (work.stream \"{name}\")"),
        )
        .1,
    )
}
fn waiter(
    c: &mut Context,
    h: &mut Host,
    checked: &Checked,
    w: &Value,
) -> (Execution, Observer) {
    let (e, p) = c.execute(h, checked, Some(w.clone())).unwrap();
    (e, pending(p))
}
fn tasks() -> usize {
    fs::read_dir("/proc/self/task").unwrap().count()
}

#[test]
fn same_thread_shared_outcome_cache_new_start_and_owned_fd() {
    let tid = thread::current().id();
    let count = tasks();
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut peer = stream(&mut h, "a");
    let work = start(&mut c, &mut h, "a");
    let checked = c.prepare("work.wait").unwrap();
    let (mut a, oa) = waiter(&mut c, &mut h, &checked, &work);
    let (mut b, ob) = waiter(&mut c, &mut h, &checked, &work);
    assert_eq!(h.status(&work).unwrap().attempts, 1);
    assert_eq!(h.drive().published, 0);
    assert!(matches!(
        a.observe(&mut h, &oa).unwrap(),
        Progress::Pending(_)
    ));
    assert_eq!(h.status(&work).unwrap().attempts, 2);
    peer.write_all(b"abc").unwrap();
    assert_eq!(h.drive().published, 1);
    assert_eq!(value(b.observe(&mut h, &ob).unwrap()), Value::text("abc"));
    assert_eq!(value(a.observe(&mut h, &oa).unwrap()), Value::text("abc"));
    assert_eq!(a.observe(&mut h, &oa).err(), Some(Refusal::Association));
    let status = h.status(&work).unwrap();
    assert_eq!(
        (status.publications, status.deliveries, status.attempts),
        (1, 2, 3)
    );
    let (_, late) = c.execute(&mut h, &checked, Some(work.clone())).unwrap();
    assert_eq!(value(late), Value::text("abc"));
    h.grant_observe(false);
    let (_, p) = c.execute(&mut h, &checked, Some(work.clone())).unwrap();
    fault(p, "Grant");
    h.grant_observe(true);
    peer.write_all(b"def").unwrap();
    let next = start(&mut c, &mut h, "a");
    assert_ne!(next, work);
    let (_, p) = c.execute(&mut h, &checked, Some(next.clone())).unwrap();
    assert_eq!(value(p), Value::text("def"));
    assert_eq!(h.status(&next).unwrap().attempts, 1);
    assert_eq!(count, tasks());
    assert_eq!(tid, thread::current().id());
    let status = h.status(&work).unwrap();
    assert_eq!(
        &status.start.source[status.start.span.start..status.start.span.end],
        "work.start_stream_read (work.stream \"a\")"
    );
    println!("same-thread pid={} tid={tid:?} one invocation publications={} deliveries={} attempts={}; actual abc/def",std::process::id(),status.publications,status.deliveries,status.attempts);
}
#[test]
fn reverse_stream_completion_reaches_original_waiters_and_rejects_foreign_tokens(
) {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut pa = stream(&mut h, "a");
    let mut pb = stream(&mut h, "b");
    let wa = start(&mut c, &mut h, "a");
    let wb = start(&mut c, &mut h, "b");
    let checked = c.prepare("work.wait").unwrap();
    let (mut a, oa) = waiter(&mut c, &mut h, &checked, &wa);
    let (mut b, ob) = waiter(&mut c, &mut h, &checked, &wb);
    assert_eq!(a.observe(&mut h, &ob).err(), Some(Refusal::Association));
    let mut foreign = Host::default();
    assert_eq!(
        a.observe(&mut foreign, &oa).err(),
        Some(Refusal::Association)
    );
    pb.write_all(b"BBB").unwrap();
    assert_eq!(h.drive().published, 1);
    assert_eq!(value(b.observe(&mut h, &ob).unwrap()), Value::text("BBB"));
    assert!(matches!(
        a.observe(&mut h, &oa).unwrap(),
        Progress::Pending(_)
    ));
    pa.write_all(b"AAA").unwrap();
    assert_eq!(h.drive().published, 1);
    assert_eq!(value(a.observe(&mut h, &oa).unwrap()), Value::text("AAA"));
    assert_eq!(h.drive().published, 0);
    assert_eq!(b.observe(&mut h, &ob).err(), Some(Refusal::Association));
    println!("reverse stream actual BBB then AAA; distinct checked original observers");
}
#[test]
fn inline_short_read_eof_and_strict_encoding_have_observer_local_faults() {
    for bytes in [b"x".as_slice(), b"".as_slice(), b"\xff".as_slice()] {
        let mut c = Context::default();
        let mut h = Host::default();
        h.grant_observe(true);
        let mut p = stream(&mut h, "a");
        if bytes.is_empty() {
            drop(p);
        } else {
            p.write_all(bytes).unwrap();
        }
        let w = start(&mut c, &mut h, "a");
        assert_eq!(h.physical(), 0);
        assert_eq!(h.status(&w).unwrap().attempts, 1);
        let a = c.prepare("work.wait").unwrap();
        let source_a = c.source().to_string();
        let b = c.prepare("{\n work.wait\n}").unwrap();
        let source_b = c.source().to_string();
        let (_, pa) = c.execute(&mut h, &a, Some(w.clone())).unwrap();
        let (_, pb) = c.execute(&mut h, &b, Some(w.clone())).unwrap();
        if bytes == b"\xff" {
            let fa = fault(pa, "InvalidData");
            let fb = fault(pb, "InvalidData");
            assert_ne!(fa.span, fb.span);
            assert_eq!(&source_a[fa.span.start..fa.span.end], "work.wait");
            assert_eq!(&source_b[fb.span.start..fb.span.end], "work.wait");
            assert_eq!(
                h.status(&w).unwrap().terminal,
                Some(Terminal::Error(std::io::ErrorKind::InvalidData))
            );
        } else {
            let text = std::str::from_utf8(bytes).unwrap();
            assert_eq!(value(pa), Value::text(text));
            assert_eq!(value(pb), Value::text(text));
        }
        assert_eq!(h.status(&w).unwrap().publications, 1);
    }
}
#[test]
fn admission_delivery_grants_close_and_sequential_pump() {
    let mut c = Context::default();
    let mut h = Host::default();
    let mut peer = stream(&mut h, "a");
    let w = start(&mut c, &mut h, "a");
    let checked = c.prepare("work.wait").unwrap();
    let (_, p) = c.execute(&mut h, &checked, Some(w.clone())).unwrap();
    fault(p, "Grant");
    h.grant_observe(true);
    let (mut e, o) = waiter(&mut c, &mut h, &checked, &w);
    h.grant_start("a", false).unwrap();
    h.close("a").unwrap();
    peer.write_all(b"abc").unwrap();
    assert_eq!(h.drive().published, 1);
    h.grant_observe(false);
    fault(e.observe(&mut h, &o).unwrap(), "Grant");
    assert_eq!(e.observe(&mut h, &o).err(), Some(Refusal::Association));
    h.grant_observe(true);
    let (_, p) = c.execute(&mut h, &checked, Some(w.clone())).unwrap();
    assert_eq!(value(p), Value::text("abc"));
    fault(
        run(&mut c, &mut h, "work.start_stream_read (work.stream \"a\")").1,
        "Grant",
    );
    let mut peer = stream(&mut h, "b");
    peer.write_all(b"abcdef").unwrap();
    let (_,p)=run(&mut c,&mut h,"{ s = work.stream \"b\"\n a = work.wait (work.start_stream_read s)\n b = work.wait (work.start_stream_read s)\n (a, b) }");
    assert_eq!(
        value(p),
        Value::Tuple(std::rc::Rc::new(vec![
            Value::text("abc"),
            Value::text("def")
        ]))
    );
}
#[test]
fn exact_endpoint_work_observer_bounds_and_grant_precedence() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut peers: Vec<_> =
        (0..4).map(|i| stream(&mut h, &i.to_string())).collect();
    let (s, _p) = UnixStream::pair().unwrap();
    assert_eq!(h.register_stream("5", s), Err(Refusal::Limit));
    let w = start(&mut c, &mut h, "0");
    let checked = c.prepare("work.wait").unwrap();
    let mut waiting = vec![];
    for _ in 0..4 {
        waiting.push(waiter(&mut c, &mut h, &checked, &w));
    }
    let (_, p) = c.execute(&mut h, &checked, Some(w.clone())).unwrap();
    fault(p, "Limit");
    drop(waiting.pop());
    waiting.push(waiter(&mut c, &mut h, &checked, &w));
    peers[0].write_all(b"abc").unwrap();
    h.drive();
    for (mut e, o) in waiting {
        assert_eq!(value(e.observe(&mut h, &o).unwrap()), Value::text("abc"));
    }
    for (i, peer) in peers.iter_mut().enumerate().skip(1) {
        peer.write_all(b"abc").unwrap();
        start(&mut c, &mut h, &i.to_string());
    }
    let before = h.status(&w).unwrap();
    h.grant_start("0", false).unwrap();
    fault(
        run(&mut c, &mut h, "work.start_stream_read (work.stream \"0\")").1,
        "Grant",
    );
    h.grant_start("0", true).unwrap();
    fault(
        run(&mut c, &mut h, "work.start_stream_read (work.stream \"0\")").1,
        "Limit",
    );
    assert_eq!(h.status(&w).unwrap(), before);
    assert_eq!(h.physical(), 0);
}
#[test]
fn checked_context_source_profile_input_and_busy_refuse_before_effect() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut peer = stream(&mut h, "a");
    let before = c.source().to_string();
    for s in ["saved = 7", "use app.work", "1\n2", "type X", "pub x = 1"] {
        assert_eq!(c.prepare(s).err(), Some(Refusal::Profile));
        assert_eq!(c.source(), before);
    }
    assert_eq!(c.prepare("unknown").err(), Some(Refusal::Source));
    assert_eq!(c.source(), before);
    assert_eq!(c.prepare("{").err(), Some(Refusal::Source));
    assert_eq!(c.source(), before);
    let checked = c.prepare("work.wait").unwrap();
    let mut foreign = Context::default();
    assert_eq!(
        foreign.execute(&mut h, &checked, None).err(),
        Some(Refusal::Context)
    );
    let w = start(&mut c, &mut h, "a");
    let (mut e, o) = waiter(&mut c, &mut h, &checked, &w);
    assert_eq!(
        e.run(&c, &mut h, &checked, Some(w.clone())).err(),
        Some(Refusal::Busy)
    );
    // A wrong-typed input is refused by the input gate before any effect.
    assert_eq!(
        c.execute(&mut h, &checked, Some(Value::Int(7))).err(),
        Some(Refusal::Input)
    );
    let foreign_checked = foreign.prepare("work.wait").unwrap();
    assert_eq!(
        foreign
            .execute(&mut h, &foreign_checked, Some(w.clone()))
            .err(),
        Some(Refusal::Context)
    );
    peer.write_all(b"abc").unwrap();
    h.drive();
    assert_eq!(value(e.observe(&mut h, &o).unwrap()), Value::text("abc"));
    let simple = c.prepare("7").unwrap();
    assert_eq!(
        value(e.run(&c, &mut h, &simple, None).unwrap()),
        Value::Int(7)
    );
    assert_eq!(e.observe(&mut h, &o).err(), Some(Refusal::Association));
    let source = c.source().to_string();
    assert_eq!(c.prepare("saved").err(), Some(Refusal::Source));
    assert_eq!(c.source(), source);
}
#[test]
fn stream_reset_retires_quiescent_use_and_stale_tokens_cannot_touch_fresh_waiter(
) {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let _peer = stream(&mut h, "a");
    let w = start(&mut c, &mut h, "a");
    let checked = c.prepare("work.wait").unwrap();
    let (mut old, o) = waiter(&mut c, &mut h, &checked, &w);
    c.reset(&mut h).unwrap();
    assert_eq!(h.physical(), 0);
    assert_eq!(
        c.execute(&mut h, &checked, None).err(),
        Some(Refusal::Context)
    );
    assert_eq!(h.status(&w).err(), Some(Refusal::Session));
    h.grant_observe(true);
    let mut peer = stream(&mut h, "a");
    let fresh = start(&mut c, &mut h, "a");
    let checked = c.prepare("work.wait").unwrap();
    let (mut e, token) = waiter(&mut c, &mut h, &checked, &fresh);
    assert_eq!(old.observe(&mut h, &o).err(), Some(Refusal::Association));
    assert_eq!(e.observe(&mut h, &o).err(), Some(Refusal::Association));
    peer.write_all(b"new").unwrap();
    h.drive();
    assert_eq!(
        value(e.observe(&mut h, &token).unwrap()),
        Value::text("new")
    );
}
#[test]
fn injected_setup_restores_reservation_and_real_read_error_is_cached() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut p = stream(&mut h, "a");
    h.inject_setup_failure();
    fault(
        run(&mut c, &mut h, "work.start_stream_read (work.stream \"a\")").1,
        "Setup",
    );
    assert_eq!(h.physical(), 0);
    p.write_all(b"abc").unwrap();
    let w = start(&mut c, &mut h, "a");
    assert_eq!(h.status(&w).unwrap().id, 1);
    h.register_file("directory", PathBuf::from("/tmp")).unwrap();
    h.grant_start("directory", true).unwrap();
    let w = value(
        run(&mut c, &mut h, "work.start_read (work.file \"directory\")").1,
    );
    let checked = c.prepare("work.wait").unwrap();
    let (mut e, o) = waiter(&mut c, &mut h, &checked, &w);
    while h.physical() != 0 {
        h.drive();
        thread::yield_now();
    }
    fault(e.observe(&mut h, &o).unwrap(), "IsADirectory");
    let (_, p) = c.execute(&mut h, &checked, Some(w.clone())).unwrap();
    fault(p, "IsADirectory");
    assert_eq!(h.status(&w).unwrap().publications, 1);
}
static SERIAL: AtomicU64 = AtomicU64::new(0);
struct Fifo {
    dir: PathBuf,
    opening: Option<JoinHandle<File>>,
    peer: Option<File>,
    retirement: Retirement,
    native: Option<fipe_lifecycle_host_proof::Retirement>,
    job: Option<(u64, u64)>,
}
impl Fifo {
    fn new(h: &mut Host, name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fipe-work-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        let path = dir.join("fifo");
        assert!(Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let peer = path.clone();
        let opening = thread::spawn(move || {
            OpenOptions::new().write(true).open(peer).unwrap()
        });
        h.register_file(name, path).unwrap();
        h.grant_start(name, true).unwrap();
        Self {
            dir,
            opening: Some(opening),
            peer: None,
            retirement: h.retirement(),
            native: None,
            job: None,
        }
    }
    fn start(&mut self, c: &mut Context, h: &mut Host, name: &str) -> Value {
        let w = value(
            run(c, h, &format!("work.start_read (work.file \"{name}\")")).1,
        );
        self.peer = Some(self.opening.take().unwrap().join().unwrap());
        self.native = Some(h.native_retirement(name).unwrap());
        let status = h.status(&w).unwrap();
        self.job = Some((status.generation, status.id));
        w
    }
    fn blocked(&self) {
        let limit = Instant::now() + Duration::from_secs(10);
        loop {
            let status = self.native.as_ref().unwrap().status();
            for event in status.events {
                if let Event::Worker { task, fd } = event {
                    if let Ok(s) =
                        fs::read_to_string(format!("/proc/{task}/syscall"))
                    {
                        let fields: Vec<_> = s.split_whitespace().collect();
                        if fields.len() > 1
                            && fields[0] == "0"
                            && u64::from_str_radix(
                                fields[1].trim_start_matches("0x"),
                                16,
                            )
                            .ok()
                                == Some(fd as u64)
                        {
                            println!("File real blocked pid={} task={task} fd={fd} syscall={s}",std::process::id());
                            return;
                        }
                    }
                }
            }
            assert!(Instant::now() < limit, "read syscall observation");
            thread::yield_now();
        }
    }
    fn write(&mut self, bytes: &[u8]) {
        self.peer.as_mut().unwrap().write_all(bytes).unwrap();
    }
}
impl Drop for Fifo {
    fn drop(&mut self) {
        // Owned rescue unblocks FIFO open/read even when an assertion unwinds.
        let rescue = OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.dir.join("fifo"))
            .ok();
        if let Some(open) = self.opening.take() {
            self.peer = Some(open.join().unwrap());
        }
        if let Some(mut peer) = self.peer.take().or(rescue) {
            let _ = peer.write_all(b"end");
        }
        if let Some(native) = &self.native {
            while native.status().active {
                self.retirement.drive();
                thread::yield_now();
            }
        }
        while self
            .retirement
            .status()
            .iter()
            .any(|s| Some((s.generation, s.id)) == self.job && s.physical)
        {
            self.retirement.drive();
            thread::yield_now();
        }
        self.retirement.drive();
        fs::remove_dir_all(&self.dir).unwrap();
    }
}
fn complete(h: &mut Host) {
    while h.physical() != 0 {
        h.drive();
        thread::yield_now();
    }
}
#[test]
fn real_file_reverse_and_independent_cleanup_failure() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut a = Fifo::new(&mut h, "a");
    let mut b = Fifo::new(&mut h, "b");
    let wa = a.start(&mut c, &mut h, "a");
    let wb = b.start(&mut c, &mut h, "b");
    a.blocked();
    b.blocked();
    let checked = c.prepare("work.wait").unwrap();
    let (mut ea, oa) = waiter(&mut c, &mut h, &checked, &wa);
    let (mut eb, ob) = waiter(&mut c, &mut h, &checked, &wb);
    h.inject_cleanup_failure("b").unwrap();
    let native = h.native_retirement("b").unwrap();
    h.close("b").unwrap();
    b.write(b"BBB");
    while h.status(&wb).unwrap().physical {
        h.drive();
        thread::yield_now();
    }
    assert_eq!(value(eb.observe(&mut h, &ob).unwrap()), Value::text("BBB"));
    assert!(matches!(
        ea.observe(&mut h, &oa).unwrap(),
        Progress::Pending(_)
    ));
    a.blocked();
    assert_eq!(native.status().cleanup, Cleanup::Failed);
    assert!(native.status().cleanup_error.is_some());
    assert_eq!(native.status().primary_error, None);
    native.drain_failed().unwrap();
    a.write(b"AAA");
    complete(&mut h);
    assert_eq!(value(ea.observe(&mut h, &oa).unwrap()), Value::text("AAA"));
}
#[test]
fn physically_blocked_reset_old_debt_cannot_publish_to_fresh_waiter() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut a = Fifo::new(&mut h, "a");
    let w = a.start(&mut c, &mut h, "a");
    a.blocked();
    let checked = c.prepare("work.wait").unwrap();
    let (mut old, o) = waiter(&mut c, &mut h, &checked, &w);
    let abandoned = c.reset(&mut h).unwrap();
    assert_eq!(abandoned[0].terminal, Some(Terminal::Abandoned));
    assert!(abandoned[0].physical);
    assert_eq!(h.retirement().pending(), abandoned);
    assert_eq!(h.physical(), 1);
    a.blocked();
    assert_eq!(
        a.native.as_ref().unwrap().status().cleanup,
        Cleanup::Pending
    );
    h.grant_observe(true);
    let mut peer = stream(&mut h, "fresh");
    let fresh = start(&mut c, &mut h, "fresh");
    let checked = c.prepare("work.wait").unwrap();
    let (mut e, token) = waiter(&mut c, &mut h, &checked, &fresh);
    a.write(b"old");
    let mut retired = vec![];
    while retired.is_empty() {
        retired.extend(h.drive().old);
        thread::yield_now();
    }
    assert_eq!(retired[0].result, Ok(b"old".to_vec()));
    assert_eq!(retired[0].native.status().cleanup, Cleanup::Closed);
    assert_eq!(h.status(&fresh).unwrap().publications, 0);
    assert_eq!(old.observe(&mut h, &o).err(), Some(Refusal::Association));
    assert_eq!(e.observe(&mut h, &o).err(), Some(Refusal::Association));
    peer.write_all(b"new").unwrap();
    h.drive();
    assert_eq!(
        value(e.observe(&mut h, &token).unwrap()),
        Value::text("new")
    );
    assert_eq!(h.physical(), 0);
}
#[test]
fn wrapper_loss_retains_actual_worker_and_explicit_retirement_joins_once() {
    let mut c = Context::default();
    let mut h = Host::default();
    let mut fifo = Fifo::new(&mut h, "a");
    let w = fifo.start(&mut c, &mut h, "a");
    fifo.blocked();
    let retirement = h.retirement();
    drop(w);
    drop(c);
    drop(h);
    assert_eq!(retirement.physical(), 1);
    assert_eq!(retirement.pending()[0].terminal, Some(Terminal::Abandoned));
    fifo.blocked();
    fifo.write(b"end");
    let mut records = vec![];
    while records.is_empty() {
        records.extend(retirement.drive().old);
        thread::yield_now();
    }
    assert_eq!(records[0].result, Ok(b"end".to_vec()));
    assert_eq!(records[0].native.status().cleanup, Cleanup::Closed);
    assert_eq!(retirement.physical(), 0);
    assert_eq!(retirement.drive().retired, 0);
}
#[test]
fn four_physical_jobs_across_resets_refuse_fifth_before_native_start() {
    let mut c = Context::default();
    let mut h = Host::default();
    let mut fifos = vec![];
    for _ in 0..4 {
        let mut f = Fifo::new(&mut h, "a");
        f.start(&mut c, &mut h, "a");
        f.blocked();
        c.reset(&mut h).unwrap();
        fifos.push(f);
    }
    assert_eq!(h.physical(), 4);
    let mut peer = stream(&mut h, "fifth");
    peer.write_all(b"yes").unwrap();
    fault(
        run(
            &mut c,
            &mut h,
            "work.start_stream_read (work.stream \"fifth\")",
        )
        .1,
        "Limit",
    );
    assert_eq!(h.physical(), 4);
    for f in &mut fifos {
        f.write(b"old");
    }
    complete(&mut h);
    assert_eq!(h.physical(), 0);
    let w = start(&mut c, &mut h, "fifth");
    assert_eq!(
        h.status(&w).unwrap().terminal,
        Some(Terminal::Text("yes".into()))
    );
}
#[test]
fn stream_close_after_inline_release_is_actual_fd_close() {
    let mut c = Context::default();
    let mut h = Host::default();
    let (s, mut peer) = UnixStream::pair().unwrap();
    let fd = s.as_raw_fd();
    let link = fs::read_link(format!("/proc/self/fd/{fd}")).unwrap();
    h.register_stream("a", s).unwrap();
    h.grant_start("a", true).unwrap();
    peer.write_all(b"abc").unwrap();
    let w = start(&mut c, &mut h, "a");
    assert_eq!(
        h.status(&w).unwrap().terminal,
        Some(Terminal::Text("abc".into()))
    );
    h.close("a").unwrap();
    assert!(!PathBuf::from(format!("/proc/self/fd/{fd}")).exists());
    let mut b = [0; 1];
    assert_eq!(peer.read(&mut b).unwrap(), 0);
    println!("closed actual stream fd={fd} link={link:?}");
}

#[test]
fn sequential_pending_requests_keep_original_source_and_distinct_tokens() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.grant_observe(true);
    let mut peer = stream(&mut h, "a");
    let checked = c.prepare("{ s = work.stream \"a\"\n a = work.wait (work.start_stream_read s)\n b = work.wait (work.start_stream_read s)\n (a, b) }").unwrap();
    let (mut execution, progress) = c.execute(&mut h, &checked, None).unwrap();
    let first = pending(progress);
    peer.write_all(b"abc").unwrap();
    assert_eq!(h.drive().published, 1);
    let second = pending(execution.observe(&mut h, &first).unwrap());
    assert_eq!(h.physical(), 1);
    assert_eq!(
        execution.observe(&mut h, &first).err(),
        Some(Refusal::Association)
    );
    assert_eq!(
        execution.run(&c, &mut h, &checked, None).err(),
        Some(Refusal::Busy)
    );
    peer.write_all(b"def").unwrap();
    assert_eq!(h.drive().published, 1);
    assert_eq!(
        value(execution.observe(&mut h, &second).unwrap()),
        Value::Tuple(std::rc::Rc::new(vec![
            Value::text("abc"),
            Value::text("def")
        ]))
    );
    assert_eq!(
        execution.observe(&mut h, &second).err(),
        Some(Refusal::Association)
    );
    let statuses = h.retirement().status();
    assert_eq!(statuses.len(), 2);
    assert_ne!(statuses[0].start.span, statuses[1].start.span);
    for status in statuses {
        assert_eq!(
            &status.start.source
                [status.start.span.start..status.start.span.end],
            "work.start_stream_read s"
        );
        assert_eq!((status.publications, status.deliveries), (1, 1));
    }
}

#[test]
fn file_setup_refusal_is_source_located_and_restores_reserved_storage() {
    let mut c = Context::default();
    let mut h = Host::default();
    h.register_file("a", PathBuf::from("/dev/null")).unwrap();
    h.grant_start("a", true).unwrap();
    h.grant_observe(true);
    h.inject_setup_failure();
    let f = fault(
        run(&mut c, &mut h, "work.start_read (work.file \"a\")").1,
        "Setup",
    );
    assert_eq!(
        &c.source()[f.span.start..f.span.end],
        "work.start_read (work.file \"a\")"
    );
    assert_eq!(h.physical(), 0);
    let native = h.native_retirement("a").unwrap();
    assert_eq!(native.status().events, [Event::Open]);
    let w = value(run(&mut c, &mut h, "work.start_read (work.file \"a\")").1);
    assert_eq!(h.status(&w).unwrap().id, 1);
    complete(&mut h);
    let wait = c.prepare("work.wait").unwrap();
    assert_eq!(
        value(c.execute(&mut h, &wait, Some(w)).unwrap().1),
        Value::text("")
    );
    h.close("a").unwrap();
    assert_eq!(native.status().cleanup, Cleanup::Closed);
    assert_eq!(
        native
            .status()
            .events
            .iter()
            .filter(|e| **e == Event::Start)
            .count(),
        1
    );
}

#[test]
fn withheld_work_member_is_refused_before_any_effect() {
    let opened = |native: &fipe_lifecycle_host_proof::Retirement| {
        native
            .status()
            .events
            .iter()
            .filter(|event| **event == Event::Open)
            .count()
    };
    // The only reached member is withheld: refused, the File stays unopened.
    let mut c = Context::withholding(&["file"]);
    let mut h = Host::with_limits(Limits::default()).unwrap();
    h.register_file("a", PathBuf::from("/dev/null")).unwrap();
    h.grant_start("a", true).unwrap();
    h.grant_observe(true);
    let native = h.native_retirement("a").unwrap();
    let checked = c.prepare("work.file \"a\"").unwrap();
    assert_eq!(
        c.execute(&mut h, &checked, None).err(),
        Some(Refusal::Profile)
    );
    assert_eq!(opened(&native), 0);
    // An earlier effect in the same script does not happen either: the run
    // would open the File before reaching the withheld `start_read`.
    let mut c = Context::withholding(&["start_read"]);
    let checked = c
        .prepare("work.wait (work.start_read (work.file \"a\"))")
        .unwrap();
    assert_eq!(
        c.execute(&mut h, &checked, None).err(),
        Some(Refusal::Profile)
    );
    let mut scope = h.scope(Limits::default()).unwrap();
    assert_eq!(
        scope
            .execute(&mut c, &mut h, &checked, None, OperationOptions::None)
            .err(),
        Some(Refusal::Profile)
    );
    assert_eq!(scope.status().tasks, 0);
    assert_eq!(scope.accounting().live(Dimension::Tasks), 0);
    assert_eq!(opened(&native), 0);
    assert_eq!(h.physical(), 0);
    assert!(h.retirement().status().is_empty());
    // The implemented members still run against the same Host.
    let file = c.prepare("work.file \"a\"").unwrap();
    let Progress::Done(Ok(Value::Resource(_))) =
        c.execute(&mut h, &file, None).unwrap().1
    else {
        panic!("implemented acquisition");
    };
    assert_eq!(opened(&native), 1);
}
