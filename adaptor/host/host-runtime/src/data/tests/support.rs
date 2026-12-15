use super::super::*;
use crate::work::{Context, Host, Progress};
use fipe_value::value::{self, Value};
use std::time::Duration;

// Each checked session line costs seconds in a debug build (worker
// threads check their own lines), so the rescue bound is generous.
pub(super) const WAIT: Duration = Duration::from_secs(300);
pub(super) fn full() -> DataGrants {
    DataGrants {
        schema: true,
        read: true,
        write: true,
        atomic: true,
    }
}
pub(super) fn value(p: Progress) -> Value {
    match p {
        Progress::Done(Ok(v)) => v,
        _ => panic!("expected checked value"),
    }
}
pub(super) fn run(c: &mut Context, h: &mut Host, source: &str) -> Value {
    let p = c.prepare(source).unwrap();
    value(c.execute(h, &p, None).unwrap().1)
}
pub(super) fn apply(
    c: &mut Context,
    h: &mut Host,
    source: &str,
    input: Value,
) -> Progress {
    let p = c.prepare(source).unwrap();
    c.execute(h, &p, Some(input)).unwrap().1
}
pub(super) fn refusal(p: Progress, name: &str) {
    let Progress::Done(Err(f)) = p else {
        panic!("expected {name}")
    };
    assert_eq!(f.reason, value::Reason::Host(name.into()));
}
pub(super) fn setup(
    limits: DataLimits,
) -> (SharedRecord, GrantControl, Context, Host) {
    let p = SharedRecord::new([2, 7], limits).unwrap();
    let (a, g) = p.attach(full()).unwrap();
    let mut h = Host::default();
    h.register_data("r", a).unwrap();
    (p, g, Context::default(), h)
}
pub(super) fn physical(p: &SharedRecord) -> ([u8; 16], [i64; 2]) {
    let s = p.lock().unwrap();
    (
        *s.bytes,
        [
            s.read(s.offset(FieldId::Counter)),
            s.read(s.offset(FieldId::Tag)),
        ],
    )
}
pub(super) fn native_tid() -> String {
    std::fs::read_link("/proc/thread-self")
        .unwrap()
        .display()
        .to_string()
}
