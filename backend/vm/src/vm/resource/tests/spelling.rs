use crate::hir;
use crate::vm::fits::{named, spell};
use alloc::{boxed::Box, vec};

#[test]
fn spelling_preserves_grouping_and_argument_order() {
    let ty = hir::Type::Function {
        parameter: Box::new(hir::Type::Tuple(vec![
            hir::Type::Unit,
            hir::Type::Parameter(7),
        ])),
        result: Box::new(hir::Type::Array {
            element: Box::new(hir::Type::Not(Box::new(hir::Type::Parameter(
                2,
            )))),
            length: Box::new(hir::Type::Unit),
        }),
    };
    assert_eq!(
        named(&ty, &hir::Tables::default()),
        "a (() * _) -> [!_; ()]"
    );
    let alternatives = hir::Type::Packed(vec![
        hir::Type::Unit,
        hir::Type::Sum(vec![hir::Type::Parameter(1), hir::Type::Unit]),
    ]);
    assert_eq!(
        spell(&alternatives, &hir::Tables::default()),
        "() | (_ + ())"
    );
    assert_eq!(
        spell(
            &hir::Type::Meaning {
                index: usize::MAX,
                arguments: vec![]
            },
            &hir::Tables::default()
        ),
        "checked value"
    );
}

#[test]
fn spelling_deep_dynamic_witness_uses_iterative_traversal() {
    let mut ty = hir::Type::Parameter(0);
    for _ in 0..20_000 {
        ty = hir::Type::Not(Box::new(ty));
    }
    let guarded = crate::hir::owned::Meaning::new(ty);
    let label = named(guarded.as_type(), &hir::Tables::default());
    assert_eq!(label.len(), 20_003);
    assert!(label.starts_with("a !!!"));
    assert!(label.ends_with('_'));
}
