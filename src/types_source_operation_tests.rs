extern crate std;
use super::*;

fn copied(
    root: &Type,
    limits: (usize, usize, u64),
) -> (Result<SourceTypes, TypeLimit>, (usize, usize, u64)) {
    let mut used = (0usize, 0usize, 0u64);
    let mut charge = |nodes: usize, edges: usize, work: u64| {
        let next = (
            used.0.checked_add(nodes),
            used.1.checked_add(edges),
            used.2.checked_add(work),
        );
        match next {
            (Some(nodes), Some(edges), Some(work))
                if nodes <= limits.0
                    && edges <= limits.1
                    && work <= limits.2 =>
            {
                used = (nodes, edges, work);
                Ok(())
            }
            _ => Err(()),
        }
    };
    let subst = Subst::default();
    let result = copy_type(
        root,
        Some(&subst),
        false,
        &mut TypeWork {
            charge: Some(&mut charge),
        },
    );
    (result, used)
}
#[test]
fn original_copy_normalization_and_limits_have_independent_boundaries() {
    let ty = Type::Limited {
        name: Box::new(Type::Var(Var(0))),
        meaning: Box::new(Type::function(
            Type::named(
                Origin::Host("owner".into()),
                "Box",
                alloc::vec![Type::Var(Var(1))],
            ),
            Type::Sum(alloc::vec![
                Type::Number(2u64.into()),
                Type::Number(3u64.into())
            ]),
        )),
    };
    assert!(ty.contains(Var(0)));
    assert!(
        !ty.contains(Var(1)),
        "ordinary Limited variable/occurs traversal follows its name only"
    );
    let (result, used) = copied(&ty, (usize::MAX, usize::MAX, u64::MAX));
    let result = result.unwrap();
    let Type::Limited { meaning, .. } = &result.0[0] else {
        panic!("original limit retained")
    };
    assert!(
        matches!(&**meaning,Type::Function {result,..} if matches!(&**result,Type::Number(number) if number.to_u64()==Some(5)))
    );
    assert!(matches!(ty.without_limits(), Type::Function { .. }));
    assert!(copied(&ty, used).0.is_ok());
    for limits in [
        (0, used.1, used.2),
        (used.0 - 1, used.1, used.2),
        (used.0, 0, used.2),
        (used.0, used.1 - 1, used.2),
        (used.0, used.1, 0),
        (used.0, used.1, used.2 - 1),
    ] {
        assert!(copied(&ty, limits).0.is_err());
    }
}
#[test]
fn existing_substitution_aliases_and_sum_order_are_preserved() {
    let mut subst = Subst::default();
    let a = subst.fresh();
    let b = subst.fresh();
    subst.unify(&Type::Var(a), &Type::Var(b)).unwrap();
    subst
        .unify(&Type::Var(b), &Type::Number(3u64.into()))
        .unwrap();
    assert_eq!(
        subst.apply(&Type::Sum(alloc::vec![
            Type::Var(a),
            Type::Number(2u64.into())
        ])),
        Type::Number(5u64.into())
    );
    let normalized = Type::sum(alloc::vec![
        Type::Var(Var(1)),
        Type::Var(Var(0)),
        Type::Number(0u64.into())
    ]);
    assert_eq!(
        normalized,
        Type::Sum(alloc::vec![Type::Var(Var(0)), Type::Var(Var(1))])
    );
}
#[test]
fn copied_source_roots_and_refusal_drop_iteratively_on_small_stack() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut root = SourceTypes(alloc::vec![Type::Var(Var(0))]);
            for _ in 0..20_000 {
                let inner = root.0.pop().unwrap();
                root.0.push(Type::Not(Box::new(inner)));
            }
            assert!(root.0[0].contains(Var(0)));
            let (copied, used) =
                copied(&root.0[0], (usize::MAX, usize::MAX, u64::MAX));
            let copied = copied.unwrap();
            assert!(equal_types(
                &root.0[0],
                &copied.0[0],
                &mut TypeWork::ordinary()
            )
            .unwrap());
            drop(copied);
            assert!(self::copied(&root.0[0], (used.0 - 1, used.1, used.2))
                .0
                .is_err());
            drop(root);
        })
        .unwrap()
        .join()
        .unwrap();
}
#[test]
fn original_equation_order_and_limited_diagnostics_are_preserved() {
    let number = |n: u64| Type::Number(n.into());
    let mismatch = |left: &Type, right: &Type| {
        let mut subst = Subst::default();
        let error = subst.unify(left, right).unwrap_err();
        let Mismatch::Different { expected, actual } = *error else {
            panic!("first mismatch")
        };
        (expected, actual)
    };
    assert_eq!(
        mismatch(
            &Type::function(number(1), number(2)),
            &Type::function(number(3), number(4))
        ),
        (number(1), number(3))
    );
    assert_eq!(
        mismatch(
            &Type::Array {
                element: Box::new(number(1)),
                length: Box::new(number(2))
            },
            &Type::Array {
                element: Box::new(number(3)),
                length: Box::new(number(4))
            }
        ),
        (number(2), number(4))
    );
    assert_eq!(
        mismatch(
            &Type::Tuple(alloc::vec![number(1), number(2)]),
            &Type::Tuple(alloc::vec![number(3), number(4)])
        ),
        (number(1), number(3))
    );
    assert_eq!(
        mismatch(
            &Type::named(
                Origin::This,
                "Pair",
                alloc::vec![number(1), number(2)]
            ),
            &Type::named(
                Origin::This,
                "Pair",
                alloc::vec![number(3), number(4)]
            )
        ),
        (number(1), number(3))
    );
    let limited = Type::Limited {
        name: Box::new(Type::Rigid("limit".into())),
        meaning: Box::new(number(2)),
    };
    assert_eq!(
        mismatch(&number(1), &limited),
        (number(2), number(1)),
        "the original actual-Limited arm reverses the operands"
    );
    for array in [false, true] {
        let mut subst = Subst::default();
        let a = subst.fresh();
        let (left, right) = if array {
            (
                Type::Array {
                    element: Box::new(number(1)),
                    length: Box::new(Type::Var(a)),
                },
                Type::Array {
                    element: Box::new(number(2)),
                    length: Box::new(number(3)),
                },
            )
        } else {
            (
                Type::function(Type::Var(a), number(1)),
                Type::function(number(3), number(2)),
            )
        };
        assert!(subst.unify(&left, &right).is_err());
        assert_eq!(
            subst.apply(&Type::Var(a)),
            number(3),
            "earlier binding precedes later failure"
        );
    }
    let mut deep = SourceTypes(alloc::vec![number(1)]);
    for _ in 0..=crate::parse::MAX_NESTING {
        let inner = deep.0.pop().unwrap();
        deep.0.push(Type::Not(Box::new(inner)));
    }
    assert!(matches!(
        *Subst::default().unify(&deep.0[0], &number(2)).unwrap_err(),
        Mismatch::DepthLimit
    ));
}

/// Nodes, edges and work.
type Usage = (usize, usize, u64);

fn solve(
    kind: usize,
    limits: Usage,
) -> (Result<(bool, LengthState), TypeLimit>, Usage) {
    let mut used = (0usize, 0usize, 0u64);
    let mut charge = |nodes: usize, edges: usize, work: u64| {
        let next = (
            used.0.checked_add(nodes),
            used.1.checked_add(edges),
            used.2.checked_add(work),
        );
        match next {
            (Some(n), Some(e), Some(w))
                if n <= limits.0 && e <= limits.1 && w <= limits.2 =>
            {
                used = (n, e, w);
                Ok(())
            }
            _ => Err(()),
        }
    };
    let result = (|| {
        let mut work = TypeWork::bounded(&mut charge);
        let mut subst = Subst::default();
        let p = subst.fresh_using(&mut work)?;
        let q = subst.fresh_using(&mut work)?;
        let r = subst.fresh_using(&mut work)?;
        let boolean = || Type::named(Origin::Prelude, "Bool", Vec::new());
        let vector = |ty| Type::named(Origin::Prelude, "Vec", alloc::vec![ty]);
        let number = |n: u64| Type::Number(n.into());
        let (left, right) = match kind {
            0 => (
                Type::function(Type::Var(p), boolean()),
                Type::function(Type::Var(q), Type::Var(q)),
            ),
            1 => (
                Type::function(Type::Var(p), boolean()),
                Type::function(
                    Type::Var(q),
                    Type::named(Origin::Prelude, "Integer", Vec::new()),
                ),
            ),
            2 => (
                Type::function(Type::Var(p), vector(Type::Var(p))),
                Type::function(vector(Type::Var(q)), Type::Var(q)),
            ),
            3 => (Type::sum(alloc::vec![Type::Var(p), number(1)]), number(2)),
            4 => (Type::sum(alloc::vec![Type::Var(p), number(2)]), number(1)),
            5 | 6 => (
                Type::sum(alloc::vec![Type::Var(p), Type::Var(q)]),
                Type::sum(alloc::vec![Type::Var(r), number(1)]),
            ),
            _ => unreachable!(),
        };
        let valid = subst.unify_using(&left, &right, &mut work)?;
        if kind == 0 {
            let value = subst.apply_using(&Type::Var(p), &mut work)?;
            assert_eq!(value.0[0], boolean());
        }
        if kind == 3 {
            let value = subst.apply_using(&Type::Var(p), &mut work)?;
            assert_eq!(value.0[0], number(1));
        }
        if kind == 5 || kind == 6 {
            assert_eq!(subst.settle_using(&mut work)?, LengthState::Ambiguous);
            for (var, n) in [
                (p, u64::from(kind == 5)),
                (q, if kind == 5 { 2 } else { 0 }),
            ] {
                assert!(subst.unify_using(
                    &Type::Var(var),
                    &number(n),
                    &mut work
                )?);
            }
            if kind == 6 {
                assert!(subst.unify_using(
                    &Type::Var(r),
                    &number(0),
                    &mut work
                )?);
            }
        }
        Ok((valid, subst.settle_using(&mut work)?))
    })();
    (result, used)
}
#[test]
fn shared_solver_occurs_arithmetic_and_delayed_lengths_are_bounded() {
    for (kind, valid, state) in [
        (0, true, LengthState::Settled),
        (1, false, LengthState::Settled),
        (2, false, LengthState::Settled),
        (3, true, LengthState::Settled),
        (4, false, LengthState::Settled),
        (5, true, LengthState::Settled),
        (6, true, LengthState::Inconsistent),
    ] {
        let (result, used) = solve(kind, (usize::MAX, usize::MAX, u64::MAX));
        assert_eq!(result.unwrap(), (valid, state), "case{kind}");
        assert_eq!(solve(kind, used).0.unwrap(), (valid, state));
        for limits in [
            (0, used.1, used.2),
            (used.0 - 1, used.1, used.2),
            (used.0, 0, used.2),
            (used.0, used.1 - 1, used.2),
            (used.0, used.1, 0),
            (used.0, used.1, used.2 - 1),
        ] {
            assert!(solve(kind, limits).0.is_err(), "case{kind}");
        }
    }
}

#[test]
fn shared_solver_magnitudes_and_failed_deep_roots_keep_existing_owners() {
    let large = crate::token::Magnitude::parse(&"9".repeat(1024), 10).unwrap();
    let right = large.add(&3u64.into());
    let mut subst = Subst::default();
    let p = subst.fresh();
    let left = SourceTypes(alloc::vec![Type::Sum(alloc::vec![
        Type::Var(p),
        Type::Number(large)
    ])]);
    let mut used = 0u64;
    let mut charge = |_: usize, _: usize, work: u64| {
        used = used.checked_add(work).ok_or(())?;
        Ok(())
    };
    let mut work = TypeWork::bounded(&mut charge);
    assert!(subst
        .unify_using(&left.0[0], &Type::Number(right), &mut work)
        .unwrap());
    assert_eq!(
        subst.apply_using(&Type::Var(p), &mut work).unwrap().0[0],
        Type::Number(3u64.into())
    );
    assert!(used > 1024);
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut left = SourceTypes(alloc::vec![Type::Unit]);
            let mut right = SourceTypes(alloc::vec![Type::Number(1u64.into())]);
            for _ in 0..20_000 {
                let a = left.0.pop().unwrap();
                let b = right.0.pop().unwrap();
                left.0.push(Type::Not(Box::new(a)));
                right.0.push(Type::Not(Box::new(b)));
            }
            let mut subst = Subst::default();
            let mut charge = |_: usize, _: usize, _: u64| Ok(());
            let mut work = TypeWork::bounded(&mut charge);
            assert!(subst
                .unify_using(&left.0[0], &left.0[0], &mut work)
                .unwrap());
            assert!(
                !subst
                    .unify_using(&left.0[0], &right.0[0], &mut work)
                    .unwrap(),
                "bounded detailed mismatch roots retire iteratively"
            );
            let mut remaining = 50usize;
            let mut charge = |nodes: usize, _: usize, _: u64| {
                remaining = remaining.checked_sub(nodes).ok_or(())?;
                Ok(())
            };
            let mut work = TypeWork::bounded(&mut charge);
            assert!(subst
                .unify_using(&left.0[0], &right.0[0], &mut work)
                .is_err());
            drop(left);
            drop(right);
            drop(subst);
        })
        .unwrap()
        .join()
        .unwrap();
}
