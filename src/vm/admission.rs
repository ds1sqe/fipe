//! Pure bounded access to the existing VM type operations.
use crate::{
    admission::{RunBound, RunMeter},
    ir::{self, Type},
    value::resource::Forest,
};
use alloc::rc::Rc;

/// Preserve raw session slots while copying syntax; semantic substitution belongs
/// to the event's immutable catalog, not to a producer snapshot copy.
pub(crate) fn copy_type(
    ty: &Type,
    meter: Rc<RunMeter>,
) -> Result<Forest, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(&meter));
    super::resource::materialize(
        ty,
        &[],
        &[],
        &ir::Tables::default(),
        &work,
        &mut Ok,
    )
    .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

pub(crate) fn copy_predicate(
    predicate: &ir::Predicate,
    meter: Rc<RunMeter>,
) -> Result<crate::value::resource::Predicates, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(&meter));
    super::resource::copy_predicate(predicate, &ir::Tables::default(), &work)
        .map_err(|_| meter.exhausted().unwrap_or(RunBound::Work))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admission::RunLimits;
    use alloc::boxed::Box;

    #[test]
    fn resource_free_deep_copy_charges_before_growth_and_drops_iteratively() {
        let mut syntax = Forest(alloc::vec![Type::Unit]);
        for _ in 0..4096 {
            let inner = syntax.0.pop().unwrap();
            syntax.0.push(Type::Not(Box::new(inner)));
        }
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let copied = copy_type(&syntax.0[0], Rc::clone(&meter)).unwrap();
        let exact = meter.charges();
        assert_eq!(exact.nodes, 4097);
        assert!(exact.edges >= 4097);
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
            assert!(copy_type(&syntax.0[0], Rc::new(RunMeter::new(limits)))
                .is_err());
        }
        let exact_limits = RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: 0,
            work: exact.work,
        };
        assert!(
            copy_type(&syntax.0[0], Rc::new(RunMeter::new(exact_limits)))
                .is_ok()
        );
        drop(copied);
        drop(syntax);
    }
}

#[cfg(test)]
mod dag_tests {
    use super::*;
    use crate::{admission::RunLimits, value::Value};

    #[test]
    fn resource_free_shared_dag_is_paid_by_nodes_edges_and_comparisons() {
        let mut value = Value::Int(1);
        for _ in 0..48 { value = Value::Tuple(Rc::new(alloc::vec![value.clone(), value])); }
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let work = super::super::resource::Work::bounded(Rc::clone(&meter));
        assert!(super::super::resource::logical_data_only(&value, &work).unwrap());
        let exact = meter.charges();
        assert!(exact.nodes < 300);
        assert!(exact.edges < 200);
        assert!(exact.work > exact.nodes as u64);
        for limits in [
            RunLimits { nodes: exact.nodes - 1, ..RunLimits::default() },
            RunLimits { edges: exact.edges - 1, ..RunLimits::default() },
            RunLimits { work: exact.work - 1, ..RunLimits::default() },
        ] {
            let meter = Rc::new(RunMeter::new(limits));
            assert!(super::super::resource::logical_data_only(&value, &super::super::resource::Work::bounded(meter)).is_err());
        }
    }
}
