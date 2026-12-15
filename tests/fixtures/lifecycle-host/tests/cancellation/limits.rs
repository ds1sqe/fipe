//! Local and global capacity, I/O reservations, view bounds and copy charges.

use super::*;

#[test]
fn two_scopes_share_global_backing_limits_and_snapshots_keep_their_own_charge()
{
    let h = &mut Host::with_limits(
        Limits::default().with(Dimension::BackingBytes, 5),
    )
    .unwrap();
    let first = h.scope(Limits::default()).unwrap();
    let second = h.scope(Limits::default()).unwrap();
    let buffer = first.buffer(h, b"abcde").unwrap();
    assert_eq!(
        second.buffer(h, b"x").err(),
        Some(Refusal::Budget(Dimension::BackingBytes))
    );
    let alias = buffer.clone();
    let snapshot = buffer.snapshot().unwrap();
    assert_eq!(&*snapshot, b"abcde");
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 5);
    drop(buffer);
    drop(first);
    assert_eq!(h.accounting().unwrap().used(Dimension::BackingBytes), 5);
    drop(alias);
    assert_eq!(h.accounting().unwrap().used(Dimension::BackingBytes), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 5);
    drop(snapshot);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopiedBytes), 5);
}
#[test]
fn default_profile_and_independent_descriptor_capacity_refuse_before_retention()
{
    assert_eq!(
        Host::default().scope(Limits::default()).err(),
        Some(Refusal::Profile)
    );
    for (dimension, amount) in [
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 5),
        (Dimension::Views, 1),
        (Dimension::CopyBytes, 5),
        (Dimension::CopiedBytes, 5),
    ] {
        let mut h =
            Host::with_limits(Limits::default().with(dimension, amount))
                .unwrap();
        let buffer = h.buffer(b"abcde").unwrap();
        h.register_view("view", &buffer, 1, 3).unwrap();
        let snapshot = buffer.snapshot().unwrap();
        assert_eq!(&*snapshot, b"abcde");
        let mut limited =
            Host::with_limits(Limits::default().with(dimension, amount - 1))
                .unwrap();
        match dimension {
            Dimension::Backings | Dimension::BackingBytes => assert_eq!(
                limited.buffer(b"abcde").err(),
                Some(Refusal::Budget(dimension))
            ),
            Dimension::Views => {
                let b = limited.buffer(b"abcde").unwrap();
                assert_eq!(
                    limited.register_view("view", &b, 1, 3),
                    Err(Refusal::Budget(dimension))
                );
            }
            _ => {
                let b = limited.buffer(b"abcde").unwrap();
                assert_eq!(
                    b.snapshot().err(),
                    Some(Refusal::Budget(dimension))
                );
            }
        }
    }
}

#[test]
fn independent_io_reservations_precede_effect_and_exact_boundary_succeeds() {
    use std::io::Read;
    for (dimension, exact) in [
        (Dimension::PhysicalJobs, 1),
        (Dimension::InFlightBytes, 3),
        (Dimension::InputBytes, 3),
        (Dimension::OutputBytes, 3),
        (Dimension::HandoffBytes, 3),
        (Dimension::CopyBytes, 6),
        (Dimension::CopiedBytes, 6),
    ] {
        for (ceiling, succeeds) in [(exact, true), (exact - 1, false)] {
            let mut c = Context::default();
            let mut h =
                Host::with_limits(Limits::default().with(dimension, ceiling))
                    .unwrap();
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let mut untouched = stream.try_clone().unwrap();
            h.register_stream("a", stream).unwrap();
            h.grant_start("a", true).unwrap();
            h.grant_observe(true);
            peer.write_all(b"abc").unwrap();
            let p = c
                .prepare("work.start_stream_read (work.stream \"a\")")
                .unwrap();
            let result = c.execute(&mut h, &p, None).unwrap().1;
            if succeeds {
                let Progress::Done(Ok(w)) = result else {
                    panic!("exact admission {dimension:?}")
                };
                assert_eq!(
                    h.outcome(&w).unwrap().outcome,
                    Some(WorkOutcome::Read(ReadOutcome::Text("abc".into())))
                );
            } else {
                let Progress::Done(Err(fault)) = result else {
                    panic!("one-less refusal {dimension:?}")
                };
                assert_eq!(
                    fault.reason,
                    fipe::value::Reason::Host(format!("Budget({dimension:?})"))
                );
                let mut bytes = [0; 3];
                assert_eq!(untouched.read(&mut bytes).unwrap(), 3);
                assert_eq!(&bytes, b"abc");
                assert_eq!(
                    h.accounting().unwrap().used(Dimension::InputBytes),
                    0
                );
                assert_eq!(h.physical(), 0);
            }
        }
    }
}
#[test]
fn cumulative_global_input_does_not_refill_on_scope_change_or_reset() {
    let mut c = Context::default();
    let mut h =
        Host::with_limits(Limits::default().with(Dimension::InputBytes, 3))
            .unwrap();
    let (mut scope, _, work, mut peer) = start(&mut c, &mut h);
    peer.write_all(b"abc").unwrap();
    h.drive();
    assert!(matches!(
        h.outcome(&work).unwrap().outcome,
        Some(WorkOutcome::Read(_))
    ));
    scope.close(&mut h).unwrap();
    c.reset(&mut h).unwrap();
    let (stream, mut peer) = UnixStream::pair().unwrap();
    h.register_stream("b", stream).unwrap();
    h.grant_start("b", true).unwrap();
    peer.write_all(b"def").unwrap();
    let mut new_scope = h.scope(Limits::default()).unwrap();
    let p = c
        .prepare("work.start_stream_read (work.stream \"b\")")
        .unwrap();
    let (task, _) = new_scope
        .execute(&mut c, &mut h, &p, None, OperationOptions::None)
        .unwrap();
    let TaskEnd::Fault { fault, .. } =
        finish(&mut new_scope, &mut h, &task).end
    else {
        panic!("global limit")
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Host("Budget(InputBytes)".into())
    );
    assert_eq!(h.accounting().unwrap().used(Dimension::InputBytes), 3);
}

#[test]
fn typed_payload_clones_keep_independent_copy_occupancy_after_reset() {
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (mut scope, _, work, mut peer) = start(&mut c, &mut h);
    peer.write_all(b"abc").unwrap();
    h.drive();
    let report = h.outcome(&work).unwrap();
    let native = report.physical_read().unwrap().clone();
    let text = report.outcome.clone().unwrap();
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 6);
    scope.close(&mut h).unwrap();
    c.reset(&mut h).unwrap();
    drop(scope);
    drop(report);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 6);
    drop(native);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 3);
    drop(text);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopyBytes), 0);
    assert_eq!(h.accounting().unwrap().used(Dimension::CopiedBytes), 6);
}
#[test]
fn local_and_global_tasks_and_delivery_budgets_are_independent() {
    for local in [false, true] {
        let restricted = Limits::default().with(Dimension::Tasks, 1);
        let mut h = Host::with_limits(if local {
            Limits::default()
        } else {
            restricted.clone()
        })
        .unwrap();
        let mut c = Context::default();
        let mut scope = h
            .scope(if local { restricted } else { Limits::default() })
            .unwrap();
        let p = c.prepare("7").unwrap();
        let (task, _) = scope
            .execute(&mut c, &mut h, &p, None, OperationOptions::None)
            .unwrap();
        assert_eq!(
            scope
                .execute(&mut c, &mut h, &p, None, OperationOptions::None)
                .err(),
            Some(Refusal::Budget(Dimension::Tasks))
        );
        assert_eq!(value(finish(&mut scope, &mut h, &task)), Value::Int(7));
    }
    for ceiling in [3, 2] {
        let mut c = Context::default();
        let mut h = Host::with_limits(
            Limits::default().with(Dimension::DeliveryBytes, ceiling),
        )
        .unwrap();
        let (_scope, _, work, mut peer) = start(&mut c, &mut h);
        peer.write_all(b"abc").unwrap();
        h.drive();
        let p = c.prepare("work.wait").unwrap();
        let result = c.execute(&mut h, &p, Some(work.clone())).unwrap().1;
        if ceiling == 3 {
            assert!(
                matches!(result, Progress::Done(Ok(v)) if v == Value::text("abc"))
            );
            assert_eq!(h.status(&work).unwrap().deliveries, 1);
        } else {
            assert!(
                matches!(result, Progress::Done(Err(Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "Budget(DeliveryBytes)")
            );
            assert_eq!(h.status(&work).unwrap().deliveries, 0);
        }
        assert!(matches!(
            h.outcome(&work).unwrap().outcome,
            Some(WorkOutcome::Read(_))
        ));
    }
}
#[test]
fn malformed_views_cannot_gain_authority_and_range_and_cross_host_refusals_do_not_retain(
) {
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let other = Host::with_limits(Limits::default()).unwrap();
    let b = h.buffer(b"!abc?").unwrap();
    assert_eq!(h.register_view("zero", &b, 0, 0), Err(Refusal::Range));
    assert_eq!(h.register_view("four", &b, 0, 4), Err(Refusal::Range));
    assert_eq!(
        h.register_view("overflow", &b, usize::MAX, 3),
        Err(Refusal::Range)
    );
    assert_eq!(
        h.register_view("foreign", &other.buffer(b"abc").unwrap(), 0, 3),
        Err(Refusal::Issuer)
    );
    assert_eq!(h.accounting().unwrap().used(Dimension::Views), 0);
    h.register_view("valid", &b, 1, 3).unwrap();
    let mut c = Context::default();
    let p = c.prepare("work.view \"valid\"").unwrap();
    assert!(
        matches!(c.execute(&mut h, &p, None).unwrap().1, Progress::Done(Err(Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "Grant")
    );
    h.grant_view("valid", true).unwrap();
    let Progress::Done(Ok(original)) = c.execute(&mut h, &p, None).unwrap().1
    else {
        panic!("checked View")
    };
    let mut fresh = Context::default();
    let p = fresh
        .prepare("{ v => work.start_read_into (work.file \"a\") v }")
        .unwrap();
    assert_eq!(
        fresh.execute(&mut h, &p, Some(original)).err(),
        Some(Refusal::Context)
    );
    assert_eq!(h.physical(), 0);
}

#[test]
fn each_local_io_dimension_refuses_independently_with_generous_global_limits() {
    use std::io::Read;
    for (dimension, exact) in [
        (Dimension::PhysicalJobs, 1),
        (Dimension::InFlightBytes, 3),
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 3),
        (Dimension::InputBytes, 3),
        (Dimension::OutputBytes, 3),
        (Dimension::HandoffBytes, 3),
        (Dimension::CopyBytes, 6),
        (Dimension::CopiedBytes, 6),
    ] {
        for ceiling in [exact, exact - 1] {
            let mut c = Context::default();
            let mut h = Host::with_limits(Limits::default()).unwrap();
            h.grant_observe(true);
            let (stream, mut peer) = UnixStream::pair().unwrap();
            let mut untouched = stream.try_clone().unwrap();
            h.register_stream("local", stream).unwrap();
            h.grant_start("local", true).unwrap();
            peer.write_all(b"abc").unwrap();
            let mut scope =
                h.scope(Limits::default().with(dimension, ceiling)).unwrap();
            let p = c
                .prepare("work.start_stream_read (work.stream \"local\")")
                .unwrap();
            let (task, _) = scope
                .execute(&mut c, &mut h, &p, None, OperationOptions::None)
                .unwrap();
            let report = finish(&mut scope, &mut h, &task);
            if ceiling == exact {
                let work = value(report);
                assert!(matches!(
                    h.outcome(&work).unwrap().outcome,
                    Some(WorkOutcome::Read(_))
                ));
            } else {
                assert!(
                    matches!(report.end, TaskEnd::Fault { fault: Fault { reason: fipe::value::Reason::Host(message), .. }, .. } if message == format!("Budget({dimension:?})"))
                );
                let mut bytes = [0; 3];
                assert_eq!(untouched.read(&mut bytes).unwrap(), 3);
                assert_eq!(&bytes, b"abc");
                assert_eq!(
                    h.accounting().unwrap().used(Dimension::InputBytes),
                    0
                );
            }
        }
    }
}
#[test]
fn local_view_snapshot_and_delivery_reservations_do_not_borrow_global_capacity()
{
    for (dimension, exact) in [
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 5),
        (Dimension::Views, 1),
        (Dimension::CopyBytes, 5),
        (Dimension::CopiedBytes, 5),
    ] {
        for ceiling in [exact, exact - 1] {
            let mut h = Host::with_limits(Limits::default()).unwrap();
            let scope =
                h.scope(Limits::default().with(dimension, ceiling)).unwrap();
            let buffer = scope.buffer(&h, b"abcde");
            if matches!(
                dimension,
                Dimension::Backings | Dimension::BackingBytes
            ) && ceiling != exact
            {
                assert_eq!(buffer.err(), Some(Refusal::Budget(dimension)));
                continue;
            }
            let buffer = buffer.unwrap();
            let view = scope.register_view(&mut h, "v", &buffer, 1, 3);
            if dimension == Dimension::Views && ceiling != exact {
                assert_eq!(view, Err(Refusal::Budget(dimension)));
                continue;
            }
            view.unwrap();
            let snapshot = buffer.snapshot();
            if matches!(
                dimension,
                Dimension::CopyBytes | Dimension::CopiedBytes
            ) && ceiling != exact
            {
                assert_eq!(snapshot.err(), Some(Refusal::Budget(dimension)));
            } else {
                assert_eq!(&*snapshot.unwrap(), b"abcde");
            }
        }
    }
    let mut c = Context::default();
    let mut h = Host::with_limits(Limits::default()).unwrap();
    let (_owner, _, work, mut peer) = start(&mut c, &mut h);
    peer.write_all(b"abc").unwrap();
    h.drive();
    let p = c.prepare("work.wait").unwrap();
    let mut scope = h
        .scope(Limits::default().with(Dimension::DeliveryBytes, 2))
        .unwrap();
    let (task, _) = scope
        .execute(
            &mut c,
            &mut h,
            &p,
            Some(work.clone()),
            OperationOptions::None,
        )
        .unwrap();
    assert!(
        matches!(finish(&mut scope, &mut h, &task).end, TaskEnd::Fault { fault: Fault { reason: fipe::value::Reason::Host(message), .. }, .. } if message == "Budget(DeliveryBytes)")
    );
    assert!(matches!(
        h.outcome(&work).unwrap().outcome,
        Some(WorkOutcome::Read(_))
    ));
    assert_eq!(
        h.accounting().unwrap().committed(Dimension::DeliveryBytes),
        0
    );
}
