//! `time_effects` on the std host: granted on `fipe run`'s checked path
//! as on the VM with the host answering each call, refused `Denied`
//! without a wait or a reading when not granted, and a sleep whose
//! deadline overflows refused before any wait.
use fipe::{embed::Outcome, value::Value, vm::Standalone};
use fipe_host::{load_checked, Graph, Host, Policy, TimeGroups};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const ALL: TimeGroups = TimeGroups {
    monotonic: true,
    wall: true,
    timer: true,
};

/// Read, sleep 20 ms, read, measure: four calls.
const MEASURE: &str = "{
    [:start] = time_effects.monotonic_now ()
    [:_] = time_effects.sleep (time_types.Duration 20000000)
    [:end] = time_effects.monotonic_now ()
    time_effects.elapsed start end
}
";

/// A script in its own directory under the test target's scratch space.
fn script(name: &str, text: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("time-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = fs::canonicalize(dir).unwrap().join("main.fipe");
    fs::write(&path, text).unwrap();
    path
}

fn host(path: &Path, grants: TimeGroups) -> Host {
    Host::new(Policy::new(path.parent().unwrap(), &[]).unwrap())
        .with_time(grants)
}

/// `fipe run`'s route: the success output, or the error output of a
/// failed run, the exit, the calls and the time taken.
fn checked(
    path: &Path,
    grants: TimeGroups,
    budget: Option<u64>,
) -> (String, u8, Vec<String>, Duration) {
    let script = load_checked(path).unwrap();
    let mut host = host(path, grants);
    let began = Instant::now();
    let (observation, exit) = host.run(&script, &mut &b""[..], budget);
    let took = began.elapsed();
    let observation = observation.unwrap();
    let calls = observation
        .trace
        .iter()
        .map(|(request, _)| format!("{request:?}"))
        .collect();
    let written = if exit == 0 {
        observation.success
    } else {
        observation.error
    };
    (String::from_utf8(written).unwrap(), exit, calls, took)
}

/// The ordinary VM over the same header, the host answering each call:
/// the result, the fuel charged and the number of calls.
fn vm(path: &Path, grants: TimeGroups) -> (Value, u64, usize) {
    let graph = Graph::read(path).unwrap();
    let (file, main) = graph.entry();
    let code = Standalone::check(
        main,
        &fipe_host::declarations(),
        graph.modules(),
        fipe::check::Options::default(),
        Some(file.stem()),
    )
    .unwrap();
    let mut host = host(path, grants);
    code.with_machine(None, |program, machine| {
        let mut outcome = machine.start(None).unwrap();
        let mut calls = 0;
        loop {
            match outcome {
                Outcome::Done(result) => {
                    break (result.unwrap(), machine.charged(), calls)
                }
                Outcome::Request(request) => {
                    calls += 1;
                    let reply = host.answer(&request, &program.tables.borrow());
                    outcome = machine.reply(reply);
                }
            }
        }
    })
}

/// The duration an `Ok d` result carries.
fn nanos(value: &Value) -> u64 {
    let Value::Record(result) = value else {
        panic!("{value:?}")
    };
    assert_eq!(result.constructor, 0, "{value:?}");
    let Value::Int(nanos) = result.fields[0] else {
        panic!("{value:?}")
    };
    u64::try_from(nanos).unwrap()
}

#[test]
fn a_granted_run_measures_its_sleep_as_the_vm_route_does() {
    let path = script("measure", MEASURE);
    let (value, fuel, calls) = vm(&path, ALL);
    assert!(nanos(&value) >= 20_000_000, "{value:?}");
    assert_eq!(calls, 4);
    let (out, exit, trace, took) = checked(&path, ALL, None);
    assert_eq!(exit, 0, "{out}");
    assert!(out.trim().parse::<u64>().unwrap() >= 20_000_000, "{out}");
    assert_eq!(trace.len(), 4);
    assert!(took >= Duration::from_millis(20));
    // Carrying Instants, a checked run still charges the VM's fuel.
    assert_eq!(checked(&path, ALL, Some(fuel)).1, 0);
    let (out, exit, ..) = checked(&path, ALL, Some(fuel - 1));
    assert!(
        out.contains("the budget is exhausted") && exit == 1,
        "{out}"
    );
    // With no Instant in its values, a checked run charges the VM's fuel.
    let path = script(
        "measure-fuel",
        "time_effects.sleep (time_types.Duration 1000)\n",
    );
    let (_, fuel, _) = vm(&path, ALL);
    assert_eq!(checked(&path, ALL, Some(fuel)).1, 0);
    let (out, exit, ..) = checked(&path, ALL, Some(fuel - 1));
    assert!(
        out.contains("the budget is exhausted") && exit == 1,
        "{out}"
    );
}

#[test]
fn ungranted_calls_are_denied_without_a_wait() {
    let path = script("denied", MEASURE);
    let none = TimeGroups::default();
    let (out, exit, trace, _) = checked(&path, none, None);
    assert_eq!((out.as_str(), exit, trace.len()), ("Denied\n", 1, 1));
    let sleep = script(
        "denied-sleep",
        "time_effects.sleep (time_types.Duration 60000000000)\n",
    );
    let monotonic_only = TimeGroups {
        monotonic: true,
        ..none
    };
    let (out, exit, _, took) = checked(&sleep, monotonic_only, None);
    assert_eq!((out.as_str(), exit), ("Denied\n", 1));
    assert!(took < Duration::from_secs(60), "{took:?}");
    let wall = script("denied-wall", "time_effects.wall_now ()\n");
    let (out, exit, ..) = checked(&wall, monotonic_only, None);
    assert_eq!((out.as_str(), exit), ("Denied\n", 1));
    let (out, exit, ..) = checked(&wall, ALL, None);
    assert_eq!(exit, 0, "{out}");
    assert!(out.trim().parse::<i64>().unwrap() > 0, "{out}");
    // A zero sleep is still checked against the timer grant.
    let zero = script(
        "denied-zero",
        "time_effects.sleep (time_types.Duration 0)\n",
    );
    let (out, exit, ..) = checked(&zero, none, None);
    assert_eq!((out.as_str(), exit), ("Denied\n", 1));
}

#[test]
fn an_overflowing_sleep_is_refused_before_any_wait() {
    // The first sleep moves the clock past its origin, so the second
    // deadline cannot be represented.
    let path = script(
        "overflow",
        "{
    [:_] = time_effects.sleep (time_types.Duration 1000)
    time_effects.sleep (time_types.Duration 18446744073709551615)
}
",
    );
    let (out, exit, trace, took) = checked(&path, ALL, None);
    assert_eq!((out.as_str(), exit, trace.len()), ("Overflow\n", 1, 2));
    assert!(took < Duration::from_secs(5), "{took:?}");
    let zero = script("zero", "time_effects.sleep (time_types.Duration 0)\n");
    let (out, exit, ..) = checked(&zero, ALL, None);
    assert_eq!((out.as_str(), exit), ("", 0));
}
