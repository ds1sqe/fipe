use super::*;
use fipe_embed::embed;
use fipe_semantic::decl;
use fipe_session::session;

#[test]
fn time_replies_use_the_declared_constructor_names() {
    for (reason, label) in [
        (Error::Range, "Range"),
        (Error::Overflow, "Overflow"),
        (Error::Order, "Order"),
        (Error::Domain, "Domain"),
        (Error::Retired, "Retired"),
        (Error::Denied, "Denied"),
        (Error::Unavailable, "Unavailable"),
        (Error::ClockRollback, "ClockRollback"),
        (Error::Provider, "Provider"),
    ] {
        assert_eq!(reason.label(), label);
    }
}

#[test]
fn standard_wall_conversion_checks_both_sides_of_the_epoch() {
    for nanos in [0, 1, i64::MAX.unsigned_abs()] {
        assert_eq!(
            wall_nanoseconds(UNIX_EPOCH + Duration::from_nanos(nanos)),
            i64::try_from(nanos).map_err(|_| Error::Overflow)
        );
        assert_eq!(
            wall_nanoseconds(UNIX_EPOCH - Duration::from_nanos(nanos)),
            i64::try_from(nanos)
                .map(|n| -n)
                .map_err(|_| Error::Overflow)
        );
    }
    let minimum = i64::MIN.unsigned_abs();
    assert_eq!(
        wall_nanoseconds(UNIX_EPOCH - Duration::from_nanos(minimum)),
        Ok(i64::MIN)
    );
    assert_eq!(
        wall_nanoseconds(UNIX_EPOCH + Duration::from_nanos(minimum)),
        Err(Error::Overflow)
    );
    assert_eq!(
        wall_nanoseconds(UNIX_EPOCH - Duration::from_nanos(minimum + 1)),
        Err(Error::Overflow)
    );
    assert!(WallSource::standard().sample().is_ok());
}

fn witness(name: &str) -> ResourceType {
    let mut declarations = decl::Declarations::new();
    declarations
            .module(
                "time_types",
                &format!("pub type resource Instant\npub type resource Other\npub acquire: () -> {name}"),
            )
            .unwrap();
    let mut session = session::Session::new(declarations);
    let embed::Outcome::Done(report) = session.line("time_types.acquire ()")
    else {
        panic!("checked Instant witness");
    };
    ResourceType::registered(&report.unit.unwrap().tables(), "time_types", name)
        .unwrap()
}

fn domain(origin: u64, frequency: u64) -> ClockDomain {
    ClockDomain::new(
        ClockSource::custom(origin, frequency).unwrap(),
        witness("Instant"),
    )
}

fn reference(value: &Value) -> &ResourceRef {
    let Value::Resource(reference) = value else {
        panic!("Instant resource")
    };
    reference
}

fn payload(domain: &ClockDomain, offset: u64) -> Value {
    domain
        .clock
        .issuer
        .issue(domain.witness().unwrap(), Rc::from(offset.to_le_bytes()))
}

fn error(error: Error) -> Failure {
    Failure::Error(error)
}

// Decompose whole seconds before multiplying: independent of the source's
// multiply-then-divide implementation and safe even at both u64 limits.
fn observed(delta: u64, frequency: u64) -> u128 {
    u128::from(delta / frequency) * 1_000_000_000
        + u128::from(delta % frequency) * 1_000_000_000 / u128::from(frequency)
}

fn raw_due(origin: u64, frequency: u64, nanos: u64) -> Option<u64> {
    let ticks =
        (u128::from(nanos) * u128::from(frequency)).div_ceil(1_000_000_000);
    origin.checked_add(u64::try_from(ticks).ok()?)
}

#[test]
fn custom_contract_readings_and_equal_ticks() {
    let mut clock = domain(100, 1000);
    assert_eq!(clock.advance(110), Ok(10_000_000));
    let start = clock.monotonic_now(true, true).unwrap();
    assert_eq!(clock.advance(135), Ok(35_000_000));
    let end = clock.monotonic_now(true, true).unwrap();
    assert_eq!(
        clock.elapsed(reference(&start), reference(&end), true, true),
        Ok(25_000_000)
    );
    assert_eq!(clock.advance(135), Ok(35_000_000));
    let same = clock.monotonic_now(true, true).unwrap();
    assert_eq!(
        clock.elapsed(reference(&end), reference(&same), true, true),
        Ok(0)
    );
    assert_eq!(reference(&end).key(), &35_000_000_u64.to_le_bytes());
}

#[test]
fn custom_observation_floors_rational_offsets() {
    let mut clock = domain(9, 3);
    let mut values = Vec::new();
    for delta in 0..=7 {
        let nanos = clock.advance(9 + delta).unwrap();
        assert_eq!(u128::from(nanos), observed(delta, 3));
        values.push(clock.monotonic_now(true, true).unwrap());
    }
    assert_eq!(
        clock.elapsed(reference(&values[1]), reference(&values[2]), true, true),
        Ok(333_333_333)
    );
}

#[test]
fn custom_due_ceils_to_first_proving_tick() {
    for frequency in [1, 3, 1000, 1_000_000_000, u64::MAX] {
        for nanos in [0, 1, 2, 333_333_333, 1_000_000_000, u64::MAX] {
            let mut clock = domain(0, frequency);
            match raw_due(0, frequency, nanos) {
                Some(tick) => {
                    let due = clock.due_at(nanos, true, true).unwrap();
                    if tick > 0 {
                        clock.advance(tick - 1).unwrap();
                        assert_eq!(clock.is_due(&due, true, true), Ok(false));
                    }
                    // A very coarse last tick may exceed the normalized
                    // range; that is observation overflow, never success.
                    if observed(tick, frequency) > u128::from(u64::MAX) {
                        assert_eq!(clock.advance(tick), Err(Error::Overflow));
                    } else {
                        clock.advance(tick).unwrap();
                        assert_eq!(clock.is_due(&due, true, true), Ok(true));
                    }
                }
                None => assert_eq!(
                    clock.due_at(nanos, true, true).unwrap_err(),
                    error(Error::Overflow)
                ),
            }
        }
    }
    let mut clock = domain(100, 3);
    let due = clock.due_after(1, true, true).unwrap();
    assert_eq!(clock.is_due(&due, true, true), Ok(false));
    clock.advance(101).unwrap();
    assert_eq!(clock.is_due(&due, true, true), Ok(true));
}

#[test]
fn custom_large_intermediates_and_raw_limits() {
    assert_eq!(ClockSource::custom(0, 0).unwrap_err(), Error::Range);
    for (origin, frequency, tick) in [
        (0, u64::MAX, u64::MAX),
        (0, 1_000_000_000, u64::MAX),
        (u64::MAX - 1, u64::MAX, u64::MAX),
        (u64::MAX, 1, u64::MAX),
    ] {
        let mut clock = domain(origin, frequency);
        assert_eq!(
            u128::from(clock.advance(tick).unwrap()),
            observed(tick - origin, frequency)
        );
    }
    let clock = domain(0, u64::MAX);
    assert!(clock.due_at(1_000_000_000, true, true).is_ok());
    assert_eq!(
        clock.due_at(1_000_000_001, true, true).unwrap_err(),
        error(Error::Overflow)
    );
    let clock = domain(u64::MAX - 1, 1_000_000_000);
    assert!(clock.due_at(1, true, true).is_ok());
    assert_eq!(
        clock.due_at(2, true, true).unwrap_err(),
        error(Error::Overflow)
    );
    let mut clock = domain(u64::MAX, 1);
    assert!(clock.due_at(0, true, true).is_ok());
    assert_eq!(
        clock.due_at(1, true, true).unwrap_err(),
        error(Error::Overflow)
    );
    assert_eq!(clock.advance(u64::MAX - 1), Err(Error::ClockRollback));
}

#[test]
fn observation_overflow_is_sticky_but_due_overflow_is_not() {
    let mut clock = domain(0, 1);
    let limit = u64::MAX / 1_000_000_000;
    assert_eq!(
        u128::from(clock.advance(limit).unwrap()),
        observed(limit, 1)
    );
    assert_eq!(clock.advance(limit + 1), Err(Error::Overflow));
    assert_eq!(clock.advance(limit), Err(Error::Overflow));
    assert_eq!(clock.provider_failed(), Error::Overflow);
    let mut clock = domain(0, 1_000_000_000);
    clock.advance(u64::MAX).unwrap();
    assert_eq!(
        clock.due_after(1, true, true).unwrap_err(),
        error(Error::Overflow)
    );
    assert!(clock.monotonic_now(true, true).is_ok());
    assert!(clock.due_after(0, true, true).is_ok());
}

#[test]
fn rollback_poison_is_sticky_for_every_operation() {
    let mut clock = domain(100, 1000);
    clock.advance(135).unwrap();
    let value = clock.monotonic_now(true, true).unwrap();
    let due = clock.due_after(1, true, true).unwrap();
    assert_eq!(clock.advance(134), Err(Error::ClockRollback));
    assert_eq!(clock.advance(136), Err(Error::ClockRollback));
    assert_eq!(clock.provider_failed(), Error::ClockRollback);
    assert_eq!(
        clock.monotonic_now(true, true).unwrap_err(),
        error(Error::ClockRollback)
    );
    assert_eq!(
        clock.elapsed(reference(&value), reference(&value), true, true),
        Err(error(Error::ClockRollback))
    );
    assert_eq!(
        clock.due_at(0, true, true).unwrap_err(),
        error(Error::ClockRollback)
    );
    assert_eq!(
        clock.due_after(0, true, true).unwrap_err(),
        error(Error::ClockRollback)
    );
    assert_eq!(
        clock.is_due(&due, true, true),
        Err(error(Error::ClockRollback))
    );
}

#[test]
fn payload_shape_range_witness_roundtrip_and_future_order() {
    let mut clock = domain(u64::MAX - 10, 1_000_000_000);
    let now = clock.monotonic_now(true, true).unwrap();
    let cloned = now.clone();
    assert_eq!(
        clock.elapsed(reference(&now), reference(&cloned), true, true),
        Ok(0)
    );
    let future = payload(&clock, 10);
    assert_eq!(
        clock.elapsed(reference(&now), reference(&future), true, true),
        Ok(10)
    );
    assert_eq!(
        clock.elapsed(reference(&future), reference(&now), true, true),
        Err(error(Error::Order))
    );
    for length in [0, 7, 9, 16] {
        let bad = clock
            .clock
            .issuer
            .issue(clock.witness().unwrap(), Rc::from(vec![0; length]));
        assert_eq!(
            clock.elapsed(reference(&bad), reference(&now), false, false),
            Err(Failure::Fault)
        );
        assert_eq!(
            clock.elapsed(reference(&now), reference(&bad), false, false),
            Err(Failure::Fault)
        );
    }
    let out_of_range = payload(&clock, 11);
    assert_eq!(
        clock.elapsed(reference(&out_of_range), reference(&now), false, false),
        Err(Failure::Fault)
    );
    let wrong = clock
        .clock
        .issuer
        .issue(&witness("Other"), Rc::from(0_u64.to_le_bytes()));
    assert_eq!(
        clock.elapsed(reference(&wrong), reference(&now), false, false),
        Err(Failure::Fault)
    );
    let wrong_session =
        domain(0, 1_000_000_000).monotonic_now(true, true).unwrap();
    assert_eq!(
        clock.elapsed(reference(&wrong_session), reference(&now), true, true),
        Err(Failure::Fault)
    );
}

#[test]
fn identical_payloads_in_distinct_domains_are_not_interchangeable() {
    let ty = witness("Instant");
    let mut first =
        ClockDomain::new(ClockSource::custom(0, 1000).unwrap(), ty.clone());
    let mut second =
        ClockDomain::new(ClockSource::custom(0, 1000).unwrap(), ty);
    let a = first.monotonic_now(true, true).unwrap();
    let b = second.monotonic_now(true, true).unwrap();
    assert_eq!(reference(&a).key(), reference(&b).key());
    for (start, end) in [(&a, &b), (&b, &a), (&b, &b)] {
        assert_eq!(
            first.elapsed(reference(start), reference(end), false, false),
            Err(error(Error::Domain))
        );
    }
    first.retire();
    assert_eq!(
        first.elapsed(reference(&a), reference(&a), true, true),
        Err(error(Error::Retired))
    );
    assert_eq!(
        second.elapsed(reference(&a), reference(&a), true, true),
        Err(error(Error::Domain))
    );
    let due = second.due_at(0, true, true).unwrap();
    assert_eq!(first.is_due(&due, false, false), Err(error(Error::Domain)));
}

#[test]
fn every_pair_of_elapsed_failures_obeys_precedence() {
    let expected = [
        Failure::Fault,
        error(Error::Domain),
        error(Error::Denied),
        error(Error::Retired),
        error(Error::Provider),
        error(Error::Unavailable),
        error(Error::Order),
    ];
    let mut rows = 0;
    for earlier in 0..expected.len() {
        for later in earlier + 1..expected.len() {
            let active = |condition| earlier == condition || later == condition;
            let mut clock = domain(0, 1_000_000_000);
            let start = payload(&clock, 10);
            let end = payload(&clock, if active(6) { 5 } else { 10 });
            let mut end_ref = reference(&end).clone();
            if active(1) {
                end_ref =
                    reference(&ResourceDomain::new().issue(
                        clock.witness().unwrap(),
                        Rc::from(end_ref.key()),
                    ))
                    .clone();
            }
            if active(0) {
                end_ref = reference(
                    &end_ref
                        .domain()
                        .issue(clock.witness().unwrap(), Rc::from(&b"bad"[..])),
                )
                .clone();
            }
            if active(4) {
                clock.provider_failed();
            }
            if active(3) {
                clock.retire();
            }
            assert_eq!(
                clock.elapsed(
                    reference(&start),
                    &end_ref,
                    !active(2),
                    !active(5)
                ),
                Err(expected[earlier]),
                "pair {earlier}, {later}"
            );
            rows += 1;
        }
    }
    assert_eq!(rows, 21);
}

#[test]
fn all_operation_gates_retirement_and_unavailability() {
    let mut clock = domain(0, 1_000_000_000);
    let value = clock.monotonic_now(true, true).unwrap();
    let due = clock.due_at(0, true, true).unwrap();
    for stage in 0..3 {
        if stage == 1 {
            clock.provider_failed();
        }
        if stage == 2 {
            clock.retire();
        }
        for granted in [true, false] {
            let expected = if granted {
                match stage {
                    0 => Error::Unavailable,
                    1 => Error::Provider,
                    _ => Error::Retired,
                }
            } else {
                Error::Denied
            };
            assert_eq!(
                clock.monotonic_now(granted, false).unwrap_err(),
                error(expected)
            );
            assert_eq!(
                clock.elapsed(
                    reference(&value),
                    reference(&value),
                    granted,
                    false
                ),
                Err(error(expected))
            );
            assert_eq!(
                clock.due_at(u64::MAX, granted, false).unwrap_err(),
                error(expected)
            );
            assert_eq!(
                clock.due_after(u64::MAX, granted, false).unwrap_err(),
                error(expected)
            );
            assert_eq!(
                clock.is_due(&due, granted, false),
                Err(error(expected))
            );
        }
    }
    assert_eq!(clock.advance(1), Err(Error::Retired));
    assert_eq!(clock.provider_failed(), Error::Retired);
}

#[test]
fn standard_checked_samples_and_due_share_one_origin() {
    let mut source = ClockSource::standard();
    let Mode::Standard { origin, .. } = source.mode else {
        unreachable!()
    };
    let next = origin.checked_add(Duration::from_nanos(35)).unwrap();
    assert_eq!(source.sample_standard(next), Ok(35));
    assert_eq!(source.sample_standard(next), Ok(35));
    assert!(source.representable(u64::MAX).is_ok());
    assert_eq!(
        source.sample_standard(origin + Duration::from_nanos(34)),
        Err(Error::ClockRollback)
    );
    assert_eq!(source.sample_standard(next), Err(Error::ClockRollback));
    let mut clock =
        ClockDomain::new(ClockSource::standard(), witness("Instant"));
    let due = clock.due_after(0, true, true).unwrap();
    assert_eq!(clock.is_due(&due, true, true), Ok(true));
    let before = clock.monotonic_now(true, true).unwrap();
    let after = clock.monotonic_now(true, true).unwrap();
    assert!(clock
        .elapsed(reference(&before), reference(&after), true, true)
        .is_ok());
}

#[test]
fn standard_before_origin_and_observation_overflow_poison() {
    let mut source = ClockSource::standard();
    let Mode::Standard { origin, .. } = source.mode else {
        unreachable!()
    };
    assert_eq!(
        source.sample_standard(
            origin.checked_sub(Duration::from_nanos(1)).unwrap()
        ),
        Err(Error::ClockRollback)
    );
    let mut source = ClockSource::standard();
    let Mode::Standard { origin, .. } = source.mode else {
        unreachable!()
    };
    assert_eq!(
        source.sample_standard(
            origin.checked_add(Duration::from_nanos(u64::MAX)).unwrap()
        ),
        Ok(u64::MAX)
    );
    let over = origin
        .checked_add(Duration::new(u64::MAX / 1_000_000_000 + 1, 0))
        .unwrap();
    assert_eq!(source.sample_standard(over), Err(Error::Overflow));
    assert_eq!(source.sample_standard(origin), Err(Error::Overflow));
    assert_eq!(source.provider_failed(), Error::Overflow);
}

#[test]
fn denied_or_unavailable_standard_operations_do_not_sample() {
    let mut source = ClockSource::standard();
    let Mode::Standard { origin, .. } = source.mode else {
        unreachable!()
    };
    source
        .sample_standard(origin.checked_add(Duration::from_secs(60)).unwrap())
        .unwrap();
    let mut clock = ClockDomain::new(source, witness("Instant"));
    let value = payload(&clock, 0);
    assert_eq!(
        clock.monotonic_now(false, true).unwrap_err(),
        error(Error::Denied)
    );
    assert_eq!(
        clock.monotonic_now(true, false).unwrap_err(),
        error(Error::Unavailable)
    );
    assert_eq!(
        clock.due_after(0, false, true).unwrap_err(),
        error(Error::Denied)
    );
    assert_eq!(
        clock.elapsed(reference(&value), reference(&value), true, true),
        Ok(0)
    );
    assert_eq!(clock.clock.native.lock().source.poison, None);
    assert_eq!(
        clock.monotonic_now(true, true).unwrap_err(),
        error(Error::ClockRollback)
    );
}

#[test]
fn a_deadline_only_domain_waits_but_issues_no_instant() {
    let mut clock = ClockDomain::deadlines(ClockSource::standard());
    assert_eq!(clock.monotonic_now(true, true), Err(Failure::Fault));
    assert_eq!(
        clock.due_after(1, false, true).unwrap_err(),
        error(Error::Denied)
    );
    let due = clock.due_after(1_000, true, true).unwrap();
    std::thread::sleep(Duration::from_micros(1));
    assert_eq!(clock.is_due(&due, true, true), Ok(true));
    assert_eq!(
        clock.due_after(u64::MAX, true, true).unwrap_err(),
        error(Error::Overflow)
    );
}
