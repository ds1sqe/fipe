use super::super::metadata::SchemaPayload;
use super::super::registry::Registry;
use super::super::*;
use super::support::*;
use crate::work::{Context, Host};
use std::{mem::size_of, sync::atomic::Ordering};

#[test]
fn every_provider_dimension_and_ancillary_ceiling_has_exact_and_refused_admission(
) {
    for (dimension, max) in [
        (Dimension::Backings, 1),
        (Dimension::BackingBytes, 16),
        (Dimension::Views, 44),
        (Dimension::CopyBytes, 1024),
        (Dimension::CopiedBytes, 1024),
    ] {
        assert!(DataLimits::default().with(dimension, max).is_ok());
        assert!(DataLimits::default().with(dimension, 0).is_ok());
        assert_eq!(
            DataLimits::default()
                .with(dimension, max + 1)
                .err()
                .map(|_| DataError::Profile),
            Some(DataError::Profile)
        );
        assert!(DataLimits::default()
            .with(dimension, 0)
            .unwrap()
            .with(dimension, 1)
            .is_err());
    }
    for dimension in [
        Dimension::Tasks,
        Dimension::PhysicalJobs,
        Dimension::InputBytes,
        Dimension::OutputBytes,
        Dimension::HandoffBytes,
        Dimension::DeliveryBytes,
        Dimension::InFlightBytes,
        Dimension::NativeWrittenBytes,
        Dimension::Requests,
    ] {
        assert!(DataLimits::default().with(dimension, 0).is_err());
    }
    assert!(DataLimits::default().attachments(12).is_err());
    assert!(DataLimits::default().bindings(5).is_err());
    assert!(DataLimits::default().fields(5).is_err());
    assert!(DataLimits::default().schemas(5).is_err());
    assert!(DataLimits::default().observations(5).is_err());
    assert!(DataLimits::default().observation_bytes(257).is_err());
    for (dimension, cap) in [
        (Dimension::Backings, 0),
        (Dimension::BackingBytes, 0),
        (Dimension::BackingBytes, 15),
    ] {
        assert_eq!(
            SharedRecord::new(
                [0, 7],
                DataLimits::default().with(dimension, cap).unwrap()
            )
            .err(),
            Some(DataError::Budget(dimension))
        );
    }
    for max in [0, 1, 10, 11] {
        let p = SharedRecord::new(
            [0, 7],
            DataLimits::default().attachments(max).unwrap(),
        )
        .unwrap();
        for _ in 0..max {
            drop(p.attach(DataGrants::default()).unwrap());
        }
        assert_eq!(
            p.attach(full()).err().map(|_| DataError::Profile),
            Some(DataError::Profile)
        );
        assert_eq!(p.status().unwrap().lifetime_attachments(), max);
    }
    for limits in [
        DataLimits::default().fields(0).unwrap(),
        DataLimits::default().with(Dimension::Views, 0).unwrap(),
    ] {
        let (p, _, mut c, mut h) = setup(limits);
        let before = p.status().unwrap();
        refusal(
            {
                let q = c
                    .prepare("data.field (data.record \"r\") \"counter\"")
                    .unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Budget(Views)",
        );
        assert_eq!(p.status().unwrap(), before);
    }
    for cap in [1, 3, 4] {
        let (p, _, mut c, mut h) =
            setup(DataLimits::default().fields(cap).unwrap());
        for _ in 0..cap {
            run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
        }
        let before = p.status().unwrap();
        refusal(
            {
                let q = c
                    .prepare("data.field (data.record \"r\") \"counter\"")
                    .unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Budget(Views)",
        );
        assert_eq!(p.status().unwrap(), before);
        c.reset(&mut h).unwrap();
        assert_eq!(p.status().unwrap().accounting().live(Dimension::Views), 0);
        run(&mut c, &mut h, "data.field (data.record \"r\") \"counter\"");
    }
    let p =
        SharedRecord::new([0, 7], DataLimits::default().bindings(0).unwrap())
            .unwrap();
    let (a, _) = p.attach(full()).unwrap();
    let mut h = Host::default();
    assert_eq!(h.register_data("r", a), Err(DataError::Profile));
    assert_eq!(p.status().unwrap().lifetime_attachments(), 1);
    println!("native applicable dimensions exact/zero/one-less; immutable ancillary maxima; lifetime attachments never refunded");
}
#[test]
fn host_hard_tables_and_per_provider_tightenings_do_not_restrict_other_providers(
) {
    let a = SharedRecord::new(
        [2, 7],
        DataLimits::default()
            .bindings(1)
            .unwrap()
            .fields(1)
            .unwrap()
            .schemas(1)
            .unwrap(),
    )
    .unwrap();
    let b = SharedRecord::new([5, 9], DataLimits::default()).unwrap();
    let mut h = Host::default();
    let mut c = Context::default();
    h.register_data("a", a.attach(full()).unwrap().0).unwrap();
    assert_eq!(
        h.register_data("a2", a.attach(full()).unwrap().0),
        Err(DataError::Profile)
    );
    for name in ["b", "b2", "b3"] {
        h.register_data(name, b.attach(full()).unwrap().0).unwrap();
    }
    assert_eq!(
        h.register_data("b4", b.attach(full()).unwrap().0),
        Err(DataError::Profile)
    );
    run(&mut c, &mut h, "data.field (data.record \"a\") \"counter\"");
    refusal(
        {
            let q =
                c.prepare("data.field (data.record \"a\") \"tag\"").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Budget(Views)",
    );
    for _ in 0..3 {
        run(&mut c, &mut h, "data.field (data.record \"b\") \"counter\"");
    }
    refusal(
        {
            let q =
                c.prepare("data.field (data.record \"b\") \"tag\"").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Budget(Views)",
    );
    run(&mut c, &mut h, "data.schema (data.record \"a\")");
    refusal(
        {
            let q = c.prepare("data.schema (data.record \"a\")").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Profile",
    );
    for _ in 0..3 {
        run(&mut c, &mut h, "data.schema (data.record \"b\")");
    }
    refusal(
        {
            let q = c.prepare("data.schema (data.record \"b\")").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Profile",
    );
    assert_eq!(a.status().unwrap().accounting().live(Dimension::Views), 1);
    assert_eq!(b.status().unwrap().accounting().live(Dimension::Views), 3);
    let (replacement, _) = b.attach(full()).unwrap();
    assert_eq!(h.replace_data("a", replacement), Ok(()));
    assert_eq!(a.status().unwrap().accounting().live(Dimension::Views), 0);
    assert_eq!(b.status().unwrap().accounting().live(Dimension::Views), 3);
    c.reset(&mut h).unwrap();
    assert_eq!(b.status().unwrap().accounting().live(Dimension::Views), 0);
}
#[test]
fn aggregate_views44_is_real_across_eleven_hosts_not_a_fifth_local_slot() {
    for cap in [43, 44] {
        let p = SharedRecord::new(
            [0, 7],
            DataLimits::default().with(Dimension::Views, cap).unwrap(),
        )
        .unwrap();
        let mut hosts = vec![];
        for i in 0..11 {
            let mut c = Context::default();
            let mut h = Host::default();
            h.register_data("r", p.attach(full()).unwrap().0).unwrap();
            for j in 0..4 {
                let checked = c
                    .prepare("data.field (data.record \"r\") \"counter\"")
                    .unwrap();
                let progress = c.execute(&mut h, &checked, None).unwrap().1;
                if i == 10 && j == 3 && cap == 43 {
                    refusal(progress, "Budget(Views)");
                } else {
                    value(progress);
                }
            }
            hosts.push((c, h));
        }
        assert_eq!(
            p.status().unwrap().accounting().live(Dimension::Views),
            cap
        );
        drop(hosts);
        assert_eq!(p.status().unwrap().accounting().live(Dimension::Views), 0);
    }
}
#[test]
fn schema_payload_exact_live_cumulative_count_and_clone_admission() {
    let m = size_of::<SchemaPayload>();
    assert!(m <= 256);
    for limits in [
        DataLimits::default().schemas(0).unwrap(),
        DataLimits::default().observations(0).unwrap(),
        DataLimits::default().observation_bytes(0).unwrap(),
        DataLimits::default().observation_bytes(m - 1).unwrap(),
    ] {
        let (p, _, mut c, mut h) = setup(limits);
        let before = p.status().unwrap();
        refusal(
            {
                let q = c.prepare("data.schema (data.record \"r\")").unwrap();
                c.execute(&mut h, &q, None).unwrap().1
            },
            "Profile",
        );
        assert_eq!(p.status().unwrap(), before);
    }
    for dimension in [Dimension::CopyBytes, Dimension::CopiedBytes] {
        for cap in [0, m - 1] {
            let (p, _, mut c, mut h) = setup(
                DataLimits::default().with(dimension, cap as u64).unwrap(),
            );
            let before = p.status().unwrap();
            refusal(
                {
                    let q =
                        c.prepare("data.schema (data.record \"r\")").unwrap();
                    c.execute(&mut h, &q, None).unwrap().1
                },
                &format!("Budget({dimension:?})"),
            );
            assert_eq!(p.status().unwrap(), before);
            assert_eq!(p.0.observations.load(Ordering::Relaxed), 0);
        }
    }
    let (p, _, mut c, mut h) = setup(
        DataLimits::default()
            .observation_bytes(m)
            .unwrap()
            .observations(1)
            .unwrap()
            .with(Dimension::CopyBytes, m as u64)
            .unwrap(),
    );
    let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    let observation = h.data_schema(&schema).unwrap();
    let clone = observation.clone();
    let before = p.status().unwrap();
    assert!(h.data_schema(&schema).is_ok());
    assert_eq!(p.status().unwrap(), before);
    c.reset(&mut h).unwrap();
    refusal(
        {
            let q = c.prepare("data.schema (data.record \"r\")").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Profile",
    );
    drop(observation);
    assert_eq!(
        p.status().unwrap().accounting().live(Dimension::CopyBytes),
        m as u64
    );
    drop(clone);
    let _ = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    assert_eq!(
        p.status()
            .unwrap()
            .accounting()
            .committed(Dimension::CopiedBytes),
        2 * m as u64
    );
    let (p, _, mut c, mut h) = setup(
        DataLimits::default()
            .with(Dimension::CopiedBytes, m as u64)
            .unwrap(),
    );
    run(&mut c, &mut h, "data.schema (data.record \"r\")");
    c.reset(&mut h).unwrap();
    assert_eq!(
        p.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
    let before = p.status().unwrap();
    refusal(
        {
            let q = c.prepare("data.schema (data.record \"r\")").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Budget(CopiedBytes)",
    );
    assert_eq!(p.status().unwrap(), before);
    let (p, _, mut c, mut h) = setup(
        DataLimits::default()
            .with(Dimension::CopyBytes, m as u64)
            .unwrap(),
    );
    let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
    let observation = h.data_schema(&schema).unwrap();
    c.reset(&mut h).unwrap();
    let before = p.status().unwrap();
    refusal(
        {
            let q = c.prepare("data.schema (data.record \"r\")").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Budget(CopyBytes)",
    );
    assert_eq!(p.status().unwrap(), before);
    drop(observation);
    let (p, _, mut c, mut h) = setup(DataLimits::default());
    let mut observations = vec![];
    for _ in 0..4 {
        let schema = run(&mut c, &mut h, "data.schema (data.record \"r\")");
        observations.push(h.data_schema(&schema).unwrap());
        c.reset(&mut h).unwrap();
    }
    assert_eq!(
        p.status().unwrap().accounting().live(Dimension::CopyBytes),
        4 * m as u64
    );
    refusal(
        {
            let q = c.prepare("data.schema (data.record \"r\")").unwrap();
            c.execute(&mut h, &q, None).unwrap().1
        },
        "Profile",
    );
    drop(observations);
    assert_eq!(
        p.status().unwrap().accounting().live(Dimension::CopyBytes),
        0
    );
    assert_eq!(
        p.status()
            .unwrap()
            .accounting()
            .committed(Dimension::CopiedBytes),
        4 * m as u64
    );
    println!("actual schema payload M={m}, exact/one-less/zero, four actual owners; clones/reset do not recopy/refund cumulative bytes");
}
#[test]
fn every_native_revision_success_counter_and_grant_epoch_refuses_exhaustion_before_effect(
) {
    for kind in 0..6 {
        let (p, _, mut c, mut h) = setup(DataLimits::default());
        {
            let mut s = p.lock().unwrap();
            match kind {
                0 => s.source = u64::MAX,
                1 => s.schema = u64::MAX,
                2 => s.data = u64::MAX,
                3 => s.reads = u64::MAX,
                4 => s.writes = u64::MAX,
                _ => s.adds = u64::MAX,
            }
        }
        let bytes = physical(&p);
        let before = p.status().unwrap();
        match kind {
            0 => assert_eq!(p.replace([9, 8]), Err(DataError::Exhausted)),
            1 => assert_eq!(
                p.reorder(FieldOrder::TagCounter),
                Err(DataError::Exhausted)
            ),
            _ => {
                let source = match kind {
                    2 | 4 => "data.set (data.record \"r\") 9",
                    3 => "data.get (data.record \"r\")",
                    _ => "data.fetch_add (data.record \"r\") 1",
                };
                let checked = c.prepare(source).unwrap();
                refusal(
                    c.execute(&mut h, &checked, None).unwrap().1,
                    "Exhausted",
                );
            }
        }
        assert_eq!(physical(&p), bytes);
        assert_eq!(p.status().unwrap(), before);
    }
    let (p, control, _c, _h) = setup(DataLimits::default());
    p.lock().unwrap().grants[0].epoch = u64::MAX;
    assert_eq!(control.set(full()), Ok(()));
    assert_eq!(
        control.set(DataGrants::default()),
        Err(DataError::Exhausted)
    );
    assert_eq!(p.lock().unwrap().grants[0].rights, full());
    let registry = Registry {
        generation: u64::MAX,
        ..Registry::default()
    };
    assert_eq!(registry.preflight_reset(), Err(DataError::Exhausted));
    assert_eq!(registry.generation, u64::MAX);
    let p = SharedRecord::new([0, 7], DataLimits::default()).unwrap();
    let mut registry = Registry::default();
    registry
        .register("r", p.attach(full()).unwrap().0, false)
        .unwrap();
    registry.bindings[0].revision = u64::MAX;
    assert_eq!(registry.preflight_reset(), Err(DataError::Exhausted));
    assert_eq!(registry.bindings[0].revision, u64::MAX);
}

#[test]
fn ancillary_tables_and_payload_counts_admit_exact_zero_and_one_less() {
    for cap in [0, 3, 4] {
        let p = SharedRecord::new(
            [0, 7],
            DataLimits::default().bindings(cap).unwrap(),
        )
        .unwrap();
        let mut h = Host::default();
        for index in 0..cap {
            h.register_data(&format!("r{index}"), p.attach(full()).unwrap().0)
                .unwrap();
        }
        assert_eq!(
            h.register_data("extra", p.attach(full()).unwrap().0),
            Err(DataError::Profile)
        );
        for observations in [false, true] {
            let limits = if observations {
                DataLimits::default().observations(cap).unwrap()
            } else {
                DataLimits::default().schemas(cap).unwrap()
            };
            let (p, _, mut c, mut h) = setup(limits);
            let mut held = vec![];
            for _ in 0..cap {
                let schema =
                    run(&mut c, &mut h, "data.schema (data.record \"r\")");
                held.push(h.data_schema(&schema).unwrap());
                if observations {
                    c.reset(&mut h).unwrap();
                }
            }
            let before = p.status().unwrap();
            let checked = c.prepare("data.schema (data.record \"r\")").unwrap();
            refusal(c.execute(&mut h, &checked, None).unwrap().1, "Profile");
            assert_eq!(p.status().unwrap(), before);
            assert_eq!(
                p.status().unwrap().accounting().live(Dimension::CopyBytes),
                (cap * size_of::<SchemaPayload>()) as u64
            );
            c.reset(&mut h).unwrap();
            drop(held);
            assert_eq!(
                p.status().unwrap().accounting().live(Dimension::CopyBytes),
                0
            );
        }
    }
}
