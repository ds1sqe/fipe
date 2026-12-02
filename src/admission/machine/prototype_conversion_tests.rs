use super::*;
use crate::value::typework::types_equal;
use crate::{
    admission::{Charges, RunError, RunLimits},
    types::{LengthState, Type as S},
};
use alloc::{boxed::Box, vec, vec::Vec};
fn number(n: u64) -> Type {
    Type::Number(n.into())
}
fn tables() -> hir::Tables {
    let mut tables = hir::Tables::default();
    for _ in 0..2 {
        tables.meanings.push(hir::Meaning {
            resource: false,
            parameter_kinds: vec![true, false],
            label: "same display text".into(),
            namespace: 0,
            parameters: vec![0, 1],
            constructors: Vec::new(),
        });
    }
    tables.session_meanings.extend([None, None]);
    tables
}
fn root(length: Type) -> Type {
    Type::Tuple(vec![
        Type::Meaning {
            index: 0,
            arguments: vec![Type::Unit, length],
        },
        Type::Packed(vec![Type::Unit, Type::Not(Box::new(Type::Unit))]),
        Type::All(vec![
            Type::Unit,
            Type::Sum(vec![Type::Tuple(vec![]), Type::Tuple(vec![Type::Unit])]),
        ]),
        Type::Function {
            parameter: Box::new(Type::Unit),
            result: Box::new(Type::Array {
                element: Box::new(Type::Unit),
                length: Box::new(Type::Parameter(0)),
            }),
        },
    ])
}
fn solve(limits: RunLimits) -> (Result<(), RunError>, Charges) {
    let meter = Rc::new(RunMeter::new(limits));
    let result = (|| {
        let tables = tables();
        let mut proof = Prototype::new(Rc::clone(&meter))?;
        let left = proof.convert(
            &root(Type::Sum(vec![Type::Parameter(0), number(1)])),
            PrototypeNamespace::Image(0),
            false,
            &tables,
        )?;
        let mut actual = root(number(3));
        let Type::Tuple(parts) = &mut actual else {
            unreachable!()
        };
        let Type::Function { result, .. } = &mut parts[3] else {
            unreachable!()
        };
        let Type::Array { length, .. } = &mut **result else {
            unreachable!()
        };
        **length = number(2);
        let actual = Forest(vec![actual]);
        let right = proof.convert(
            &actual.0[0],
            PrototypeNamespace::Image(1),
            false,
            &tables,
        )?;
        assert!(proof.equation(&left.0[0], &right.0[0])?);
        assert_eq!(proof.settle()?, LengthState::Settled);
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let solved = proof
            .subst
            .apply_using(
                &left.0[0],
                &mut crate::hir::sum::TypeWork::bounded(&mut charge),
            )
            .map_err(|_| proof.limit())?;
        let projected = proof.projected(&solved.0[0])?;
        assert!(types_equal(&projected.0[0], &actual.0[0], &meter)?);
        let var = proof
            .variables
            .iter()
            .find(|(scope, formal, id, _, _)| {
                (*scope, *formal, *id) == (0, false, 0)
            })
            .unwrap()
            .4;
        let mut charge = |nodes, edges, work| {
            meter
                .reserve(Charges {
                    nodes,
                    edges,
                    work,
                    ..Default::default()
                })
                .map_err(|_| ())
        };
        let solved = proof
            .subst
            .apply_using(
                &S::Var(var),
                &mut crate::hir::sum::TypeWork::bounded(&mut charge),
            )
            .map_err(|_| proof.limit())?;
        assert!(matches!(&solved.0[0],S::Number(n) if n.to_u64()==Some(2)));
        Ok(())
    })();
    (result, meter.charges())
}
#[test]
fn constructors_numeric_roles_and_exact_conversion_limits() {
    let (result, used) = solve(RunLimits::default());
    result.unwrap();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        work: used.work,
        ..RunLimits::default()
    };
    solve(exact).0.unwrap();
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        for zero in [false, true] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => {
                    limits.nodes = if zero { 0 } else { used.nodes - 1 }
                }
                RunBound::Edges => {
                    limits.edges = if zero { 0 } else { used.edges - 1 }
                }
                RunBound::Work => {
                    limits.work = if zero { 0 } else { used.work - 1 }
                }
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(solve(limits).0,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
            );
        }
    }
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn image_namespaces_kinds_and_numeric_sessions_are_distinct() {
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let mut proof = Prototype::new(Rc::clone(&meter)).unwrap();
    let tables = tables();
    let formal = proof
        .convert(
            &Type::Parameter(0),
            PrototypeNamespace::Formal(1),
            false,
            &tables,
        )
        .unwrap();
    let image = proof
        .convert(
            &Type::Parameter(1),
            PrototypeNamespace::Image(1),
            false,
            &tables,
        )
        .unwrap();
    assert!(proof.equation(&formal.0[0], &image.0[0]).unwrap());
    let other_formal = proof
        .convert(
            &Type::Parameter(1),
            PrototypeNamespace::Formal(1),
            false,
            &tables,
        )
        .unwrap();
    assert!(proof.equation(&other_formal.0[0], &S::Unit).unwrap());
    let function = proof
        .convert(
            &Type::Function {
                parameter: Box::new(Type::Unit),
                result: Box::new(Type::Unit),
            },
            PrototypeNamespace::Image(2),
            false,
            &tables,
        )
        .unwrap();
    assert!(
        proof.equation(&image.0[0], &function.0[0]).unwrap(),
        "formal1 is not image1; projection is one pass"
    );
    let independent = proof
        .convert(
            &Type::Parameter(1),
            PrototypeNamespace::Image(2),
            false,
            &tables,
        )
        .unwrap();
    assert!(proof.equation(&independent.0[0], &S::Unit).unwrap());
    assert!(
        matches!(
            proof.convert(
                &Type::Parameter(1),
                PrototypeNamespace::Image(1),
                true,
                &tables
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "one scoped binder has one kind"
    );
    let first = proof
        .convert(
            &Type::Session(0),
            PrototypeNamespace::Image(0),
            true,
            &tables,
        )
        .unwrap();
    let second = proof
        .convert(
            &Type::Session(1),
            PrototypeNamespace::Image(0),
            true,
            &tables,
        )
        .unwrap();
    assert!(
        !proof.equation(&first.0[0], &second.0[0]).unwrap(),
        "distinct numeric Session atoms cannot cancel"
    );
    assert!(
        matches!(
            proof.convert(
                &Type::Session(0),
                PrototypeNamespace::Image(0),
                false,
                &tables
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "Session roles remain consistent across equations"
    );
    assert!(
        matches!(
            proof.convert(
                &Type::Unit,
                PrototypeNamespace::Image(0),
                true,
                &tables
            ),
            Err(RunError::InvalidInputReference { .. })
        ),
        "numeric sums never admit nominal/type terms"
    );
    let left = proof
        .convert(
            &Type::Meaning {
                index: 0,
                arguments: vec![Type::Unit, number(2)],
            },
            PrototypeNamespace::Image(0),
            false,
            &tables,
        )
        .unwrap();
    let right = proof
        .convert(
            &Type::Meaning {
                index: 1,
                arguments: vec![Type::Unit, number(2)],
            },
            PrototypeNamespace::Image(0),
            false,
            &tables,
        )
        .unwrap();
    assert!(
        !proof.equation(&left.0[0], &right.0[0]).unwrap(),
        "same display label never merges distinct physical nominal identities"
    );
    let projected = proof.projected(&left.0[0]).unwrap();
    assert!(
        matches!(&projected.0[0],Type::Meaning {index:0,arguments} if arguments.len()==2)
    );
}
#[test]
fn deep_conversion_projection_and_refusal_cleanup_are_iterative() {
    extern crate std;
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut root = Forest(vec![Type::Unit]);
            for _ in 0..20_000 {
                let parts = core::mem::take(&mut root.0);
                root.0.push(Type::Tuple(parts));
            }
            let tables = tables();
            for nodes in [300, 30_000] {
                let limits = RunLimits {
                    nodes,
                    ..RunLimits::default()
                };
                let mut refused =
                    Prototype::new(Rc::new(RunMeter::new(limits))).unwrap();
                assert!(matches!(
                    refused.convert(
                        &root.0[0],
                        PrototypeNamespace::Image(0),
                        false,
                        &tables
                    ),
                    Err(RunError::LimitExceeded {
                        bound: RunBound::Nodes,
                        ..
                    })
                ));
                assert_eq!(refused.meter.charges().nodes, nodes);
                drop(refused);
            }
            let mut proof =
                Prototype::new(Rc::new(RunMeter::new(RunLimits::default())))
                    .unwrap();
            let source = proof
                .convert(
                    &root.0[0],
                    PrototypeNamespace::Image(0),
                    false,
                    &tables,
                )
                .unwrap();
            let refused = Prototype::new(Rc::new(RunMeter::new(RunLimits {
                nodes: 30_000,
                ..RunLimits::default()
            })))
            .unwrap();
            assert!(matches!(
                refused.projected(&source.0[0]),
                Err(RunError::LimitExceeded {
                    bound: RunBound::Nodes,
                    ..
                })
            ));
            assert_eq!(refused.meter.charges().nodes, 30_000);
            drop(refused);
            let projected = proof.projected(&source.0[0]).unwrap();
            assert!(
                types_equal(&root.0[0], &projected.0[0], &proof.meter).unwrap()
            );
            drop(projected);
            drop(source);
            drop(root);
            drop(proof);
        })
        .unwrap()
        .join()
        .unwrap();
}
