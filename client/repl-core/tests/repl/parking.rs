//! Granted clocks and parking sleeps on the host timer.

use super::*;
use fipe_host::{Host, Policy, SourceProfile, TimeGroups};
use fipe_repl_core::{Parking, RunEnd};
use std::time::{Duration, Instant};

const PARKING: Parking<Host> = Parking {
    dispatch: Host::dispatch,
    poll: Host::poll,
    wait: Host::wait,
    abandon: Host::abandon,
    drain: Host::drain,
};

const fn granted() -> Host {
    Host::new(Policy::none()).with_time(TimeGroups {
        monotonic: true,
        wall: true,
        timer: true,
    })
}

fn standard() -> Repl<Host> {
    Repl::with_prepared_host(
        granted(),
        Host::offers,
        SourceProfile::Standard.declarations(),
        SourceProfile::Standard.prepared().unwrap(),
    )
    .with_parking(PARKING)
}

/// What the driver saw: the text written, the waits on a parked
/// call, each run's End, and the call left parked, if any.
#[derive(Default)]
struct Pumped {
    text: String,
    waits: usize,
    ends: Vec<RunEnd>,
    parked: Option<RequestId>,
}

/// Act as `fipe repl` does: answer each call, drain the host before
/// each Reset, and, when `wait`, wait out each park; otherwise stop
/// at the first park.
fn pump(repl: &mut Repl<Host>, outs: Vec<Out>, wait: bool) -> Pumped {
    let mut pending = VecDeque::from(outs);
    let mut seen = Pumped::default();
    while let Some(out) = pending.pop_front() {
        let next = match out {
            Out::Write(bytes) => {
                seen.text += std::str::from_utf8(&bytes).unwrap();
                continue;
            }
            Out::Call { id } => repl.answer(&id),
            Out::Parked { id } if !wait => {
                assert!(pending.is_empty(), "{pending:?}");
                seen.parked = Some(id);
                break;
            }
            Out::Parked { id } => {
                seen.waits += 1;
                repl.host_mut().wait();
                repl.answer(&id)
            }
            Out::Start { resume, .. } => repl.resume(&resume),
            Out::End { result, resume, .. } => {
                seen.ends.push(result);
                repl.resume(&resume)
            }
            Out::Reset { resume, .. } => {
                repl.host_mut().drain();
                assert_eq!(repl.host_mut().physical(), 0);
                repl.resume(&resume)
            }
            other => panic!("unexpected {other:?}"),
        };
        pending.extend(next.unwrap());
    }
    seen
}

fn feed(repl: &mut Repl<Host>, bytes: &[u8]) -> Pumped {
    let outs = repl.feed(bytes);
    pump(repl, outs, true)
}

/// The Instant witness of one session stays the same across its
/// lines, so a reading bound by one line serves a later one.
#[test]
fn a_prior_line_instant_stays_valid() {
    let mut repl = standard();
    assert_eq!(feed(&mut repl, b"").text, "fipe> ");
    feed(&mut repl, b"use std.time\n\n");
    let bound = feed(&mut repl, b"[:a] = time.now ()\n\n");
    assert_eq!(bound.text, "Ok ()\nfipe> ");
    feed(&mut repl, b"[:b] = time.now ()\n\n");
    let text = feed(&mut repl, b"time.elapsed a b\n\n").text;
    let nanos = text
        .strip_prefix("Ok ")
        .and_then(|rest| rest.strip_suffix("\nfipe> "))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(nanos.parse::<u64>().is_ok(), "{text}");
}

/// `:host` drains the host before its Reset is acknowledged, and
/// replay refuses every host call, so no reading from before it
/// survives as a value: a pre-`:host` Instant cannot reach the
/// fresh binding.
#[test]
fn a_host_replacement_drains_and_replays_no_reading() {
    let mut repl =
        Repl::with_host(granted(), Host::offers).with_parking(PARKING);
    let outs = repl.host_sources("standard", fipe_host::sources()).unwrap();
    pump(&mut repl, outs, true);
    let bound = feed(&mut repl, b"[:a] = time_effects.monotonic_now ()\n\n");
    assert_eq!(bound.ends, [RunEnd::Success]);
    let outs = repl.host_sources("standard", fipe_host::sources()).unwrap();
    let replayed = pump(&mut repl, outs, true);
    let [RunEnd::Fault(fault)] = replayed.ends.as_slice() else {
        panic!("{:?}", replayed.ends)
    };
    let reason = format!("{:?}", fault.reason);
    assert!(
        reason.contains("no host for time_effects.monotonic_now"),
        "{reason}"
    );
    let text = feed(&mut repl, b"a\n\n").text;
    assert!(text.contains("was withdrawn"), "{text}");
}

/// A sleep parks its line: the driver waits and answers it again,
/// and the line's value comes after the due; an interrupt while
/// parked abandons the run, and a drain joins its stopped job.
#[test]
fn a_parked_sleep_answers_after_its_due_or_is_abandoned() {
    let mut repl = standard();
    feed(&mut repl, b"");
    let began = Instant::now();
    let slept = feed(
        &mut repl,
        b"time_effects.sleep (time_types.Duration 200000000)\n\n",
    );
    assert!(began.elapsed() >= Duration::from_millis(200));
    assert!(slept.waits >= 1);
    assert_eq!(slept.text, "Ok ()\nfipe> ");
    assert_eq!(slept.ends, [RunEnd::Success]);
    assert_eq!(repl.host_mut().physical(), 0);

    let outs =
        repl.feed(b"time_effects.sleep (time_types.Duration 10000000000)\n\n");
    let parked = pump(&mut repl, outs, false).parked.unwrap();
    assert_eq!(repl.host_mut().physical(), 1);
    let began = Instant::now();
    let outs = repl.interrupt();
    // The interrupt itself abandons the parked sleep.
    assert_eq!(repl.host_mut().park_timeout(), None);
    let ended = pump(&mut repl, outs, true);
    assert_eq!(ended.ends, [RunEnd::Abandoned]);
    assert_eq!(ended.text, "fipe> ");
    assert_eq!(repl.answer(&parked), Err(DriveError::WrongRequest));
    repl.host_mut().drain();
    assert_eq!(repl.host_mut().physical(), 0);
    assert!(began.elapsed() < Duration::from_secs(1));
}
