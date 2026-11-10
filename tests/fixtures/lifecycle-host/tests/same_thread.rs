#![cfg(all(target_os = "linux", target_arch = "x86_64"))]
//! The thread-count proof needs a process of its own: tests running in
//! parallel in another binary's process start and end threads of their own.
// Scenario tests: single letters name the scenario's context, host, record,
// work and peer throughout, and one test walks one whole scenario.
#![allow(clippy::many_single_char_names)]
use fipe::value::{Reason, Value};
use fipe_lifecycle_host_proof::work::{
    Checked, Context, Execution, Host, Observer, Progress, Refusal,
};
use std::{fs, io::Write, os::unix::net::UnixStream, thread};
fn value(p: Progress) -> Value {
    match p {
        Progress::Done(Ok(v)) => v,
        Progress::Done(Err(e)) => panic!("fault: {e:?}"),
        Progress::Metadata(_) => panic!("unexpected metadata request"),
        Progress::Pending(_) => panic!("pending"),
    }
}
fn fault(p: Progress, reason: &str) {
    let Progress::Done(Err(f)) = p else {
        panic!("expected {reason}")
    };
    assert_eq!(f.reason, Reason::Host(reason.into()));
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
