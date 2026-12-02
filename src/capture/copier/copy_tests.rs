use super::*;
use crate::admission::ProducerLimits;
use crate::types::SourceTypes;

#[test]
fn original_ir_pattern_and_source_type_copy_limits() {
    let copier = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits::default())),
    };
    let root = hir::Pattern {
        span: crate::token::Span::default(),
        kind: hir::PatternKind::Tuple(alloc::vec![hir::Pattern {
            span: crate::token::Span::default(),
            kind: hir::PatternKind::Slot(1)
        }]),
    };
    assert_eq!(copier.pattern(&root).unwrap(), root);
    let mut ty = SourceTypes(alloc::vec![crate::types::Type::Unit]);
    for _ in 0..4096 {
        let inner = ty.0.pop().unwrap();
        ty.0.push(crate::types::Type::Not(Box::new(inner)));
    }
    let projected = copier.source_type(&ty.0[0]).unwrap();
    assert_eq!(projected.0.len(), 1);
    drop(projected);
    let short = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits {
            nodes: 10,
            ..ProducerLimits::default()
        })),
    };
    assert!(short.source_type(&ty.0[0]).is_err());
}
