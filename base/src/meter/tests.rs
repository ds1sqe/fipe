use super::*;
#[test]
fn inclusive_independent_atomic_limits() {
    for bound in [
        RunBound::Nodes,
        RunBound::Edges,
        RunBound::Members,
        RunBound::Work,
    ] {
        for maximum in [0, 1, 2] {
            let mut limits = RunLimits {
                nodes: usize::MAX,
                edges: usize::MAX,
                members: usize::MAX,
                work: u64::MAX,
            };
            let mut amount = Charges::default();
            match bound {
                RunBound::Nodes => {
                    limits.nodes = maximum;
                    amount.nodes = 1;
                }
                RunBound::Edges => {
                    limits.edges = maximum;
                    amount.edges = 1;
                }
                RunBound::Members => {
                    limits.members = maximum;
                    amount.members = 1;
                }
                RunBound::Work => {
                    limits.work = maximum as u64;
                    amount.work = 1;
                }
            }
            let meter = RunMeter::new(limits);
            for _ in 0..maximum {
                assert_eq!(meter.reserve(amount), Ok(()));
            }
            let accepted = meter.charges();
            assert_eq!(meter.reserve(amount), Err(bound));
            assert_eq!(meter.charges(), accepted);
            assert_eq!(RunMeter::new(limits).charges(), Charges::default());
        }
    }
    let overflow = RunMeter::new(RunLimits {
        work: u64::MAX,
        ..RunLimits::default()
    });
    let before = overflow.charges();
    assert_eq!(overflow.refuse(RunBound::Work), RunBound::Work);
    assert_eq!(overflow.nodes(0), Err(RunBound::Work));
    assert_eq!(overflow.refuse(RunBound::Nodes), RunBound::Work);
    assert_eq!(overflow.charges(), before);
    let meter = RunMeter::new(RunLimits {
        nodes: usize::MAX,
        edges: usize::MAX,
        members: usize::MAX,
        work: u64::MAX,
    });
    meter
        .reserve(Charges {
            nodes: usize::MAX,
            ..Charges::default()
        })
        .unwrap();
    assert_eq!(meter.nodes(1), Err(RunBound::Nodes));
}

#[test]
fn fits_neither_reserves_nor_poisons() {
    let meter = RunMeter::new(RunLimits {
        work: 10,
        ..RunLimits::default()
    });
    meter.work(4).unwrap();
    let six = Charges {
        work: 6,
        ..Charges::default()
    };
    assert!(meter.fits(six));
    assert!(!meter.fits(Charges { work: 7, ..six }));
    assert_eq!(meter.charges().work, 4);
    assert_eq!(meter.exhausted(), None);
    assert_eq!(meter.reserve(six), Ok(()));
    assert_eq!(meter.work(1), Err(RunBound::Work));
    assert!(!meter.fits(Charges::default()));
}
