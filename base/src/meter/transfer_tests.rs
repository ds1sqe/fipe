use super::{TransferLimits, TransferMeter, Vec};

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
