#![cfg(unix)]
use fipe_host_runtime::{
    time::{ClockSource, Error, WallSource},
    work::{
        Context, Dimension, Host, Limits, OperationOptions, Progress, Refusal,
        ScopedProgress, Selection, TaskEnd, TimeGroups,
    },
};
use fipe_library::library::time::SOURCES;
use fipe_value::value::{resource::ResourceDomain, Reason, Value};
use std::{rc::Rc, time::Duration};
const BOTH: TimeGroups = TimeGroups {
    monotonic: true,
    wall: true,
    timer: false,
};
fn context(groups: TimeGroups) -> Context {
    Context::new(
        &Selection {
            time: Some(groups),
            ..Selection::default()
        },
        SOURCES,
        "use std.time\nuse time_types",
    )
    .unwrap()
}
fn host() -> Host {
    let mut host = Host::with_clock_source(
        Limits::default(),
        ClockSource::custom(100, 1000).unwrap(),
    )
    .unwrap();
    host.grant_time(BOTH);
    host.set_wall_source(WallSource::custom(10_000_000_000));
    host
}
fn run(
    context: &mut Context,
    host: &mut Host,
    source: &str,
    input: Option<Value>,
) -> Value {
    let checked = context
        .prepare(source)
        .unwrap_or_else(|error| panic!("{source}: {error:?}"));
    let Progress::Done(Ok(value)) =
        context.execute(host, &checked, input).unwrap().1
    else {
        panic!("expected value: {source}")
    };
    value
}
fn instant(context: &mut Context, host: &mut Host) -> Value {
    let Value::Record(result) = run(context, host, "time.now ()", None) else {
        panic!("Result")
    };
    assert_eq!(result.constructor, 0);
    assert!(matches!(result.fields[0], Value::Resource(_)));
    result.fields[0].clone()
}

fn error_source(expression: &str, error: &str) -> String {
    format!(
        "{expression} | {{ Err e => if e == time_types.{error} {{ 1 }} else {{ 0 }}, Ok _ => 0 }}"
    )
}
fn assert_error(
    context: &mut Context,
    host: &mut Host,
    expression: &str,
    error: &str,
    input: Option<Value>,
) {
    assert_eq!(
        run(context, host, &error_source(expression, error), input),
        Value::Int(1)
    );
}
fn pair(start: Value, end: Value) -> Value {
    Value::Tuple(Rc::new(vec![start, end]))
}
const ELAPSED: &str =
    "(a, b) => time.elapsed a b | { Ok d => time.nanoseconds d, Err _ => -1 }";

#[test]
fn custom_observations_and_elapsed_use_the_engine_clock() {
    let mut context = context(BOTH);
    let mut host = host();
    let before = host.accounting().unwrap();
    host.advance_clock(110).unwrap();
    let start = instant(&mut context, &mut host);
    let Value::Resource(resource) = &start else {
        panic!("Instant")
    };
    assert_eq!(resource.key(), 10_000_000_u64.to_le_bytes());
    let due = host.deadline_after(Duration::from_millis(25)).unwrap();
    assert_eq!(host.clock_now().unwrap().nanoseconds(), 10_000_000);
    assert_eq!(due.nanoseconds(), 35_000_000);
    host.set_wall_source(WallSource::custom(30_000_000_000));
    host.advance_clock(135).unwrap();
    let end = instant(&mut context, &mut host);
    assert!(host.deadline_reached(&due).unwrap());
    assert_eq!(
        run(
            &mut context,
            &mut host,
            ELAPSED,
            Some(pair(start.clone(), end.clone()))
        ),
        Value::Int(25_000_000)
    );
    assert_eq!(
        run(
            &mut context,
            &mut host,
            ELAPSED,
            Some(pair(end.clone(), end.clone()))
        ),
        Value::Int(0)
    );
    assert_error(
        &mut context,
        &mut host,
        "(a, b) => time.elapsed a b",
        "Order",
        Some(pair(end, start)),
    );
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(host.physical(), 0);
}

#[test]
fn grants_precede_liveness_and_services_are_independent() {
    let mut context = context(BOTH);
    let mut host = host();
    let retained = instant(&mut context, &mut host);
    host.grant_time(TimeGroups::default());
    host.clock_provider_failed();
    assert_error(&mut context, &mut host, "time.now ()", "Denied", None);
    assert_error(
        &mut context,
        &mut host,
        "a => time.elapsed a a",
        "Denied",
        Some(retained.clone()),
    );
    assert_error(&mut context, &mut host, "time.wall_now ()", "Denied", None);
    host.retire_clock();
    assert_error(&mut context, &mut host, "time.now ()", "Denied", None);
    host.grant_time(BOTH);
    assert_error(&mut context, &mut host, "time.now ()", "Retired", None);
    assert_error(
        &mut context,
        &mut host,
        "a => time.elapsed a a",
        "Retired",
        Some(retained),
    );
    context.reset(&mut host).unwrap();
    assert_error(&mut context, &mut host, "time.now ()", "Retired", None);
    let mut host = self::host();
    host.set_clock_available(false);
    assert_error(&mut context, &mut host, "time.now ()", "Unavailable", None);
    assert_eq!(run(&mut context, &mut host, "time.wall_now () | { Ok t => time.unix_nanoseconds t, Err _ => 0 }", None), Value::Int(10_000_000_000));
    host.set_clock_available(true);
    host.set_wall_available(false);
    assert_error(
        &mut context,
        &mut host,
        "time.wall_now ()",
        "Unavailable",
        None,
    );
    let _ = instant(&mut context, &mut host);
}

#[test]
fn rollback_is_sticky_and_elapsed_never_resamples() {
    let mut context = context(BOTH);
    let mut host = host();
    let retained = instant(&mut context, &mut host);
    host.advance_clock(135).unwrap();
    assert!(host.advance_clock(134).is_err());
    assert_eq!(host.clock_provider_failed(), Error::ClockRollback);
    for _ in 0..3 {
        assert_error(
            &mut context,
            &mut host,
            "time.now ()",
            "ClockRollback",
            None,
        );
        assert_error(
            &mut context,
            &mut host,
            "a => time.elapsed a a",
            "ClockRollback",
            Some(retained.clone()),
        );
    }
}

#[test]
fn malformed_payloads_precede_domains_and_grants() {
    let mut context = context(BOTH);
    let mut host = host();
    let Value::Resource(original) = instant(&mut context, &mut host) else {
        panic!("Instant")
    };
    host.grant_time(TimeGroups::default());
    host.clock_provider_failed();
    for bytes in [vec![], vec![0; 7], vec![0; 9]] {
        let forged = ResourceDomain::new()
            .issue(original.resource_type(), Rc::from(bytes));
        let checked = context.prepare("a => time.elapsed a a").unwrap();
        let Progress::Done(Err(fault)) = context
            .execute(&mut host, &checked, Some(forged))
            .unwrap()
            .1
        else {
            panic!("malformed payload must fault")
        };
        assert_eq!(fault.reason, Reason::Host("MalformedInstant".into()));
        assert!(fault.span.end > fault.span.start);
    }
    let foreign = ResourceDomain::new()
        .issue(original.resource_type(), Rc::from(original.key()));
    assert_error(
        &mut context,
        &mut host,
        "a => time.elapsed a a",
        "Domain",
        Some(foreign),
    );
}

#[test]
fn reset_refuses_old_witness_preserves_clock_and_new_readings_compare() {
    let mut context = context(BOTH);
    let mut host = host();
    host.advance_clock(110).unwrap();
    let old = instant(&mut context, &mut host);
    let old_due = host.deadline_after(Duration::from_secs(1)).unwrap();
    context.reset(&mut host).unwrap();
    let checked = context.prepare("a => time.elapsed a a").unwrap();
    let before = host.accounting().unwrap();
    assert_eq!(
        context.execute(&mut host, &checked, Some(old)).err(),
        Some(Refusal::Input)
    );
    assert_eq!(host.accounting().unwrap(), before);
    assert_eq!(host.deadline_reached(&old_due), Ok(false));
    assert_eq!(host.clock_now().unwrap().nanoseconds(), 10_000_000);
    let checked = context.prepare("40 + 2").unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    assert!(scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::At(old_due)
        )
        .is_ok());
    drop(scope);
    assert!(host.clock_now().is_ok());
    let start = instant(&mut context, &mut host);
    host.advance_clock(135).unwrap();
    let end = instant(&mut context, &mut host);
    assert_eq!(
        run(&mut context, &mut host, ELAPSED, Some(pair(start, end))),
        Value::Int(25_000_000)
    );
}

#[test]
fn every_group_selection_has_only_its_own_entries() {
    for monotonic in [false, true] {
        for wall in [false, true] {
            let mut context = context(TimeGroups {
                monotonic,
                wall,
                timer: false,
            });
            let mut host = host();
            for (source, selected) in [
                ("time.now ()", monotonic),
                ("time.monotonic_now ()", monotonic),
                ("time.wall_now ()", wall),
                ("a => time.elapsed a a", monotonic),
                ("time.sleep (time.Duration 0)", false),
            ] {
                let checked = context
                    .prepare(source)
                    .unwrap_or_else(|error| panic!("{source}: {error:?}"));
                let before = host.accounting().unwrap();
                let result = context.execute(&mut host, &checked, None);
                assert_eq!(
                    result.is_ok(),
                    selected,
                    "{source}: {monotonic}/{wall}"
                );
                if !selected {
                    assert_eq!(result.err(), Some(Refusal::Member));
                }
                assert_eq!(host.accounting().unwrap(), before);
            }
        }
    }
}

#[test]
fn wall_jumps_do_not_change_monotonic_offsets() {
    let mut context = context(BOTH);
    let mut host = host();
    for reading in [10_000_000_000, 30_000_000_000, -1, i64::MIN, i64::MAX] {
        host.set_wall_source(WallSource::custom(reading));
        assert_eq!(run(&mut context, &mut host, "time.wall_now () | { Ok t => time.unix_nanoseconds t, Err _ => 0 }", None), Value::Int(reading));
        assert_eq!(host.clock_now().unwrap().nanoseconds(), 0);
    }
}

#[test]
fn scoped_observations_preserve_deadlines_and_release_tasks() {
    let mut context = context(BOTH);
    let mut host = host();
    host.advance_clock(110).unwrap();
    let checked = context.prepare("time.now () | { Ok a => time.now () | { Ok b => time.elapsed a b | { Ok d => time.nanoseconds d, Err _ => -1 }, Err _ => -2 }, Err _ => -3 }").unwrap();
    let before = host.accounting().unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let (task, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::After(Duration::from_secs(1)),
        )
        .unwrap();
    let mut finished = false;
    for _ in 0..1000 {
        if let ScopedProgress::Done(report) =
            scope.observe(&mut host, &task).unwrap()
        {
            assert!(matches!(
                report.end,
                TaskEnd::Computed {
                    value: Value::Int(0),
                    ..
                }
            ));
            assert_eq!(
                report.timing.deadline.unwrap().nanoseconds(),
                1_010_000_000
            );
            assert_eq!(report.publications, 1);
            finished = true;
            break;
        }
    }
    assert!(finished);
    assert_eq!(scope.accounting().live(Dimension::Tasks), 1);
    drop(scope);
    assert_eq!(host.accounting().unwrap(), before);
}

#[test]
fn original_witness_in_another_host_returns_domain_before_denial() {
    let mut context = context(BOTH);
    let mut first = host();
    let old = instant(&mut context, &mut first);
    let mut second = host();
    second.grant_time(TimeGroups::default());
    second.clock_provider_failed();
    assert_error(
        &mut context,
        &mut second,
        "a => time.elapsed a a",
        "Domain",
        Some(old),
    );
}

#[test]
fn reset_preserves_preexisting_deadline_cleanup_precedence() {
    for case in [
        "due",
        "not-due",
        "provider",
        "retired",
        "unavailable",
        "recovery",
    ] {
        let mut context = Context::default();
        let mut host = host();
        let checked = context.prepare("40 + 2").unwrap();
        let mut scope = host.scope(Limits::default()).unwrap();
        let (task, _) = scope
            .execute(
                &mut context,
                &mut host,
                &checked,
                None,
                OperationOptions::After(Duration::from_millis(500)),
            )
            .unwrap();
        context.reset(&mut host).unwrap();
        match case {
            "due" => {
                host.advance_clock(2000).unwrap();
            }
            "provider" => {
                host.clock_provider_failed();
            }
            "retired" => host.retire_clock(),
            "unavailable" => host.set_clock_available(false),
            "recovery" => {
                host.set_clock_available(false);
                host.set_clock_available(true);
                host.advance_clock(130).unwrap();
            }
            _ => {
                host.advance_clock(130).unwrap();
            }
        }
        let ScopedProgress::Done(report) =
            scope.observe(&mut host, &task).unwrap()
        else {
            panic!("reset task: {case}")
        };
        match case {
            "due" => assert!(matches!(report.end, TaskEnd::TimedOut { .. })),
            "not-due" | "recovery" => {
                assert!(matches!(report.end, TaskEnd::Cancelled { .. }));
            }
            _ => {
                let reason = match case {
                    "provider" => "Provider",
                    "retired" => "Retired",
                    _ => "Unavailable",
                };
                let TaskEnd::Fault { fault, .. } = report.end else {
                    panic!("clock fault: {case}")
                };
                assert_eq!(fault.reason, Reason::Host(reason.into()));
            }
        }
        assert_eq!(report.publications, 1);
        assert_eq!(report.timing.deadline.unwrap().nanoseconds(), 500_000_000);
        let checkpoint =
            report.timing.checkpoint.unwrap().map(|r| r.nanoseconds());
        assert_eq!(
            checkpoint,
            match case {
                "due" => Ok(1_900_000_000),
                "provider" => Err(Error::Provider),
                "retired" => Err(Error::Retired),
                "unavailable" => Err(Error::Unavailable),
                _ => Ok(30_000_000),
            }
        );
    }
}

#[test]
fn faulting_clock_during_observations_keeps_a_located_deadline_fault() {
    let mut context = context(BOTH);
    let mut host = host();
    let checked = context.prepare("time.now ()").unwrap();
    let mut scope = host.scope(Limits::default()).unwrap();
    let (task, _) = scope
        .execute(
            &mut context,
            &mut host,
            &checked,
            None,
            OperationOptions::After(Duration::from_secs(1)),
        )
        .unwrap();
    host.clock_provider_failed();
    let ScopedProgress::Done(report) = scope.observe(&mut host, &task).unwrap()
    else {
        panic!("deadline fault")
    };
    let TaskEnd::Fault { fault, source } = &report.end else {
        panic!("located fault")
    };
    assert_eq!(fault.reason, Reason::Host("Provider".into()));
    assert_eq!(&source[fault.span.start..fault.span.end], "time.now ()");
    let ScopedProgress::Done(repeated) =
        scope.observe(&mut host, &task).unwrap()
    else {
        panic!("immutable report")
    };
    assert_eq!(repeated, report);
}

#[test]
fn provider_and_overflow_poison_remain_stable_through_handlers() {
    for overflow in [false, true] {
        let mut context = context(BOTH);
        let mut host = host();
        let retained = instant(&mut context, &mut host);
        let error = if overflow {
            assert!(host.advance_clock(u64::MAX).is_err());
            "Overflow"
        } else {
            host.clock_provider_failed();
            "Provider"
        };
        for _ in 0..2 {
            assert_error(
                &mut context,
                &mut host,
                "time.monotonic_now ()",
                error,
                None,
            );
            assert_error(
                &mut context,
                &mut host,
                "a => time.elapsed a a",
                error,
                Some(retained.clone()),
            );
        }
    }
}

#[test]
fn standard_sources_return_platform_time_and_monotonic_instants() {
    let mut context = context(BOTH);
    let mut host = Host::with_limits(Limits::default()).unwrap();
    host.grant_time(BOTH);
    let first = instant(&mut context, &mut host);
    let second = instant(&mut context, &mut host);
    let Value::Int(elapsed) =
        run(&mut context, &mut host, ELAPSED, Some(pair(first, second)))
    else {
        panic!("elapsed")
    };
    assert!(elapsed >= 0);
    let lower = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let reading = run(
        &mut context,
        &mut host,
        "time.wall_now () | { Ok t => time.unix_nanoseconds t, Err _ => 0 }",
        None,
    );
    let upper = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let Value::Int(reading) = reading else {
        panic!("wall reading")
    };
    let reading = u128::try_from(reading).unwrap();
    assert!((lower..=upper).contains(&reading));
}

#[test]
fn every_prepare_refusal_preserves_existing_instants_and_imports() {
    let sources = Box::leak(Box::new([
        SOURCES[0],
        SOURCES[1],
        fipe_library::library::Source {
            name: "bad_syntax",
            text: "pub n = {",
            dependencies: &[],
        },
        fipe_library::library::Source {
            name: "bad_type",
            text: "pub n = 1 + ()",
            dependencies: &[],
        },
        fipe_library::library::Source {
            name: "bad_resource",
            text: "pub type resource Fake",
            dependencies: &[],
        },
    ]));
    let mut context = Context::new(
        &Selection {
            time: Some(BOTH),
            ..Selection::default()
        },
        sources,
        "use std.time\nuse time_types",
    )
    .unwrap();
    let mut host = host();
    let retained = instant(&mut context, &mut host);
    let before = host.accounting().unwrap();
    for source in [
        "use absent\n1",
        "{",
        "1 + ()",
        "use bad_syntax\n1",
        "use bad_type\n1",
        "use bad_resource\n1",
        "Compile (time.now ())",
        "use std.time",
        "x = 1",
    ] {
        assert!(context.prepare(source).is_err(), "{source}");
        assert_eq!(run(&mut context, &mut host, "1", None), Value::Int(1));
        assert_eq!(run(&mut context, &mut host, "a => time.elapsed a a | { Ok d => time.nanoseconds d, Err _ => -1 }", Some(retained.clone())), Value::Int(0), "after {source}");
        assert_eq!(host.accounting().unwrap(), before);
    }
    let missing = context.prepare("time.sleep (time.Duration 0)").unwrap();
    assert_eq!(
        context.execute(&mut host, &missing, None).err(),
        Some(Refusal::Member)
    );
    assert_eq!(run(&mut context, &mut host, "a => time.elapsed a a | { Ok d => time.nanoseconds d, Err _ => -1 }", Some(retained)), Value::Int(0));
    assert_eq!(host.accounting().unwrap(), before);
}

#[test]
fn reset_preserves_supplier_state_and_custom_origin() {
    for case in [
        "healthy",
        "unavailable",
        "retired",
        "provider",
        "rollback",
        "overflow",
    ] {
        let mut context = Context::default();
        let mut host = host();
        host.advance_clock(135).unwrap();
        let due = host.deadline_after(Duration::from_millis(5)).unwrap();
        let error = match case {
            "unavailable" => {
                host.set_clock_available(false);
                Some(Error::Unavailable)
            }
            "retired" => {
                host.retire_clock();
                Some(Error::Retired)
            }
            "provider" => Some(host.clock_provider_failed()),
            "rollback" => {
                assert!(host.advance_clock(120).is_err());
                Some(Error::ClockRollback)
            }
            "overflow" => {
                assert!(host.advance_clock(u64::MAX).is_err());
                Some(Error::Overflow)
            }
            _ => None,
        };
        context.reset(&mut host).unwrap();
        assert_eq!(
            host.clock_now().map(|r| r.nanoseconds()),
            error.map_or(Ok(35_000_000), Err),
            "{case}"
        );
        assert_eq!(
            host.deadline_after(Duration::from_millis(5))
                .map(|d| d.nanoseconds()),
            error.map_or(Ok(40_000_000), |_| Err(Refusal::Clock)),
            "{case}"
        );
        assert_eq!(
            host.deadline_reached(&due),
            error.map_or(Ok(false), Err),
            "{case}"
        );
        if case == "unavailable" {
            host.set_clock_available(true);
            assert_eq!(host.clock_now().unwrap().nanoseconds(), 35_000_000);
            assert_eq!(host.deadline_reached(&due), Ok(false));
        }
    }
}

#[test]
fn wall_readings_are_independent_and_obey_their_own_precedence() {
    for monotonic in [false, true] {
        let mut context = context(TimeGroups {
            monotonic,
            wall: true,
            timer: false,
        });
        let checked = context.prepare("time.wall_now () | { Ok t => time.unix_nanoseconds t, Err e => if e == time_types.Denied { -1 } else if e == time_types.Unavailable { -2 } else { -3 } }").unwrap();
        for denied in [false, true] {
            for unavailable in [false, true] {
                for state in [
                    "healthy",
                    "rollback",
                    "overflow",
                    "provider",
                    "retired",
                    "unavailable",
                ] {
                    let mut host = host();
                    match state {
                        "rollback" => {
                            host.advance_clock(135).unwrap();
                            assert!(host.advance_clock(134).is_err());
                        }
                        "overflow" => {
                            assert!(host.advance_clock(u64::MAX).is_err());
                        }
                        "provider" => {
                            host.clock_provider_failed();
                        }
                        "retired" => host.retire_clock(),
                        "unavailable" => host.set_clock_available(false),
                        _ => {}
                    }
                    host.grant_time(TimeGroups {
                        monotonic: true,
                        wall: !denied,
                        timer: false,
                    });
                    host.set_wall_available(!unavailable);
                    let expected = if denied {
                        -1
                    } else if unavailable {
                        -2
                    } else {
                        10_000_000_000
                    };
                    let (_, result) =
                        context.execute(&mut host, &checked, None).unwrap();
                    assert!(
                        matches!(result, Progress::Done(Ok(Value::Int(n))) if n == expected),
                        "{monotonic}/{denied}/{unavailable}/{state}"
                    );
                }
            }
        }
    }
}
