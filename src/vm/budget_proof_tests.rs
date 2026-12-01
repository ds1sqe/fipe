use super::*;
use crate::admission::{RunBound, RunLimits, RunMeter};
use alloc::rc::Rc;
fn shared(depth: usize) -> Value {
    let mut value = Value::Unit;
    for _ in 0..depth {
        value = Value::Tuple(Rc::new(alloc::vec![value.clone(), value]));
    }
    value
}
#[test]
fn bounded_occurrence_prices_keep_original_fuel_and_stop_shared_dags() {
    let value = shared(4);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let work = super::super::resource::Work::bounded_with_left(
        Rc::clone(&meter),
        Some(0),
    );
    assert_eq!(
        visited_with(&value, u64::MAX, Some(&work)),
        visited(&value, u64::MAX)
    );
    assert_eq!(work.spent(), 0);
    let exact = meter.charges();
    let limits = RunLimits {
        nodes: exact.nodes,
        edges: exact.edges,
        members: 0,
        work: exact.work,
    };
    assert_eq!(
        visited_with(
            &value,
            u64::MAX,
            Some(&super::super::resource::Work::bounded(Rc::new(
                RunMeter::new(limits)
            )))
        ),
        Some(30)
    );
    for limits in [
        RunLimits {
            nodes: exact.nodes - 1,
            ..RunLimits::default()
        },
        RunLimits {
            edges: exact.edges - 1,
            ..RunLimits::default()
        },
        RunLimits {
            work: exact.work - 1,
            ..RunLimits::default()
        },
        RunLimits {
            nodes: 0,
            ..RunLimits::default()
        },
    ] {
        assert_eq!(
            visited_with(
                &value,
                u64::MAX,
                Some(&super::super::resource::Work::bounded(Rc::new(
                    RunMeter::new(limits)
                )))
            ),
            None
        );
    }
    let mut machine = Machine::new(None);
    let meter = Rc::new(RunMeter::new(RunLimits {
        nodes: 128,
        ..RunLimits::default()
    }));
    super::super::admission::install_meter(&mut machine, Rc::clone(&meter));
    assert_eq!(
        machine.pay_native(Native::Show, &[shared(48)]),
        Err(Reason::Budget)
    );
    assert_eq!(meter.exhausted(), Some(RunBound::Nodes));
    assert_eq!(machine.charged(), 0);
}
