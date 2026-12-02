use super::source_types::source_type;
use crate::meter::ProducerLimits;
use crate::types::SourceTypes;
use crate::{hir::tree, meter::RunMeter, value::copy::Copier};
use alloc::{boxed::Box, rc::Rc};

#[test]
fn original_ir_pattern_and_source_type_copy_limits() {
    let copier = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits::default())),
    };
    let root = tree::Pattern {
        span: crate::token::Span::default(),
        kind: tree::PatternKind::Tuple(alloc::vec![tree::Pattern {
            span: crate::token::Span::default(),
            kind: tree::PatternKind::Slot(1)
        }]),
    };
    assert_eq!(copier.pattern(&root).unwrap(), root);
    let mut ty = SourceTypes(alloc::vec![crate::types::Type::Unit]);
    for _ in 0..4096 {
        let inner = ty.0.pop().unwrap();
        ty.0.push(crate::types::Type::Not(Box::new(inner)));
    }
    let projected = source_type(&copier, &ty.0[0]).unwrap();
    assert_eq!(projected.0.len(), 1);
    drop(projected);
    let short = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits {
            nodes: 10,
            ..ProducerLimits::default()
        })),
    };
    assert!(source_type(&short, &ty.0[0]).is_err());
}
