//! Unscoped stream abandonment and control retirement on reset and Host drop.

use super::*;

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
        fifo::without_fork(|| assert!(peer.write_all(b"late").is_err()));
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
    fifo::without_fork(|| assert!(peer.write_all(b"late").is_err()));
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
    fifo::without_fork(|| assert!(peer.write_all(b"late").is_err()));
}
