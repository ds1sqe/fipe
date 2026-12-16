use super::*;
use fipe_admit::admit::Locator;
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

/// A session whose Standard program has parked its first host
/// call, a live sleep of `nanos`, and an instant before that sleep
/// started.
fn parked(name: &str, nanos: u64) -> (Session, Instant) {
    let dir = std::env::temp_dir()
        .join(format!("fipe-dap-{name}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let program = dir.join("sleep.fipe");
    fs::write(
        &program,
        format!("time_effects.sleep (time_types.Duration {nanos})\n"),
    )
    .unwrap();
    let mut session = Session::default();
    for request in [
        json!({ "seq": 1, "type": "request", "command": "initialize" }),
        json!({ "seq": 2, "type": "request", "command": "launch",
                "arguments": { "program": program, "hostProfile": "standard" } }),
        json!({ "seq": 3, "type": "request", "command": "configurationDone" }),
    ] {
        assert_eq!(session.handle(&request), Control::Continue);
    }
    let started = Instant::now();
    session.advance(10_000);
    fs::remove_dir_all(dir).unwrap();
    assert!(session.running());
    assert!(session.park_timeout().is_some());
    (session, started)
}

fn physical(session: &mut Session) -> usize {
    session.debuggee.as_mut().unwrap().physical()
}

#[test]
fn terminate_while_parked_drains_the_live_host() {
    let (mut session, _) = parked("terminate", 10_000_000_000);
    assert_eq!(physical(&mut session), 1);
    let began = Instant::now();
    let control = session.handle(
        &json!({ "seq": 4, "type": "request", "command": "terminate" }),
    );
    assert_eq!(control, Control::Continue);
    assert!(began.elapsed() < Duration::from_millis(50));
    assert_eq!(physical(&mut session), 0);
    assert!(!session.running());
    assert_eq!(session.park_timeout(), None);
    let events: Vec<_> = session
        .out
        .take()
        .into_iter()
        .filter(|m| m["type"] == "event")
        .map(|m| m["event"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(events[events.len() - 2..], ["exited", "terminated"]);
}

#[test]
fn a_parked_run_advances_once_per_wake() {
    const DUE: Duration = Duration::from_millis(200);
    let (mut session, started) = parked("wakes", 200_000_000);
    // Measured from the sleep's start, the wait reaches its due
    // however long the setup took.
    let first = session.park_timeout().unwrap();
    assert!(first <= DUE, "{first:?}");
    let reach = first + started.elapsed();
    assert!(reach + Duration::from_millis(1) >= DUE, "{reach:?}");
    // The adapter's loop with no request: one advance per wake.
    let (_requests, received) = mpsc::channel::<()>();
    let mut wakes = 0_u128;
    while session.running() {
        let timeout = session.park_timeout().unwrap();
        assert!(!timeout.is_zero(), "the loop would spin");
        let _ = received.recv_timeout(timeout);
        session.advance(10_000);
        wakes += 1;
    }
    let took = started.elapsed();
    assert!(took >= DUE, "{took:?}");
    // One wake reaches the due; past it, each waits at least 1 ms.
    let late = took.saturating_sub(DUE).as_millis();
    assert!(wakes <= 3 + late, "{wakes} wakes in {took:?}");
    assert_eq!(physical(&mut session), 0);
    let console: Vec<_> = session
        .out
        .take()
        .into_iter()
        .filter(|m| m["body"]["category"] == "console")
        .map(|m| m["body"]["output"].as_str().unwrap().to_string())
        .collect();
    assert!(console[0].ends_with("-> Ok ()\n"), "{console:?}");
}

#[test]
fn a_value_proof_without_input_names_no_input_or_source_site() {
    let error = RunError::ValueProof {
        at: Locator::default(),
    };
    assert_eq!(
        not_admitted(Path::new("program.fipe"), &error),
        "the run is not admitted for program.fipe: error[ADM013] \
         admission.value-proof: admission cannot prove an internal \
         value's type or provenance"
    );
}

#[test]
fn launch_input_refusals_still_describe_the_input_spot() {
    let at = Locator::default();
    assert_eq!(
        RunError::InputMismatch { at }.to_string(),
        "the input value's type does not fit the open spot"
    );
    assert_eq!(
        RunError::InvalidInputReference { at }.to_string(),
        "admission cannot verify the input's code, captured values or \
         resource references"
    );
}
