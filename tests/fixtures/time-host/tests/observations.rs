use fipe::value::Value;
use fipe_host_runtime::work::Refusal;
use fipe_time_host_proof::{
    context, run, ClockSource, Host, Limits, TimeGroups, WallSource,
};
use std::rc::Rc;
const MONOTONIC: TimeGroups = TimeGroups {
    monotonic: true,
    wall: false,
    timer: false,
};
#[test]
fn checked_custom_readings_produce_twenty_five_milliseconds_without_other_facets(
) {
    let mut context = context(MONOTONIC);
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(100, 1000).unwrap(),
    )
    .unwrap();
    host.grant_time(MONOTONIC);
    let before = host.accounting().unwrap();
    host.advance_clock(110).unwrap();
    let Value::Record(start) =
        run(&mut context, &mut host, "time.now ()", None)
    else {
        panic!("start")
    };
    host.advance_clock(135).unwrap();
    let Value::Record(end) =
        run(&mut context, &mut host, "time.monotonic_now ()", None)
    else {
        panic!("end")
    };
    assert_eq!(run(&mut context, &mut host, "(a, b) => time.elapsed a b | { Ok d => time.nanoseconds d, Err _ => -1 }", Some(Value::Tuple(Rc::new(vec![start.fields[0].clone(), end.fields[0].clone()])))), Value::Int(25_000_000));
    let wall = context.prepare("time.wall_now ()").unwrap();
    assert_eq!(
        context.execute(&mut host, &wall, None).err(),
        Some(Refusal::Member)
    );
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(host.physical(), 0);
}
#[test]
fn wall_only_has_an_independent_supplied_source() {
    let wall = TimeGroups {
        wall: true,
        ..TimeGroups::default()
    };
    let mut context = context(wall);
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(0, 3).unwrap(),
    )
    .unwrap();
    host.grant_time(wall);
    host.set_wall_source(WallSource::custom(-1));
    assert_eq!(run(&mut context, &mut host, "time.wall_now () | { Ok t => time.unix_nanoseconds t, Err _ => 0 }", None), Value::Int(-1));
    let mono = context.prepare("time.now ()").unwrap();
    assert_eq!(
        context.execute(&mut host, &mono, None).err(),
        Some(Refusal::Member)
    );
}
#[test]
fn declaration_presence_does_not_grant_observation() {
    let mut context = context(MONOTONIC);
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(0, 1000).unwrap(),
    )
    .unwrap();
    assert_eq!(run(&mut context, &mut host, "time.now () | { Err e => if e == time_types.Denied { 1 } else { 0 }, Ok _ => 0 }", None), Value::Int(1));
    assert_eq!(run(&mut context, &mut host, "time.add (time.Duration 19) (time.Duration 23) | { Ok d => time.nanoseconds d, Err _ => 0 }", None), Value::Int(42));
}

#[test]
fn checked_read_sleep_read_elapsed_uses_the_supplied_clock() {
    use fipe_time_host_proof::Progress;
    use std::time::{Duration, Instant};

    const WATCHDOG: Duration = Duration::from_secs(5);
    let groups = TimeGroups {
        timer: true,
        ..MONOTONIC
    };
    let mut context = context(groups);
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(100, 1000).unwrap(),
    )
    .unwrap();
    host.grant_time(groups);
    host.advance_clock(110).unwrap();
    let program = context.prepare(
        "time.now () | { Ok start => time.sleep (time.Duration 25000000) | { Ok _ => time.now () | { Ok end => time.elapsed start end | { Ok d => time.nanoseconds d, Err _ => -4 }, Err _ => -3 }, Err _ => -2 }, Err _ => -1 }",
    ).unwrap();
    let (mut execution, Progress::Pending(observer)) =
        context.execute(&mut host, &program, None).unwrap()
    else {
        panic!("the checked program must suspend at sleep")
    };
    let retirement = host.retirement();
    assert_eq!(host.physical(), 1);
    assert!(matches!(
        execution.observe(&mut host, &observer).unwrap(),
        Progress::Pending(_)
    ));
    host.advance_clock(134).unwrap();
    host.wait_for_event(Some(Duration::from_millis(5)));
    assert!(matches!(
        execution.observe(&mut host, &observer).unwrap(),
        Progress::Pending(_)
    ));
    host.advance_clock(135).unwrap();
    let deadline = Instant::now() + WATCHDOG;
    let mut joined = 0;
    loop {
        let report = host.drive();
        joined += report.retired;
        match execution.observe(&mut host, &observer).unwrap() {
            Progress::Done(result) => {
                assert_eq!(result.unwrap(), Value::Int(25_000_000));
                assert_eq!(joined, 1);
                assert_eq!(retirement.physical(), 0);
                break;
            }
            Progress::Pending(_) => {
                assert!(Instant::now() < deadline, "checked sleep watchdog");
                host.wait_for_event(Some(Duration::from_millis(10)));
            }
            _ => panic!("unexpected progress while observing sleep"),
        }
    }
}
