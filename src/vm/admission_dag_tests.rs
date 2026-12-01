use super::*;
use crate::value::typework;
use crate::{admission::RunLimits, value::Value};

#[test]
fn resource_free_shared_dag_is_paid_by_nodes_edges_and_comparisons() {
    let mut value = Value::Int(1);
    for _ in 0..48 {
        value = Value::Tuple(Rc::new(alloc::vec![value.clone(), value]));
    }
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let work = typework::Work::bounded(Rc::clone(&meter));
    assert!(super::super::resource::logical_data_only(&value, &work).unwrap());
    let exact = meter.charges();
    assert!(exact.nodes < 300);
    assert!(exact.edges < 200);
    assert!(exact.work > exact.nodes as u64);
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
    ] {
        let meter = Rc::new(RunMeter::new(limits));
        assert!(super::super::resource::logical_data_only(
            &value,
            &typework::Work::bounded(meter)
        )
        .is_err());
    }
}
