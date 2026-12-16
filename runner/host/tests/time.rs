//! `time_effects` on the std host: granted on `fipe run`'s checked path
//! as on the VM with the host answering each call, refused `Denied`
//! without a wait or a reading when not granted, and a sleep whose
//! deadline overflows refused before any wait. A sleep runs on the
//! engine's timer job: `Host::dispatch` parks it, a plain dispatch
//! blocks on it.
use fipe_admit::admit::{
    CallId, CheckedMachine, Executable, Limits, ProducerLimits, RunLimits,
};
use fipe_check::check::{self, Standalone};
use fipe_embed::embed::{Outcome, Reply, Request};
use fipe_hir::hir::Tables;
use fipe_host::{Host, Policy, TimeGroups};
use fipe_host_runner::{load_checked, Graph, HostRun};
use fipe_value::value::Value;
use fipe_vm::vm::Fault;
use std::{
    fs,
    path::{Path, PathBuf},
    rc::Rc,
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
    // Each sleep ran on the engine and was joined before its reply.
    assert_eq!(host.physical(), 0);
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
        check::Options::default(),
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
        out.contains("error[RUN001] run.budget: the budget is exhausted")
            && exit == 1,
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
        out.contains("error[RUN001] run.budget: the budget is exhausted")
            && exit == 1,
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

type Machine = CheckedMachine<'static, Host, Reply>;

/// A checked machine running `source` with the std host's offers.
fn begin(source: &str) -> (Machine, Outcome<Result<Value, Fault>>) {
    let report = Executable::check_script(
        source,
        "script",
        Vec::new(),
        &fipe_host::declarations(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = report.into_executable().unwrap();
    let offers =
        Rc::new(Host::offers(fipe_host::checked_declarations()).unwrap());
    let mut machine = CheckedMachine::new(offers, None);
    let outcome = machine.run(&code, RunLimits::default()).unwrap();
    (machine, outcome)
}

const fn granted() -> Host {
    Host::new(Policy::none()).with_time(ALL)
}

/// Dispatch the owed call through `Host::dispatch`, waiting out a park:
/// the call, its reply, and whether it parked.
fn answer(host: &mut Host, machine: &mut Machine) -> (CallId, Reply, bool) {
    let (call, reply) = host.dispatch(machine, RunLimits::default()).unwrap();
    if let Some(reply) = reply {
        return (call, reply, false);
    }
    let watchdog = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(reply) = host.poll(machine.view().unwrap().tables()) {
            return (call, reply, true);
        }
        assert!(Instant::now() < watchdog, "parked call watchdog");
        host.wait();
    }
}

/// Run to the end through `Host::dispatch`, calling `between` with the
/// number of calls answered before each dispatch: the result and the
/// number of parks.
fn drive(
    host: &mut Host,
    machine: &mut Machine,
    mut outcome: Outcome<Result<Value, Fault>>,
    mut between: impl FnMut(usize, &mut Host),
) -> (Value, usize) {
    let (mut calls, mut parks) = (0, 0);
    loop {
        match outcome {
            Outcome::Done(result) => return (result.unwrap(), parks),
            Outcome::Request(_) => {
                between(calls, host);
                let (call, reply, parked) = answer(host, machine);
                calls += 1;
                parks += usize::from(parked);
                outcome =
                    machine.reply(&call, reply, RunLimits::default()).unwrap();
            }
        }
    }
}

/// A value with its constructors named, as `Ok 0` or `Err Domain`.
fn named(tables: &Tables, value: &Value) -> String {
    match value {
        Value::Record(record) => {
            let meaning = &tables.meanings[record.meaning];
            let mut words =
                meaning.constructors[record.constructor].label.clone();
            for field in &record.fields {
                words = format!("{words} {}", named(tables, field));
            }
            words
        }
        Value::Tuple(items) => {
            let items: Vec<_> =
                items.iter().map(|item| named(tables, item)).collect();
            format!("({})", items.join(", "))
        }
        Value::Unit => String::from("()"),
        Value::Int(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

#[test]
fn a_parked_sleep_answers_after_its_due_through_poll() {
    let (mut machine, outcome) =
        begin("time_effects.sleep (time_types.Duration 200000000)\n");
    assert!(matches!(outcome, Outcome::Request(_)));
    let mut host = granted();
    let began = Instant::now();
    let (call, reply) =
        host.dispatch(&mut machine, RunLimits::default()).unwrap();
    assert!(reply.is_none());
    assert_eq!(host.physical(), 1);
    assert!(host.poll(machine.view().unwrap().tables()).is_none());
    let timeout = host.park_timeout().unwrap();
    assert!(timeout <= Duration::from_millis(200), "{timeout:?}");
    let reply = loop {
        host.wait();
        if let Some(reply) = host.poll(machine.view().unwrap().tables()) {
            break reply;
        }
        assert!(began.elapsed() < Duration::from_secs(5));
    };
    assert!(began.elapsed() >= Duration::from_millis(200));
    assert_eq!(host.physical(), 0);
    assert_eq!(host.park_timeout(), None);
    let Outcome::Done(Ok(value)) =
        machine.reply(&call, reply, RunLimits::default()).unwrap()
    else {
        panic!("the sleep's run ends")
    };
    assert_eq!(named(machine.view().unwrap().tables(), &value), "Ok ()");
}

#[test]
fn an_abandoned_parked_sleep_drains_at_once() {
    let (mut machine, _) =
        begin("time_effects.sleep (time_types.Duration 10000000000)\n");
    let mut host = granted();
    let (_, reply) = host.dispatch(&mut machine, RunLimits::default()).unwrap();
    assert!(reply.is_none());
    let began = Instant::now();
    machine.abandon();
    host.abandon();
    host.drain();
    let took = began.elapsed();
    assert!(took < Duration::from_millis(50), "{took:?}");
    assert_eq!(host.physical(), 0);
    assert!(host.poll(machine.view().unwrap().tables()).is_none());
    host.wait();
}

/// Abandoning parked sleeps without a `poll` or `drain` leaves their
/// stopped workers unjoined; the next sleep joins them first, so they
/// never exhaust the engine's operation slots.
#[test]
fn abandoned_sleeps_without_a_drive_leave_room_for_the_next() {
    let mut host = granted();
    for _ in 0..6 {
        let (mut machine, _) =
            begin("time_effects.sleep (time_types.Duration 10000000000)\n");
        let (_, reply) =
            host.dispatch(&mut machine, RunLimits::default()).unwrap();
        assert!(reply.is_none(), "the sleep parks, not Unavailable");
        machine.abandon();
        host.abandon();
        // Time for the stopped worker to exit before the next sleep.
        std::thread::sleep(Duration::from_millis(50));
    }
    host.drain();
    assert_eq!(host.physical(), 0);
}

#[test]
fn instants_around_a_parked_sleep_share_one_source() {
    let (mut machine, outcome) = begin(MEASURE);
    let mut host = granted();
    let (value, parks) = drive(&mut host, &mut machine, outcome, |_, _| {});
    assert_eq!(parks, 1);
    assert!(nanos(&value) >= 20_000_000, "{value:?}");
    assert_eq!(host.physical(), 0);
}

#[test]
fn a_drain_gives_later_readings_a_fresh_binding() {
    let (mut machine, outcome) = begin(
        "{
    [:a] = time_effects.monotonic_now ()
    [:b] = time_effects.monotonic_now ()
    (time_effects.elapsed a b, time_effects.elapsed b b)
}
",
    );
    let mut host = granted();
    let (value, _) = drive(&mut host, &mut machine, outcome, |calls, host| {
        if calls == 1 {
            host.drain();
        }
    });
    assert_eq!(
        named(machine.view().unwrap().tables(), &value),
        "Ok (Err Domain, Ok 0)"
    );
}

#[test]
fn refused_sleeps_start_no_engine_job() {
    for (grants, nanos, expected) in [
        (TimeGroups::default(), 1_000_000, "Err Denied"),
        (ALL, 0, "Ok ()"),
    ] {
        let (mut machine, outcome) = begin(&format!(
            "time_effects.sleep (time_types.Duration {nanos})\n"
        ));
        let mut host = Host::new(Policy::none()).with_time(grants);
        let (value, parks) = drive(&mut host, &mut machine, outcome, |_, _| {});
        assert_eq!(parks, 0);
        assert_eq!(named(machine.view().unwrap().tables(), &value), expected);
        assert_eq!(host.physical(), 0);
    }
    // A malformed duration only reaches the legacy answer.
    let path =
        script("malformed", "time_effects.sleep (time_types.Duration 1)\n");
    let graph = Graph::read(&path).unwrap();
    let (file, main) = graph.entry();
    let code = Standalone::check(
        main,
        &fipe_host::declarations(),
        graph.modules(),
        check::Options::default(),
        Some(file.stem()),
    )
    .unwrap();
    let mut host = granted();
    code.with_machine(None, |program, machine| {
        let Outcome::Request(Request::Call {
            declaration,
            environment,
            ..
        }) = machine.start(None).unwrap()
        else {
            panic!("the sleep call")
        };
        let malformed = Request::Call {
            declaration,
            arguments: vec![Value::Int(-1)],
            environment,
        };
        let reply = host.answer(&malformed, &program.tables.borrow());
        assert_eq!(reply, Reply::Value(Err(String::from("MalformedDuration"))));
    });
    assert_eq!(host.physical(), 0);
}
