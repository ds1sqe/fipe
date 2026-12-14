use super::constant::{constant, constant_with_meter};
use super::demanded::known;
use crate::meter::{RunBound, RunLimits, RunMeter};
use crate::value::copy::tables::Constants;
use crate::{embed::Outcome, value::Value, vm::Machine};
use alloc::rc::Rc;

#[test]
fn exact_big_range_reserves_both_copies_before_preparation() {
    let source = "9".repeat(512);
    let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
    let unit = crate::check::check(
        &module,
        &crate::decl::Declarations::new(),
        &[],
        crate::check::Options::default(),
    )
    .unwrap();
    let program = crate::check::program(&unit);
    let mut machine = Machine::new(None);
    let Outcome::Done(Ok(value @ Value::Big(_))) = machine.run(&program) else {
        panic!("genuine large Integer source")
    };
    let expected = known(&value, &program.tables.borrow(), None).unwrap();
    let meter = RunMeter::new(RunLimits::default());
    let actual = known(&value, &program.tables.borrow(), Some(&meter)).unwrap();
    assert_eq!(actual.range, expected.range);
    let exact = meter.charges();
    assert!(known(
        &value,
        &program.tables.borrow(),
        Some(&RunMeter::new(RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: 0,
            work: exact.work
        }))
    )
    .is_ok());
    for (limits, bound) in [
        (
            RunLimits {
                nodes: exact.nodes - 1,
                ..RunLimits::default()
            },
            RunBound::Nodes,
        ),
        (
            RunLimits {
                edges: exact.edges - 1,
                ..RunLimits::default()
            },
            RunBound::Edges,
        ),
        (
            RunLimits {
                work: exact.work - 1,
                ..RunLimits::default()
            },
            RunBound::Work,
        ),
        (
            RunLimits {
                work: 0,
                ..RunLimits::default()
            },
            RunBound::Work,
        ),
    ] {
        assert!(
            matches!(known(&value, &program.tables.borrow(), Some(&RunMeter::new(limits))), Err(crate::meter::PrepareError::LimitExceeded { bound: actual }) if actual == bound)
        );
    }
}

#[test]
fn compile_constant_copy_is_iterative_and_checks_each_limit() {
    let value = Value::Tuple(Rc::new(alloc::vec![
        Value::text("constant"),
        Value::Int(7)
    ]));
    let meter = RunMeter::new(RunLimits::default());
    let copied = constant_with_meter(&value, Some(&meter)).unwrap().unwrap();
    assert_eq!(Some(copied.clone()), constant(&value));
    let exact = meter.charges();
    drop(Constants(alloc::vec![copied]));
    assert!(constant_with_meter(
        &value,
        Some(&RunMeter::new(RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: 0,
            work: exact.work
        }))
    )
    .is_ok());
    for limits in [
        RunLimits {
            nodes: exact.nodes - 1,
            ..RunLimits::default()
        },
        RunLimits {
            edges: exact.edges - 1,
            ..RunLimits::default()
        },
        RunLimits {
            work: exact.work - 1,
            ..RunLimits::default()
        },
    ] {
        assert!(
            constant_with_meter(&value, Some(&RunMeter::new(limits))).is_err()
        );
    }
    let mut dag = Value::Int(1);
    for _ in 0..48 {
        dag = Value::Tuple(Rc::new(alloc::vec![dag.clone(), dag]));
    }
    assert!(constant_with_meter(
        &dag,
        Some(&RunMeter::new(RunLimits {
            nodes: 128,
            ..RunLimits::default()
        }))
    )
    .is_err());
}
