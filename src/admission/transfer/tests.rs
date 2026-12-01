#[test]
fn prepaid_layout_counters_leave_opaque_proof_observation_active() {
    let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
    meter
        .observe(|meter| {
            let before = meter.allocations.used.get();
            meter.node()?;
            meter.edges(10_000)?;
            meter.work(10_000)?;
            assert_eq!(meter.allocations.used.get(), before);
            assert!(meter.allocations.observing.get());
            let mut values = Vec::<u64>::new();
            meter.grow(&mut values, 10_000)?;
            assert_eq!(
                meter.allocations.used.get() - before,
                10_000 * core::mem::size_of::<u64>()
            );
            meter.run.nodes(1)?;
            assert!(
                meter.allocations.used.get()
                    > before + 10_000 * core::mem::size_of::<u64>()
            );
            Ok(())
        })
        .unwrap();
    assert!(!meter.allocations.observing.get());
}

#[test]
fn distinct_data_identity_work_scales_below_quadratic() {
    let work = |count| {
        let value = Value::seq(
            (0..count)
                .map(|index| Value::text(&alloc::format!("{index}")))
                .collect(),
        );
        freeze(&value, TransferLimits::default())
            .unwrap()
            .charges()
            .run
            .work
    };
    let small = work(1000);
    assert!(work(2000) < small * 3);
    assert!(work(10_000) < TransferLimits::default().run.work);
}

#[test]
fn data_aliases_pay_one_edge_per_occurrence_and_one_node_per_backing() {
    let value = Value::seq(alloc::vec![Value::text("same"); 1000]);
    let limits = TransferLimits {
        run: RunLimits {
            nodes: 2,
            edges: 1001,
            ..RunLimits::default()
        },
        ..TransferLimits::default()
    };
    let mut packet = freeze(&value, limits).unwrap();
    assert_eq!(packet.charges().run.nodes, 2);
    assert_eq!(packet.charges().run.edges, 1001);
    let limits = TransferLimits {
        run: RunLimits {
            work: 2010,
            ..limits.run
        },
        ..limits
    };
    assert_eq!(thaw(&mut packet, limits).unwrap(), value);
}

#[test]
fn numeric_data_exports_and_imports_enforce_value_invariants() {
    let small = Value::Big(Rc::new(BigInt {
        negative: false,
        magnitude: crate::token::Magnitude::parse("3", 10).unwrap(),
    }));
    assert!(matches!(
        freeze(&small, TransferLimits::default()),
        Err(TransferError::InvalidPacket { .. })
    ));
    for value in [Value::F32(f32::NAN), Value::F64(f64::INFINITY)] {
        assert!(matches!(
            freeze(&value, TransferLimits::default()),
            Err(TransferError::InvalidPacket { .. })
        ));
    }
    for value in [
        Value::F32(-0.0),
        Value::F32(f32::MAX),
        Value::F64(-0.0),
        Value::F64(f64::MAX),
    ] {
        let mut packet = freeze(&value, TransferLimits::default()).unwrap();
        let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
        let restored = thaw_data(&mut packet, &mut meter).unwrap();
        match (value, restored) {
            (Value::F32(a), Value::F32(b)) => {
                assert_eq!(a.to_bits(), b.to_bits());
            }
            (Value::F64(a), Value::F64(b)) => {
                assert_eq!(a.to_bits(), b.to_bits());
            }
            _ => panic!("float width changed"),
        }
    }
    let mut packet =
        freeze(&Value::F64(1.0), TransferLimits::default()).unwrap();
    packet.contents.data_mut().root =
        source::FrozenValue::F64(f64::NAN.to_bits());
    let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
    assert!(matches!(
        thaw_data(&mut packet, &mut meter),
        Err(TransferError::InvalidPacket { .. })
    ));
}

#[test]
fn transfer_allocation_observer_shares_explicit_layout_charges() {
    use super::*;
    let operation = |meter: &mut TransferMeter| {
        let mut scratch = Vec::<u64>::new();
        meter.grow(&mut scratch, 3)?;
        meter.observe(|meter| {
            meter.run.nodes(2)?;
            meter.run.edges(3)?;
            meter.run.work(5)?;
            Ok(())
        })?;
        assert!(!meter.allocations.observing.get());
        let before = meter.allocations.used.get();
        // An attached but inactive observer leaves the original run charges.
        meter.run.work(7)?;
        assert_eq!(meter.allocations.used.get(), before);
        Ok(())
    };
    let mut measured = TransferMeter::new(TransferLimits::default()).unwrap();
    operation(&mut measured).unwrap();
    let used = measured.finish();
    assert_eq!(used.run.work, 17);
    for less in [false, true] {
        let mut meter = TransferMeter::new(TransferLimits {
            allocations: used.allocations - usize::from(less),
            ..TransferLimits::default()
        })
        .unwrap();
        let result = operation(&mut meter);
        if less {
            assert!(matches!(
                result,
                Err(TransferError::LimitExceeded {
                    bound: TransferBound::Allocations,
                    ..
                })
            ));
        } else {
            result.unwrap();
            assert_eq!(meter.finish(), used);
        }
    }
    let mut overflow = TransferMeter::new(TransferLimits {
        allocations: usize::MAX,
        run: RunLimits {
            work: u64::MAX,
            ..RunLimits::default()
        },
        ..TransferLimits::default()
    })
    .unwrap();
    assert!(matches!(
        overflow.observe(|meter| Ok(meter.run.work(u64::MAX)?)),
        Err(TransferError::LimitExceeded {
            bound: TransferBound::Allocations,
            ..
        })
    ));
}
use super::*;

#[test]
fn retained_entry_drivers_handle_immediate_failure() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("io", "pub type resource File").unwrap();
    let mut session = super::super::CheckedSession::new(
        declarations.clone(),
        crate::check::Options::default(),
        super::super::Limits::default(),
        super::super::ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(Ok(report)) = session
        .line("use io\nkeep: io.File -> io.File = x => x\nf = n => n + 1\nf")
    else {
        panic!("checked callable")
    };
    let profile = Rc::new(
        Profile::<(), ()>::new(
            crate::infer::catalog::Interface::check(
                &declarations,
                &[],
                super::super::Limits::default(),
            )
            .unwrap(),
            Vec::new(),
            super::super::ProfileLimits::default(),
        )
        .unwrap(),
    );
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let mut machine = CheckedMachine::new(profile, None);
    let _ = machine
        .run(report.executable().unwrap(), RunLimits::default())
        .unwrap();
    let mut root = machine.retain_result().unwrap();
    let Value::Function(function) = &root.value else {
        panic!("function")
    };
    let mut function = (**function).clone();
    function.filled.push(Value::Int(7));
    root.value = Value::Function(Rc::new(function));
    // Resource-bearing tables charge runtime witness-copy fuel. Filling
    // the last spot avoids input admission and faults at entry itself.
    machine.set_budget(Some(0));
    assert!(matches!(
        machine.run_root(&root, None, RunLimits::default()).unwrap(),
        crate::embed::Outcome::Done(Err(_))
    ));
    machine.set_budget(None);
    assert!(matches!(
        machine.run_root(&root, None, RunLimits::default()).unwrap(),
        crate::embed::Outcome::Done(Ok(Value::Int(8)))
    ));
    machine
        .begin_root(&root, None, RunLimits::default())
        .unwrap();
    assert!(matches!(
        crate::admission::machine::run_installed(&mut machine.machine),
        crate::embed::Outcome::Done(Err(crate::vm::Fault {
            reason: crate::value::Reason::Host(_),
            ..
        }))
    ));
    assert!(matches!(
        machine.run_root(&root, None, RunLimits::default()).unwrap(),
        crate::embed::Outcome::Done(Ok(Value::Int(8)))
    ));
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "inclusive boundaries and recoverable retries cover eight independent quotas"
)]
fn import_data_quotas_are_inclusive_and_failure_keeps_packet() {
    let profile = Rc::new(
        Profile::<(), ()>::new(
            crate::infer::catalog::Interface::check(
                &crate::decl::Declarations::new(),
                &[],
                super::super::Limits::default(),
            )
            .unwrap(),
            Vec::new(),
            super::super::ProfileLimits::default(),
        )
        .unwrap(),
    );
    let value = Value::seq(alloc::vec![
        Value::text("λ\0"),
        Value::Tuple(Rc::new(alloc::vec![Value::Int(7)]))
    ]);
    let make = || freeze(&value, TransferLimits::default()).unwrap();
    let mut sample = make();
    let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
    let decoded =
        source::Owner::new(thaw_data(&mut sample, &mut meter).unwrap());
    meter.allocation::<usize>(2).unwrap(); // destination identity
    meter.edges(2).unwrap(); // returned owner and value roots
    let charges = meter.finish();
    drop(decoded);
    for index in 0..8 {
        let mut exact = TransferLimits::default();
        match index {
            0 => exact.bytes = charges.bytes,
            1 => exact.payload = charges.payload,
            2 => exact.allocations = charges.allocations,
            3 => exact.depth = charges.depth,
            4 => exact.roots = charges.roots,
            5 => exact.run.nodes = charges.run.nodes,
            6 => exact.run.edges = charges.run.edges,
            7 => exact.run.work = charges.run.work,
            _ => unreachable!(),
        }
        let mut less = exact;
        match index {
            0 => less.bytes -= 1,
            1 => less.payload -= 1,
            2 => less.allocations -= 1,
            3 => less.depth -= 1,
            4 => less.roots -= 1,
            5 => less.run.nodes -= 1,
            6 => less.run.edges -= 1,
            7 => less.run.work -= 1,
            _ => unreachable!(),
        }
        let packet = make();
        let original = packet.charges();
        let Err(failure) =
            CheckedMachine::import(packet, Rc::clone(&profile), None, less)
        else {
            panic!("one less {index}")
        };
        let (packet, error) = failure.into_parts();
        assert_eq!(packet.charges(), original);
        match (index, error) {
            (
                0,
                TransferError::LimitExceeded {
                    bound: TransferBound::Bytes,
                    ..
                },
            )
            | (
                1,
                TransferError::LimitExceeded {
                    bound: TransferBound::Payload,
                    ..
                },
            )
            | (
                2,
                TransferError::LimitExceeded {
                    bound: TransferBound::Allocations,
                    ..
                },
            )
            | (
                3,
                TransferError::LimitExceeded {
                    bound: TransferBound::Depth,
                    ..
                },
            )
            | (
                4,
                TransferError::LimitExceeded {
                    bound: TransferBound::Roots,
                    ..
                },
            )
            | (
                5,
                TransferError::Run(RunError::LimitExceeded {
                    bound: super::super::RunBound::Nodes,
                    ..
                }),
            )
            | (
                6,
                TransferError::Run(RunError::LimitExceeded {
                    bound: super::super::RunBound::Edges,
                    ..
                }),
            )
            | (
                7,
                TransferError::Run(RunError::LimitExceeded {
                    bound: super::super::RunBound::Work,
                    ..
                }),
            ) => (),
            (index, error) => panic!("wrong refusal {index}: {error:?}"),
        }
        let (_machine, imported) =
            CheckedMachine::import(packet, Rc::clone(&profile), None, exact)
                .unwrap_or_else(|failure| {
                    panic!("exact {index}: {:?}", failure.into_parts().1)
                });
        assert_eq!(imported.value, value);
    }
}

#[test]
fn malformed_data_edges_and_claimed_sizes_are_recomputed() {
    let interface = crate::infer::catalog::Interface::check(
        &crate::decl::Declarations::new(),
        &[],
        super::super::Limits::default(),
    )
    .unwrap();
    let profile = Rc::new(
        Profile::<(), ()>::new(
            interface,
            Vec::new(),
            super::super::ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut packet = freeze(
        &Value::seq(alloc::vec![Value::text("kept")]),
        TransferLimits::default(),
    )
    .unwrap();
    let charges = packet.charges;
    packet.charges.bytes = 0;
    let Err(failure) = CheckedMachine::import(
        packet,
        Rc::clone(&profile),
        None,
        TransferLimits::default(),
    ) else {
        panic!("forged size")
    };
    let (mut packet, error) = failure.into_parts();
    assert!(matches!(error, TransferError::InvalidPacket { .. }));
    assert_eq!(packet.charges.bytes, 0);
    packet.charges = charges;
    source::tests::data_cycle(packet.contents.data_mut(), true);
    let Err(failure) = CheckedMachine::import(
        packet,
        Rc::clone(&profile),
        None,
        TransferLimits::default(),
    ) else {
        panic!("immutable cycle")
    };
    let (mut packet, error) = failure.into_parts();
    assert!(matches!(error, TransferError::InvalidPacket { .. }));
    source::tests::data_cycle(packet.contents.data_mut(), false);
    let Ok((_machine, _root)) = CheckedMachine::import(
        packet,
        profile,
        None,
        TransferLimits::default(),
    ) else {
        panic!("original graph still imports")
    };
}

#[test]
fn data_depth_includes_the_full_height_of_an_aliased_child() {
    let shared = Value::seq(alloc::vec![Value::Int(1)]);
    let nested = Value::seq(alloc::vec![shared.clone()]);
    for parts in [
        alloc::vec![shared.clone(), nested.clone()],
        alloc::vec![nested, shared],
    ] {
        let mut packet =
            freeze(&Value::seq(parts), TransferLimits::default()).unwrap();
        assert_eq!(packet.charges().depth, 4);
        let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
        thaw_data(&mut packet, &mut meter).unwrap();
        assert_eq!(meter.finish().depth, 4);
    }
}

#[test]
fn aliases_cross_tags_and_distinct_equal_allocations_survive() {
    let shared = Rc::new(alloc::vec![Value::text("λ\0")]);
    let original = Value::seq(alloc::vec![
        Value::Seq(Rc::clone(&shared)),
        Value::Tuple(shared),
        Value::text("same"),
        Value::text("same"),
    ]);
    let mut packet = freeze(&original, TransferLimits::default()).unwrap();
    let Value::Seq(result) =
        thaw(&mut packet, TransferLimits::default()).unwrap()
    else {
        panic!("sequence")
    };
    let (Value::Seq(a), Value::Tuple(b), Value::Text(c), Value::Text(d)) =
        (&result[0], &result[1], &result[2], &result[3])
    else {
        panic!("shape")
    };
    assert!(Rc::ptr_eq(a, b));
    assert!(!Rc::ptr_eq(c, d));
    assert_eq!(a[0], Value::text("λ\0"));
}

#[test]
fn real_packet_reconstructs_values_on_another_thread() {
    extern crate std;
    let mut packet = std::thread::spawn(|| {
        let value = Value::seq(alloc::vec![
            Value::text("hello λ\0"),
            Value::bytes(&[0, 255]),
            Value::F32(-0.0),
            Value::F64(f64::MIN_POSITIVE),
            Value::integer(
                false,
                crate::token::Magnitude::parse("18446744073709551616", 10)
                    .unwrap()
            ),
        ]);
        freeze(&value, TransferLimits::default()).unwrap()
    })
    .join()
    .unwrap();
    std::thread::spawn(move || {
        let value = thaw(&mut packet, TransferLimits::default()).unwrap();
        let Value::Seq(parts) = &value else { panic!("sequence") };
        assert_eq!(parts[0], Value::text("hello λ\0"));
        assert_eq!(parts[1], Value::bytes(&[0, 255]));
        let Value::F32(zero) = parts[2] else { panic!("f32") };
        assert_eq!(zero.to_bits(), (-0.0_f32).to_bits());
        assert_eq!(parts[3], Value::F64(f64::MIN_POSITIVE));
        assert!(matches!(&parts[4], Value::Big(big) if big.magnitude.bit_length() == 65));
        crate::value::resource::Values::drain(value);
    }).join().unwrap();
}
