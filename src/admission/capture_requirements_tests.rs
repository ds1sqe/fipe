use crate::admission::producer::CheckedSession;
use crate::capture::Requirements;
use crate::hir::{
    self,
    host::{BodyOperation, Operation, Row},
};
use crate::meter::{
    error::RunError, interface::Limits, ProducerLimits, RunBound, RunLimits,
    RunMeter,
};
use crate::value::copy::Copier;
use alloc::{rc::Rc, vec, vec::Vec};

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn bounded_requirements_copy_preserves_original_generic_uses() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("host", "pub echo: a -> a").unwrap();
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(report) = session.line(
        "use host\nleft = host.echo 7\nright = host.echo \"s\"\n(left, right)",
    ) else {
        panic!("original source check completes without a source file request");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let executable = report.executable().unwrap();
    let original = (executable.0.program.host_contracts.as_deref().unwrap()
        as &dyn core::any::Any)
        .downcast_ref::<crate::capture::Requirements>()
        .unwrap();
    assert!(original.uses.len() >= 2);
    let tables = executable.0.program.tables.borrow();
    let prelude = crate::value::Prelude::new(&tables);
    for index in [prelude.integer.unwrap(), prelude.string.unwrap()] {
        assert!(original.uses.iter().any(|usage|
            original.sources[usage.source].member.name == "echo"
            && matches!(&usage.lowered_callable,
                hir::Type::Function {parameter, result}
                if **parameter == hir::Type::Meaning {index, arguments: Vec::new()}
                    && **result == hir::Type::Meaning {index, arguments: Vec::new()})),
            "both original concrete generic call instantiations are retained");
    }
    drop(tables);
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let copied = original
        .copied(&Copier {
            meter: Rc::clone(&meter),
        })
        .unwrap();
    assert_eq!(copied.uses, original.uses);
    assert_eq!(copied.bodies, original.bodies);
    assert_eq!(copied.operations, original.operations);
    assert_eq!(copied.rows, original.rows);
    assert_eq!(copied.row_identities, original.row_identities);
    assert_eq!(copied.sources.len(), original.sources.len());
    assert_eq!(copied.checked.len(), original.checked.len());
    for (left, right) in copied.checked.iter().zip(&original.checked) {
        assert_eq!(left.origin, right.origin);
        assert_eq!(left.value, right.value);
        assert!(Rc::ptr_eq(&left.resolved, &right.resolved));
        assert!(Rc::ptr_eq(&left.typed, &right.typed));
    }
    for (left, right) in copied.sources.iter().zip(original.sources.iter()) {
        assert!(Rc::ptr_eq(left, right));
    }
    let bodies = (0..original.bodies.len())
        .map(|index| Some(index + original.bodies.len()))
        .collect::<Vec<_>>();
    let size = original.bodies.len() * 2;
    let tables = executable.0.program.tables.borrow();
    let joined_meter = Rc::new(RunMeter::new(RunLimits::default()));
    let joined = Requirements::joined_bounded(
        Some(original),
        Some(original),
        &bodies,
        size,
        &tables,
        Rc::clone(&joined_meter),
    )
    .unwrap()
    .unwrap();
    let ordinary = Requirements::joined(
        Some(original),
        Some(original),
        &bodies,
        size,
        &tables,
    )
    .unwrap();
    assert_eq!(joined.uses, ordinary.uses);
    assert_eq!(joined.bodies, ordinary.bodies);
    assert_eq!(joined.operations, ordinary.operations);
    assert_eq!(joined.rows, ordinary.rows);
    assert_eq!(joined.row_identities, ordinary.row_identities);
    assert_eq!(joined.uses.len(), original.uses.len() * 2);
    for (own, target) in bodies.iter().enumerate() {
        let target = target.unwrap();
        assert_eq!(
            joined.bodies[target],
            original.bodies[own]
                .iter()
                .map(|index| index + original.uses.len())
                .collect::<Vec<_>>()
        );
        for (new, old) in joined.operations[target]
            .iter()
            .zip(&original.operations[own])
        {
            assert_eq!(new.usage, old.usage + original.uses.len());
            assert_eq!(new.operation, old.operation);
        }
    }
    let joined_used = joined_meter.charges();
    let joined_exact = RunLimits {
        nodes: joined_used.nodes,
        edges: joined_used.edges,
        members: joined_used.members,
        work: joined_used.work,
    };
    Requirements::joined_bounded(
        Some(original),
        Some(original),
        &bodies,
        size,
        &tables,
        Rc::new(RunMeter::new(joined_exact)),
    )
    .unwrap();
    for (bound, amount) in [
        (RunBound::Nodes, joined_used.nodes as u64),
        (RunBound::Edges, joined_used.edges as u64),
        (RunBound::Work, joined_used.work),
    ] {
        assert!(amount > 0);
        for remaining in [0, amount - 1] {
            let mut limits = joined_exact;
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
                matches!(Requirements::joined_bounded(Some(original), Some(original),
                &bodies, size, &tables, Rc::new(RunMeter::new(limits))),
                Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
            );
            assert_eq!(original.uses, copied.uses);
        }
    }
    assert!(matches!(
        Requirements::joined_bounded(
            Some(original),
            Some(original),
            &bodies,
            original.bodies.len() - 1,
            &tables,
            Rc::new(RunMeter::new(RunLimits::default()))
        ),
        Err(RunError::InvalidReference { .. })
    ));
    drop(tables);
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    original
        .copied(&Copier {
            meter: Rc::new(RunMeter::new(exact)),
        })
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
            assert!(matches!(original.copied(&Copier {
                meter: Rc::new(RunMeter::new(limits))}),
                Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound));
        }
    }
    assert_eq!(original.uses, copied.uses);
}

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn changed_row_target_invalidates_every_row_context() {
    let old = hir::DispatchRow {
        input_contract: None,
        ty: hir::Type::Function {
            parameter: alloc::boxed::Box::new(hir::Type::Parameter(7)),
            result: alloc::boxed::Box::new(hir::Type::Tuple(vec![
                hir::Type::Unit,
            ])),
        },
        declared_arity: Some(0),
        receiver: hir::Type::Unit,
        receiver_spot: None,
        argument: None,
        target: hir::Implementation::Declared(0),
    };
    let mut tables = hir::Tables::default();
    tables.dispatch.push(hir::Dispatch {
        label: "same label and row slot".into(),
        rows: vec![old.clone()],
    });
    let mut captured = Requirements::new();
    captured.row_identities.insert((0, 0), old);
    captured.rows.push(Row {
        dispatch: 0,
        row: 0,
        usage: 1,
    });
    captured.bodies.push(vec![0, 1]);
    captured.operations.push(vec![
        BodyOperation {
            usage: 0,
            operation: Operation::Source { node: 0 },
        },
        BodyOperation {
            usage: 0,
            operation: Operation::Call { block: 0 },
        },
        BodyOperation {
            usage: 1,
            operation: Operation::SelectedRow {
                block: 0,
                dispatch: 0,
                row: 0,
                receiver: hir::Type::Tuple(vec![hir::Type::Parameter(7)]),
                bindings: vec![(
                    7,
                    hir::Type::Function {
                        parameter: alloc::boxed::Box::new(hir::Type::Unit),
                        result: alloc::boxed::Box::new(hir::Type::Unit),
                    },
                )],
            },
        },
        BodyOperation {
            usage: 1,
            operation: Operation::DynamicRow {
                block: 0,
                dispatch: 0,
                row: 0,
            },
        },
        BodyOperation {
            usage: 1,
            operation: Operation::WalkedRow {
                block: 0,
                dispatch: 0,
                row: 0,
            },
        },
        BodyOperation {
            usage: 1,
            operation: Operation::ReceiverAdapter {
                dispatch: 0,
                row: 0,
            },
        },
    ]);
    let fixed = captured.operations[0][..2].to_vec();
    captured.retain_rows(&tables);
    assert_eq!(
        captured.operations[0].len(),
        6,
        "live target retains contexts"
    );
    let copier = Copier {
        meter: Rc::new(RunMeter::new(RunLimits::default())),
    };
    let original = captured.copied(&copier).unwrap();
    let mut preserved = original.copied(&copier).unwrap();
    preserved
        .retain_rows_using(
            &tables,
            Some(&Rc::new(RunMeter::new(RunLimits::default()))),
        )
        .unwrap();
    assert_eq!(preserved.rows, original.rows);
    assert_eq!(preserved.row_identities, original.row_identities);
    assert_eq!(preserved.operations, original.operations);
    assert_eq!(preserved.body_operations(0).unwrap().len(), 6);
    assert_eq!(original.rows.len(), 1);
    tables.dispatch[0].rows[0].target = hir::Implementation::Declared(1);
    captured.retain_rows(&tables);
    assert!(captured.rows().is_empty());
    assert_eq!(captured.body_operations(0).unwrap(), fixed);
    assert_eq!(captured.body_uses(0).unwrap(), [0]);

    let mut bounded = original.copied(&copier).unwrap();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    bounded.retain_rows_using(&tables, Some(&meter)).unwrap();
    assert!(bounded.rows().is_empty());
    assert_eq!(bounded.body_operations(0).unwrap(), fixed);
    assert_eq!(bounded.body_uses(0).unwrap(), [0]);
    let used = meter.charges();
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    original
        .copied(&copier)
        .unwrap()
        .retain_rows_using(&tables, Some(&Rc::new(RunMeter::new(exact))))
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
                matches!(original.copied(&copier).unwrap().retain_rows_using(
                &tables, Some(&Rc::new(RunMeter::new(limits)))),
                Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
            );
            assert_eq!(original.rows.len(), 1);
            assert_eq!(original.operations[0].len(), 6);
        }
    }
}
