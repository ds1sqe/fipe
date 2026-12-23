use super::*;
use crate::{
    time::ClockSource,
    work::{Selection, TimeGroups, Withheld},
};
use fipe_library::library;
use std::{os::unix::net::UnixStream, time::Instant};

#[test]
fn mixed_timer_and_read_dispatch_honors_both_pass_allowances() {
    const WATCHDOG: Duration = Duration::from_secs(5);
    let groups = TimeGroups {
        timer: true,
        ..TimeGroups::default()
    };
    let mut context = Context::new(
        &Selection {
            time: Some(groups),
            work: Some(Withheld(&[])),
            ..Selection::default()
        },
        library::time::SOURCES,
        "use std.time\nuse app.work",
    )
    .unwrap();
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(100, 1000).unwrap(),
    )
    .unwrap();
    host.grant_time(groups);
    host.advance_clock(110).unwrap();
    let (stream, _writer) = UnixStream::pair().unwrap();
    host.register_stream("s", stream).unwrap();
    host.grant_start("s", true).unwrap();
    let mut limits = Limits::default();
    limits.attempts = 2;
    limits.deliveries = 1;
    let mut scope = host.scope(limits).unwrap();
    for source in [
        "work.start_stream_read (work.stream \"s\")",
        "work.start_stream_read (work.stream \"s\")",
        "time.sleep (time.Duration 18446744073709551615)",
        "time.sleep (time.Duration 25000000)",
        "time.sleep (time.Duration 25000000)",
        "time.sleep (time.Duration 0)",
        "time.sleep (time.Duration 0)",
    ] {
        let checked = context.prepare(source).unwrap();
        scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::None,
            )
            .unwrap();
        let mut running = scope.entries.last().unwrap().running.borrow_mut();
        stage_start_request(&mut running, &host);
    }

    scope.drive(&mut host).unwrap();
    let state = host.state.borrow();
    let works = &state.operations.works;
    assert_eq!(works.len(), 2);
    assert_eq!(works[0].task, Some(1));
    assert_eq!(works[0].status.attempts, 1); // no same-pass Stream retry
    assert_eq!(works[1].task, Some(4)); // overflow did not spend an attempt
    drop(state);
    // The busy read and overflowing timer both answered without spending
    // either allowance. The next start and the second zero stayed owed.
    for (index, answered) in
        [(1, true), (2, true), (4, false), (5, true), (6, false)]
    {
        let mut running = scope.entries[index].running.borrow_mut();
        let stop = running.machine.next_stop(RunLimits::default()).unwrap();
        assert_eq!(
            !matches!(stop, Stop::Request(_)),
            answered,
            "{index}: {stop:?}"
        );
    }
    scope.close(&mut host).unwrap();
    let end = Instant::now() + WATCHDOG;
    loop {
        if matches!(scope.join(&mut host).unwrap(), Join::Done(_)) {
            break;
        }
        assert!(Instant::now() < end, "mixed pass cleanup watchdog");
        scope
            .wait_for_event(&host, Some(Duration::from_millis(10)))
            .unwrap();
    }
}

fn stage_start_request(running: &mut Running, host: &Host) {
    for stop in 0..100 {
        let next = running.machine.next_stop(RunLimits::default()).unwrap();
        if let Stop::Request(request @ Request::Call { declaration, .. }) = next
        {
            let inline_acquisition = {
                let view = running.machine.view().unwrap();
                view.tables().declarations[declaration].label == "stream"
            };
            if !inline_acquisition {
                break;
            }
            let Route::Reply(result) = running.dispatch(host, request).unwrap()
            else {
                panic!("inline stream acquisition");
            };
            running
                .answer(result.map_err(|error| format!("{error:?}")))
                .unwrap();
        }
        assert_ne!(stop, 99, "stage request within the test step bound");
    }
}
