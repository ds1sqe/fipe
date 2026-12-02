use super::*;
use crate::{
    admission::{Locator, RunError, RunLimits},
    types::{SourceTypes, Type as S},
    value::{Closure, Value},
};
use alloc::{vec, vec::Vec};
#[test]
fn numeric_source_alignment_preserves_repeated_symbolic_lengths() {
    // Mechanical equation isolates source alignment; the graph test supplies
    // the genuine source creation and retained layout.
    let tables = hir::Tables::default();
    let prelude = crate::value::Prelude::new(&tables);
    let value = Value::Unit;
    let mut proof =
        Prototype::new(Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
    let array = || Type::Array {
        element: alloc::boxed::Box::new(Type::Unit),
        length: alloc::boxed::Box::new(Type::Sum(vec![
            Type::Parameter(7),
            Type::Parameter(7),
        ])),
    };
    let original = Type::Function {
        parameter: alloc::boxed::Box::new(array()),
        result: alloc::boxed::Box::new(array()),
    };
    assert!(
        proof
            .search(|proof, prefix, position, _| {
                let left = proof.source_schema(&original, 1, &tables)?;
                let right = proof.source_schema(&original, 2, &tables)?;
                assert!(proof.equation(&left.0[0], &right.0[0])?);
                let schemas = vec![(&value, 1, left), (&value, 2, right)];
                match proof.freeze_sources(&schemas, prefix)? {
                    ProofStep::Compatible => proof.consistent_values_step(
                        Vec::new(),
                        &tables,
                        &prelude,
                        &schemas,
                        position,
                    ),
                    step => Ok(step),
                }
            })
            .unwrap(),
        "alpha-equivalent numeric sources admit one shared requirement"
    );
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn numeric_source_alignment_handles_sums_roles_and_quota_replay() {
    use alloc::boxed::Box;
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn run(
        case: usize,
        reverse: bool,
        limits: RunLimits,
    ) -> (
        Result<bool, RunError>,
        crate::admission::Charges,
        Option<RunBound>,
    ) {
        let tables = hir::Tables::default();
        let prelude = crate::value::Prelude::new(&tables);
        let value = Value::Unit;
        let meter = Rc::new(RunMeter::new(limits));
        let result = (|| {
            let mut proof = Prototype::new(Rc::clone(&meter))?;
            let result = proof.search(|proof, prefix, position, _| {
                let array = |length| Type::Array {
                    element: Box::new(Type::Unit),
                    length: Box::new(length),
                };
                let sum = |id, other, constant: u64| {
                    Type::Sum(vec![
                        Type::Parameter(id),
                        Type::Parameter(other),
                        Type::Parameter(id),
                        Type::Number(constant.into()),
                    ])
                };
                let (left_type, right_type) = if case < 3 {
                    (
                        array(sum(7, 8, 3u64)),
                        array(if reverse {
                            Type::Sum(vec![
                                Type::Parameter(8),
                                Type::Parameter(7),
                                Type::Number(
                                    (if case == 2 { 4u64 } else { 3 }).into(),
                                ),
                                Type::Parameter(7),
                            ])
                        } else {
                            sum(7, 8, if case == 2 { 4 } else { 3 })
                        }),
                    )
                } else {
                    (array(Type::Parameter(7)), array(Type::Parameter(8)))
                };
                let left = proof.source_schema(&left_type, 1, &tables)?;
                let right = proof.source_schema(
                    &right_type,
                    if case == 1 || case == 5 { 1 } else { 2 },
                    &tables,
                )?;
                let n = proof.variable(1, false, 7, true)?;
                let m = proof.variable(
                    if case == 1 || case == 5 { 1 } else { 2 },
                    false,
                    if case < 3 { 7 } else { 8 },
                    true,
                )?;
                if case < 3 {
                    assert!(proof.equation(&left.0[0], &right.0[0])?);
                } else if case == 3 || case == 4 {
                    let extra = proof.variable(9, false, 99, true)?;
                    assert!(proof.equation(
                        &S::Var(n),
                        &S::Sum(vec![S::Var(m), S::Var(extra)])
                    )?);
                    if case == 4 {
                        assert!(proof
                            .equation(&S::Var(extra), &S::Number(1.into()))?);
                    }
                } else if case == 6 {
                    assert!(proof
                        .equation(&S::Var(n), &S::Rigid("session0".into()))?);
                } else {
                    assert!(proof.equation(&S::Var(n), &S::Var(m))?);
                }
                let mut schemas = if reverse {
                    vec![(&value, 2, right), (&value, 1, left)]
                } else {
                    vec![(&value, 1, left), (&value, 2, right)]
                };
                if case == 7 {
                    let other = proof.source_schema(
                        &Type::Parameter(77),
                        3,
                        &tables,
                    )?;
                    assert!(proof.equation(&S::Var(n), &other.0[0])?);
                    schemas.push((&value, 3, other));
                }
                match proof.freeze_sources(&schemas, prefix)? {
                    ProofStep::Compatible => proof.consistent_values_step(
                        Vec::new(),
                        &tables,
                        &prelude,
                        &schemas,
                        position,
                    ),
                    step => Ok(step),
                }
            });
            assert!(proof.variables.is_empty());
            assert_eq!(proof.subst, crate::types::Subst::default());
            result
        })();
        (result, meter.charges(), meter.exhausted())
    }
    for case in 0..8 {
        for reverse in [false, true] {
            let (result, used, exhausted) =
                run(case, reverse, RunLimits::default());
            assert_eq!(
                result,
                Ok(matches!(case, 0 | 1 | 3)),
                "case {case}, reverse {reverse}"
            );
            assert_eq!(exhausted, None);
            if case != 3 {
                continue;
            }
            for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
                let amount = match bound {
                    RunBound::Nodes => used.nodes as u64,
                    RunBound::Edges => used.edges as u64,
                    RunBound::Work => used.work,
                    RunBound::Members => unreachable!(),
                };
                for quota in [0, amount - 1, amount] {
                    let mut limits = RunLimits::default();
                    match bound {
                        RunBound::Nodes => {
                            limits.nodes = usize::try_from(quota).unwrap();
                        }
                        RunBound::Edges => {
                            limits.edges = usize::try_from(quota).unwrap();
                        }
                        RunBound::Work => limits.work = quota,
                        RunBound::Members => unreachable!(),
                    }
                    let (result, _, exhausted) = run(case, reverse, limits);
                    if quota == amount {
                        assert_eq!(result, Ok(true));
                        assert_eq!(exhausted, None);
                    } else {
                        assert!(
                            matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                        );
                        assert_eq!(exhausted, Some(bound));
                    }
                }
            }
        }
    }
}
#[test]
fn numeric_source_partitions_do_not_starve_later_alignments() {
    use alloc::boxed::Box;
    let tables = hir::Tables::default();
    let prelude = crate::value::Prelude::new(&tables);
    let value = Value::Unit;
    let mut proof =
        Prototype::new(Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
    let mut pending_first = false;
    let mut aligned = false;
    assert!(proof
        .search(|proof, prefix, position, _| {
            let array = |id| Type::Array {
                element: Box::new(Type::Unit),
                length: Box::new(Type::Parameter(id)),
            };
            let left = proof.source_schema(&array(7), 1, &tables)?;
            let right = proof.source_schema(&array(8), 2, &tables)?;
            let n = proof.variable(1, false, 7, true)?;
            let m = proof.variable(2, false, 8, true)?;
            let q = proof.variable(3, false, 9, true)?;
            assert!(proof.equation(
                &S::Sum(vec![S::Var(q), S::Var(q)]),
                &S::Sum(vec![S::Var(n), S::Var(m)])
            )?);
            let schemas = vec![(&value, 1, left), (&value, 2, right)];
            let step = match proof.freeze_sources(&schemas, prefix)? {
                ProofStep::Compatible => proof.consistent_values_step(
                    Vec::new(),
                    &tables,
                    &prelude,
                    &schemas,
                    position,
                )?,
                step => step,
            };
            pending_first |= prefix == [0] && step == ProofStep::NumericPending;
            aligned |= prefix == [1] && step == ProofStep::Compatible;
            Ok(step)
        })
        .unwrap());
    assert!(pending_first && aligned);
    assert!(proof.variables.is_empty());
    assert_eq!(proof.subst, crate::types::Subst::default());
}
#[test]
fn source_alignment_preserves_scopes_injectivity_and_abstract_structure() {
    let tables = hir::Tables::default();
    let value = Value::Unit;
    for case in 0..5 {
        let mut proof =
            Prototype::new(Rc::new(RunMeter::new(RunLimits::default())))
                .unwrap();
        proof.meter.edges(3).unwrap();
        proof.images.push((1, 7, 10));
        proof.images.push((2, 7, 10));
        proof.images.push((1, 8, 10));
        let first = proof
            .source_schema(&Type::Parameter(7), 1, &tables)
            .unwrap();
        let shared = proof
            .source_schema(&Type::Parameter(7), 2, &tables)
            .unwrap();
        let other = proof
            .source_schema(&Type::Parameter(7), 3, &tables)
            .unwrap();
        assert_eq!(first.0, shared.0);
        assert_ne!(first.0, other.0);
        if case == 1 {
            assert!(proof.equation(&first.0[0], &other.0[0]).unwrap());
        }
        if case == 2 {
            assert!(proof.equation(&first.0[0], &S::Unit).unwrap());
        }
        if case == 3 {
            assert!(proof
                .equation(&first.0[0], &S::Tuple(vec![S::Unit]))
                .unwrap());
        }
        let second = proof
            .source_schema(&Type::Parameter(8), 1, &tables)
            .unwrap();
        if case == 4 {
            assert!(proof.equation(&first.0[0], &second.0[0]).unwrap());
        }
        let schemas = vec![
            (&value, 1, first),
            (&value, 2, shared),
            (&value, 3, other),
            (&value, 1, second),
        ];
        assert_eq!(
            proof.freeze_sources(&schemas, &[]).unwrap()
                == ProofStep::Compatible,
            case < 2
        );
        assert!(matches!(
            proof.convert(
                &Type::Parameter(7),
                PrototypeNamespace::Image(2),
                true,
                &tables
            ),
            Err(RunError::InvalidInputReference { .. })
        ));
        assert_eq!(proof.meter.exhausted(), None);
    }
}
#[test]
fn a_late_source_specialization_rejects_only_its_choice() {
    let mut proof =
        Prototype::new(Rc::new(RunMeter::new(RunLimits::default()))).unwrap();
    let tables = hir::Tables::default();
    let value = Value::Unit;
    let mut saw_conflict = false;
    let mut saw_success = false;
    assert!(proof
        .search(|proof, prefix, _, _| {
            if prefix.is_empty() {
                return Ok(ProofStep::Choice(2));
            }
            let source =
                proof.source_schema(&Type::Parameter(7), 0, &tables)?;
            if prefix == [0] {
                assert!(proof.equation(&source.0[0], &S::Unit)?);
            }
            if proof.freeze_sources(&[(&value, 0, source)], &[])?
                == ProofStep::Compatible
            {
                saw_success = true;
                Ok(ProofStep::Compatible)
            } else {
                saw_conflict = true;
                Ok(ProofStep::Contradiction)
            }
        })
        .unwrap());
    assert!(saw_conflict && saw_success);
    assert!(proof.variables.is_empty());
    assert_eq!(proof.meter.exhausted(), None);
}
#[test]
fn prefix_rounds_do_not_starve_later_choices_and_restore_at_every_quota() {
    fn run(
        limits: RunLimits,
    ) -> (
        Result<bool, RunError>,
        crate::admission::Charges,
        Option<RunBound>,
    ) {
        let meter = Rc::new(RunMeter::new(limits));
        let result = (|| {
            let mut proof = Prototype::new(Rc::clone(&meter))?;
            let base = proof.variable(0, false, 99, false)?;
            assert!(proof.equation(&S::Var(base), &S::Unit)?);
            let original = proof.subst.clone();
            let lengths = (proof.variables.len(), proof.next_scope);
            let mut saw_later = false;
            let mut first_pending = 0;
            let result = proof.search(|proof, prefix, position, allowance| {
                let var = proof.variable(1, false, 100, false)?;
                assert!(proof.equation(&S::Var(var), &S::Unit)?);
                proof.next_scope = 2;
                match prefix {
                    [0] => {
                        first_pending += 1;
                        Ok(ProofStep::NumericPending)
                    }
                    [1] if allowance < 4 => Ok(ProofStep::Discovering),
                    [] | [1] => Ok(ProofStep::Choice(2)),
                    [1, 0] => Ok(ProofStep::Contradiction),
                    [1, 1] => {
                        saw_later = true;
                        Ok(if position < 2 {
                            ProofStep::NumericPending
                        } else {
                            ProofStep::Compatible
                        })
                    }
                    _ => unreachable!("prefix-relative choices"),
                }
            });
            assert_eq!(proof.subst, original);
            assert_eq!((proof.variables.len(), proof.next_scope), lengths);
            if result.is_ok() {
                assert!(saw_later && first_pending >= 3);
            }
            result
        })();
        (result, meter.charges(), meter.exhausted())
    }
    let (result, used, exhausted) = run(RunLimits::default());
    assert_eq!(result, Ok(true));
    assert_eq!(exhausted, None);
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let amount = match bound {
            RunBound::Nodes => used.nodes as u64,
            RunBound::Edges => used.edges as u64,
            RunBound::Work => used.work,
            RunBound::Members => unreachable!(),
        };
        for quota in [0, amount - 1, amount] {
            let mut limits = RunLimits::default();
            match bound {
                RunBound::Nodes => {
                    limits.nodes = usize::try_from(quota).unwrap();
                }
                RunBound::Edges => {
                    limits.edges = usize::try_from(quota).unwrap();
                }
                RunBound::Work => limits.work = quota,
                RunBound::Members => unreachable!(),
            }
            let (result, _, exhausted) = run(limits);
            if quota == amount {
                assert_eq!(result, Ok(true));
                assert_eq!(exhausted, None);
            } else {
                assert!(
                    matches!(result,Err(RunError::LimitExceeded {bound:actual,..}) if actual==bound)
                );
                assert_eq!(exhausted, Some(bound));
            }
        }
    }
}
#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
fn every_replay_outcome_restores_the_same_baseline_and_drops_deep_trials() {
    extern crate std;
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let value = Value::Unit;
            let closure = Closure {
                body: 0,
                captures: Vec::new(),
                meanings: Vec::new(),
                filled: Vec::new(),
                guards: Vec::new(),
            };
            let mut deep = SourceTypes(vec![S::Unit]);
            for _ in 0..20_000 {
                let parts = core::mem::take(&mut deep.0);
                deep.0.push(S::Tuple(parts));
            }
            for outcome in 0..7 {
                let meter = Rc::new(RunMeter::new(RunLimits::default()));
                let mut proof = Prototype::new(Rc::clone(&meter)).unwrap();
                let mut tables = hir::Tables::default();
                tables.session_meanings.push(None);
                let base = proof.variable(0, false, 99, false).unwrap();
                assert!(proof.equation(&S::Var(base), &S::Unit).unwrap());
                proof.retain(&value, &Type::Unit, &tables).unwrap();
                let original = proof.subst.clone();
                let lengths = (
                    proof.variables.len(),
                    proof.sessions.len(),
                    proof.retained.len(),
                    proof.images.len(),
                    proof.obligations.len(),
                    proof.next_scope,
                );
                let result = proof.replay(|proof| {
                    let var = proof.variable(7, false, 100, false)?;
                    proof.convert(
                        &Type::Session(0),
                        PrototypeNamespace::Image(7),
                        true,
                        &tables,
                    )?;
                    proof.meter.edges(2)?;
                    proof.retained.push((&raw const closure, 7));
                    proof.images.push((7, 100, 7));
                    proof.retain(&value, &Type::Unit, &tables)?;
                    proof.next_scope = 8;
                    assert!(proof.equation(&S::Var(var), &deep.0[0])?);
                    match outcome {
                        0 => Ok(ProofStep::Choice(2)),
                        1 => Ok(ProofStep::Discovering),
                        2 => Ok(ProofStep::NumericPending),
                        3 => Ok(ProofStep::Compatible),
                        4 => Ok(ProofStep::Contradiction),
                        5 => Err(RunError::InvalidInputReference {
                            at: Locator::default(),
                        }),
                        _ => {
                            proof
                                .meter
                                .work(u64::MAX)
                                .map_err(RunError::from)?;
                            unreachable!()
                        }
                    }
                });
                assert_eq!(proof.subst, original);
                assert_eq!(
                    (
                        proof.variables.len(),
                        proof.sessions.len(),
                        proof.retained.len(),
                        proof.images.len(),
                        proof.obligations.len(),
                        proof.next_scope
                    ),
                    lengths
                );
                if outcome == 5 {
                    assert!(matches!(
                        result,
                        Err(RunError::InvalidInputReference { .. })
                    ));
                    assert_eq!(meter.exhausted(), None);
                } else if outcome == 6 {
                    assert!(matches!(
                        result,
                        Err(RunError::LimitExceeded {
                            bound: RunBound::Work,
                            ..
                        })
                    ));
                } else {
                    assert!(result.is_ok());
                }
                assert!(matches!(proof.subst.apply(&S::Var(base)), S::Unit));
                drop(proof);
            }
            drop(deep);
        })
        .unwrap()
        .join()
        .unwrap();
}
