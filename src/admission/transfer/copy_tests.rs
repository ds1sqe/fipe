extern crate std;
use super::*;
use crate::admission::transfer;
use crate::{
    admission::TransferLimits,
    typed::transfer::{source_type, substitution},
    types::{SourceTypes, Type},
    value::{resource::Values, Value},
};

#[test]
fn a_cache_meter_clones_types_its_codec_can_write() {
    let mut meter = crate::admission::cache::meter().unwrap();
    let mut ty = Type::Unit;
    for depth in 1..=crate::codec::DEPTH + 1 {
        let copied = source_type(&mut meter, &ty);
        if depth <= crate::codec::DEPTH {
            assert_eq!(
                copied.unwrap().0.as_slice(),
                [ty.clone()],
                "depth {depth}"
            );
        } else {
            assert!(copied.is_err(), "depth {depth}");
        }
        ty = Type::Not(alloc::boxed::Box::new(ty));
    }
}

#[test]
fn distinct_container_depth_work_scales_below_quadratic() {
    let work = |count| {
        let value = crate::value::Value::seq(
            (0..count)
                .map(|_| {
                    crate::value::Value::seq(alloc::vec![
                        crate::value::Value::Int(1)
                    ])
                })
                .collect(),
        );
        let mut meter =
            transfer::new(super::super::TransferLimits::default()).unwrap();
        value_depth(&mut meter, &value).unwrap();
        meter.finish().run.work
    };
    let small = work(1000);
    assert!(work(2000) < small * 3);
}

#[test]
fn saved_numeric_equations_pay_content_depth_and_exact_copy_limits() {
    let mut subst = crate::types::Subst::default();
    let var = subst.fresh();
    let mut deep = Type::Rigid("saved numeric atom".into());
    for _ in 0..64 {
        deep = Type::Not(alloc::boxed::Box::new(deep));
    }
    let equation = SourceTypes(alloc::vec![Type::Sum(alloc::vec![
        Type::Var(var),
        Type::Var(var),
        deep,
    ])]);
    assert!(subst
        .unify_using(
            &equation.0[0],
            &Type::Number(crate::token::Magnitude::from(1_u64)),
            &mut crate::hir::sum::TypeWork::bounded(&mut |_, _, _| Ok(())),
        )
        .unwrap());
    assert!(subst.bindings().iter().all(Option::is_none));
    assert_eq!(subst.saved_lengths().len(), 1);
    let mut measured = transfer::new(TransferLimits::default()).unwrap();
    let copied = substitution(&mut measured, &subst).unwrap();
    assert_eq!(copied, subst);
    let used = measured.finish();
    assert_eq!(used.depth, 66);
    assert!(used.payload >= "saved numeric atom".len());
    for bound in [
        TransferBound::Bytes,
        TransferBound::Payload,
        TransferBound::Allocations,
        TransferBound::Depth,
    ] {
        for less in [false, true] {
            let mut limits = TransferLimits {
                bytes: used.bytes,
                payload: used.payload,
                allocations: used.allocations,
                depth: used.depth,
                ..TransferLimits::default()
            };
            if less {
                match bound {
                    TransferBound::Bytes => limits.bytes -= 1,
                    TransferBound::Payload => limits.payload -= 1,
                    TransferBound::Allocations => limits.allocations -= 1,
                    TransferBound::Depth => limits.depth -= 1,
                    TransferBound::Roots => unreachable!(),
                }
            }
            let result = transfer::new(limits)
                .and_then(|mut meter| substitution(&mut meter, &subst));
            if less {
                assert!(
                    matches!(result, Err(TransferError::LimitExceeded { bound: actual, .. }) if actual == bound)
                );
            } else {
                assert_eq!(result.unwrap(), subst);
            }
        }
    }
}

#[test]
fn shared_value_height_counts_the_longest_alias_path() {
    let shared = Rc::new(alloc::vec![Value::Int(1)]);
    let root = Value::seq(alloc::vec![
        Value::seq(alloc::vec![Value::Seq(Rc::clone(&shared))]),
        Value::Seq(shared)
    ]);
    let mut exact = transfer::new(TransferLimits {
        depth: 4,
        ..TransferLimits::default()
    })
    .unwrap();
    value_depth(&mut exact, &root).unwrap();
    assert_eq!(exact.finish().depth, 4);
    let mut short = transfer::new(TransferLimits {
        depth: 3,
        ..TransferLimits::default()
    })
    .unwrap();
    assert!(matches!(
        value_depth(&mut short, &root),
        Err(TransferError::LimitExceeded {
            bound: TransferBound::Depth,
            ..
        })
    ));
    Values::drain(root);
}

#[test]
fn deep_indexed_patterns_use_the_original_iterative_owner() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let mut pattern = crate::hir::Pattern {
                span: crate::token::Span::default(),
                kind: crate::hir::PatternKind::Any,
            };
            for _ in 0..10_000 {
                pattern = crate::hir::Pattern {
                    span: crate::token::Span::default(),
                    kind: crate::hir::PatternKind::Tag {
                        meaning: 0,
                        payload: alloc::boxed::Box::new(pattern),
                    },
                };
            }
            let owner = crate::capture::copier::Patterns(alloc::vec![pattern]);
            let mut exact = transfer::new(TransferLimits {
                depth: 10_001,
                ..TransferLimits::default()
            })
            .unwrap();
            let copied = super::pattern(&mut exact, &owner.0[0]).unwrap();
            assert_eq!(exact.finish().depth, 10_001);
            let mut short = transfer::new(TransferLimits {
                depth: 10_000,
                ..TransferLimits::default()
            })
            .unwrap();
            assert!(matches!(
                super::pattern(&mut short, &owner.0[0]),
                Err(TransferError::LimitExceeded {
                    bound: TransferBound::Depth,
                    ..
                })
            ));
            drop(copied);
            drop(owner);
        })
        .unwrap()
        .join()
        .unwrap();
}
