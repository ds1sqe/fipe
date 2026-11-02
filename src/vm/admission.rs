//! Pure bounded access to the existing VM type operations.
use crate::{
    admission::{RunBound, RunMeter},
    ir::{self, Type},
    value::resource::Forest,
};
use alloc::rc::Rc;

/// Preserve raw session slots while copying syntax; semantic substitution belongs
/// to the event's immutable catalog, not to a producer snapshot copy.
pub(crate) fn copy_type(ty: &Type, meter: Rc<RunMeter>) -> Result<Forest, RunBound> {
    let work = super::resource::Work::bounded(Rc::clone(&meter));
    super::resource::materialize(ty, &[], &[], &ir::Tables::default(), &work, &mut Ok)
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
            RunLimits { nodes: exact.nodes - 1, ..RunLimits::default() },
            RunLimits { edges: exact.edges - 1, ..RunLimits::default() },
            RunLimits { work: exact.work - 1, ..RunLimits::default() },
        ] {
            assert!(copy_type(&syntax.0[0], Rc::new(RunMeter::new(limits))).is_err());
        }
        let exact_limits = RunLimits { nodes: exact.nodes, edges: exact.edges, members: 0, work: exact.work };
        assert!(copy_type(&syntax.0[0], Rc::new(RunMeter::new(exact_limits))).is_ok());
        drop(copied);
        drop(syntax);
    }
}
