use super::*;
use alloc::vec;
#[derive(Clone, Copy, Debug, Default)]
struct Cost {
    nodes: usize,
    edges: usize,
    work: u64,
}
fn number(n: u64) -> Type {
    Type::Number(n.into())
}
fn sum(a: &Type, b: &Type) -> Type {
    Type::sum(vec![a.clone(), b.clone()])
}
fn query(
    kind: usize,
    limit: Cost,
) -> (Result<LengthState, TypeLimit>, Cost, bool) {
    let mut subst = Subst::default();
    let vars = [subst.fresh(), subst.fresh(), subst.fresh()];
    let [a, b, c] = vars.map(Type::Var);
    let rigid = |name: &str| Type::Rigid(name.into());
    match kind {
        0 => {
            for (left, right) in [
                (sum(&a, &b), number(5)),
                (sum(&a, &c), number(6)),
                (sum(&b, &c), number(7)),
            ] {
                subst.unify(&left, &right).unwrap();
            }
        }
        1 => {
            subst.unify(&sum(&a, &b), &number(5)).unwrap();
            subst.unify(&sum(&a, &b), &number(6)).unwrap();
        }
        2 => subst.unify(&sum(&a, &a), &number(1)).unwrap(),
        3 => {
            subst.unify(&sum(&a, &b), &number(0)).unwrap();
            subst.unify(&a, &number(1)).unwrap();
        }
        4 => subst.unify(&sum(&a, &b), &rigid("R")).unwrap(),
        5 => {
            for (left, right) in [
                (sum(&a, &b), sum(&rigid("R"), &rigid("S"))),
                (sum(&a, &c), sum(&rigid("R"), &rigid("T"))),
                (sum(&b, &c), sum(&rigid("S"), &rigid("T"))),
            ] {
                subst.unify(&left, &right).unwrap();
            }
        }
        6 => (),
        7 => subst.unify(&sum(&a, &b), &number(5)).unwrap(),
        8 => {
            let big = Type::Number(
                crate::token::Magnitude::parse(&"9".repeat(1000), 10).unwrap(),
            );
            subst.unify(&sum(&a, &b), &big).unwrap();
        }
        9 => subst.unify(&sum(&a, &b), &number(0)).unwrap(),
        _ => unreachable!(),
    }
    let before = subst.clone();
    let mut cost = Cost::default();
    let mut rejected_zero = false;
    let mut charge = |nodes, edges, work| {
        let next = Cost {
            nodes: cost.nodes.checked_add(nodes).ok_or(())?,
            edges: cost.edges.checked_add(edges).ok_or(())?,
            work: cost.work.checked_add(work).ok_or(())?,
        };
        if next.nodes > limit.nodes
            || next.edges > limit.edges
            || next.work > limit.work
        {
            return Err(());
        }
        cost = next;
        Ok(())
    };
    let result=subst.consistent_using(&vars,if kind==6 {&["R",""][..]}else{&[]},&mut TypeWork::bounded(&mut charge),|trial,work| {
        if kind==6||kind==7 {
            let actual=trial.apply_using(&a,work)?;
            if kind==6 {return equal_types(&actual.0[0],&rigid("R"),work);}
            if matches!(&actual.0[0],Type::Number(n) if n.is_zero()) {rejected_zero=true;}
            return Ok(matches!(&actual.0[0],Type::Number(n) if n.to_u64()==Some(2)));
        }
        if kind==0 {for (var,value) in vars.iter().zip([2,3,4]) {let actual=trial.apply_using(&Type::Var(*var),work)?;assert!(matches!(&actual.0[0],Type::Number(n) if n.to_u64()==Some(value)));}}
        if kind==5 {for (var,expected) in vars.iter().zip(["R","S","T"]) {let actual=trial.apply_using(&Type::Var(*var),work)?;assert!(matches!(&actual.0[0],Type::Rigid(name) if name==expected));}}
        if kind==8 {let actual=trial.apply_using(&b,work)?;assert!(matches!(&actual.0[0],Type::Number(n) if n.bit_length()>3000));}
        if kind==9 {for var in [vars[0],vars[1]] {let actual=trial.apply_using(&Type::Var(var),work)?;assert!(matches!(&actual.0[0],Type::Number(n) if n.is_zero()));}}
        Ok(true)
    });
    assert_eq!(
        subst, before,
        "query trials never publish bindings or consume delayed equations"
    );
    (result, cost, rejected_zero)
}
fn generous() -> Cost {
    Cost {
        nodes: 2_000_000,
        edges: 8_000_000,
        work: 100_000_000,
    }
}
#[test]
fn coupled_queries_rigid_residuals_and_failed_physical_trials_are_bounded() {
    for kind in [0, 4, 5, 6, 7, 8, 9] {
        let (result, used, rejected) = query(kind, generous());
        assert_eq!(result.unwrap(), LengthState::Settled, "kind{kind}");
        if kind == 7 {
            assert!(rejected, "physical rejection of n0 continues until n2/m3");
        }
        assert_eq!(query(kind, used).0.unwrap(), LengthState::Settled);
        for bound in 0..3 {
            for zero in [false, true] {
                let mut limit = used;
                match bound {
                    0 => limit.nodes = if zero { 0 } else { used.nodes - 1 },
                    1 => limit.edges = if zero { 0 } else { used.edges - 1 },
                    _ => limit.work = if zero { 0 } else { used.work - 1 },
                }
                assert!(
                    query(kind, limit).0.is_err(),
                    "kind{kind} bound{bound}"
                );
            }
        }
    }
    assert_eq!(query(3, generous()).0.unwrap(), LengthState::Inconsistent);
    for kind in [1, 2] {
        assert!(
            query(
                kind,
                Cost {
                    work: 20_000,
                    ..generous()
                }
            )
            .0
            .is_err(),
            "a failed candidate is not an inconsistency certificate or success"
        );
    }
}
#[test]
fn finite_numeric_steps_yield_without_starving_another_problem() {
    let mut endless = Subst::default();
    let n = endless.fresh();
    endless
        .unify(&sum(&Type::Var(n), &Type::Var(n)), &number(1))
        .unwrap();
    let mut ready = Subst::default();
    let m = ready.fresh();
    ready.unify(&Type::Var(m), &number(1)).unwrap();
    let before = endless.clone();
    let mut left = 100_000u64;
    let mut charge = |_: usize, _: usize, amount: u64| {
        left = left.checked_sub(amount).ok_or(())?;
        Ok(())
    };
    let mut work = TypeWork::bounded(&mut charge);
    assert_eq!(
        endless
            .consistency_step_using(&[n], &[], 0, &mut work, |_, _| Ok(true))
            .unwrap(),
        None,
        "Pending is neither mismatch nor quota"
    );
    assert_eq!(
        ready
            .consistency_step_using(&[m], &[], 0, &mut work, |_, _| Ok(true))
            .unwrap(),
        Some(LengthState::Settled),
        "later branch gets its finite turn"
    );
    for position in [1, 2, 3, 4] {
        assert_eq!(
            endless
                .consistency_step_using(
                    &[n],
                    &[],
                    position,
                    &mut work,
                    |_, _| Ok(true)
                )
                .unwrap(),
            None
        );
        assert_eq!(endless, before);
    }
}

#[test]
fn deep_trial_copy_and_failure_cleanup_keep_the_original_owner_iterative() {
    extern crate std;
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let mut owned = SourceTypes(vec![Type::Unit]);
            for _ in 0..20_000 {
                let parts = core::mem::take(&mut owned.0);
                owned.0.push(Type::Tuple(parts));
            }
            let mut subst =
                Subst::from_bindings(vec![Some(owned.0.pop().unwrap())]);
            let n = subst.fresh();
            let m = subst.fresh();
            subst
                .unify(&sum(&Type::Var(n), &Type::Var(m)), &number(5))
                .unwrap();
            let original =
                core::ptr::from_ref::<Type>(subst.get(Var(0)).unwrap());
            let mut left = 30_000usize;
            let mut charge = |nodes: usize, _: usize, _: u64| {
                left = left.checked_sub(nodes).ok_or(())?;
                Ok(())
            };
            assert!(subst
                .consistent_using(
                    &[n, m],
                    &[],
                    &mut TypeWork::bounded(&mut charge),
                    |_, _| Ok(true)
                )
                .is_err());
            assert_eq!(
                core::ptr::from_ref::<Type>(subst.get(Var(0)).unwrap()),
                original
            );
            let mut left = 5_000_000u64;
            let mut charge = |_: usize, _: usize, work: u64| {
                left = left.checked_sub(work).ok_or(())?;
                Ok(())
            };
            assert_eq!(
                subst
                    .consistent_using(
                        &[n, m],
                        &[],
                        &mut TypeWork::bounded(&mut charge),
                        |_, _| Ok(true)
                    )
                    .unwrap(),
                LengthState::Settled
            );
            assert_eq!(
                core::ptr::from_ref::<Type>(subst.get(Var(0)).unwrap()),
                original
            );
            drop(subst);
        })
        .unwrap()
        .join()
        .unwrap();
}
