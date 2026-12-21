use crate::meter::{
    declarations::Limits, ProducerLimits, RunBound, RunError, RunLimits,
    RunMeter,
};
use crate::vm::merge::{merge_with_map, prepare};
use alloc::rc::Rc;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn prepared_join_reuses_original_mapping_without_mutating_kept_program() {
    let mut source = crate::admit::producer::CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(Ok(first)) =
        source.line("type Box<T> { value: T }\nfirst = x => Box x\nfirst 7")
    else {
        panic!("original first source");
    };
    assert!(first.diagnostics().is_empty(), "{:?}", first.diagnostics());
    let first = first.into_executable().unwrap();
    let kept = prepare(
        None,
        &first.0.program,
        true,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let crate::embed::Outcome::Done(Ok(second)) =
        source.line("second = x => first x\n(second \"s\", first 8)")
    else {
        panic!("original later source");
    };
    assert!(
        second.diagnostics().is_empty(),
        "{:?}",
        second.diagnostics()
    );
    let second = second.into_executable().unwrap();
    assert!(Rc::ptr_eq(&first.0.owner, &second.0.owner));
    assert!(!Rc::ptr_eq(&first.0.catalog, &second.0.catalog));
    let body_storage = kept.program().bodies.as_ptr();
    let constants_storage = kept.program().constants.as_ptr();
    let tables = Rc::as_ptr(&kept.program().tables);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let joined =
        prepare(Some(kept.program()), &second.0.program, false, &meter)
            .unwrap();
    assert!(!joined.fresh);
    let mut ordinary = kept.program().clone();
    ordinary.tables = Rc::clone(&second.0.program.tables);
    let mut ordinary = Some(Rc::new(ordinary));
    let (fresh, mapping) = merge_with_map(&mut ordinary, &second.0.program);
    assert!(!fresh);
    assert_eq!(joined.mapping, mapping);
    let ordinary_program = ordinary.as_ref().unwrap();
    assert_eq!(joined.program().bodies, ordinary_program.bodies);
    assert_eq!(joined.program().constants, ordinary_program.constants);
    assert_eq!(joined.program().definitions, ordinary_program.definitions);
    assert_eq!(joined.program().tests, ordinary_program.tests);
    assert_eq!(joined.program().globals, ordinary_program.globals);
    assert_eq!(joined.program().inits, ordinary_program.inits);
    assert_eq!(joined.program().main, ordinary_program.main);
    assert_eq!(
        joined.program().receiver_adapters,
        ordinary_program.receiver_adapters
    );
    assert_eq!(
        joined.program().receiver_contexts,
        ordinary_program.receiver_contexts
    );
    assert!(
        joined
            .mapping
            .iter()
            .enumerate()
            .any(|(own, target)| target.is_some_and(|target| target != own)),
        "actual nonidentity physical body mapping"
    );
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    prepare(
        Some(kept.program()),
        &second.0.program,
        false,
        &Rc::new(RunMeter::new(exact)),
    )
    .unwrap();
    for (bound, amount) in [
        (RunBound::Nodes, used.nodes as u64),
        (RunBound::Edges, used.edges as u64),
        (RunBound::Work, used.work),
    ] {
        assert!(amount > 0);
        for remaining in [0, amount - 1] {
            let mut limits = exact;
            match bound {
                RunBound::Nodes => {
                    limits.nodes = usize::try_from(remaining).unwrap();
                }
                RunBound::Edges => {
                    limits.edges = usize::try_from(remaining).unwrap();
                }
                RunBound::Work => limits.work = remaining,
                RunBound::Members => unreachable!(),
            }
            assert!(
                matches!(prepare(Some(kept.program()), &second.0.program, false,
                &Rc::new(RunMeter::new(limits))),
                Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
            );
            assert_eq!(kept.program().bodies.as_ptr(), body_storage);
            assert_eq!(kept.program().constants.as_ptr(), constants_storage);
            assert_eq!(Rc::as_ptr(&kept.program().tables), tables);
        }
    }
    let expected_main = joined.program().main;
    let expected_bodies = joined.program().bodies.len();
    let (committed, committed_mapping, fresh) = joined.into_parts();
    assert!(!fresh);
    assert_eq!(committed.main, expected_main);
    assert_eq!(committed.bodies.len(), expected_bodies);
    assert_eq!(committed_mapping, mapping);
    let mut committed = Some(committed);
    crate::vm::release_program(&mut committed);
    crate::vm::release_program(&mut ordinary);
}
