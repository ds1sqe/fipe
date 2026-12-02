use super::*;
use crate::admission::RunLimits;
use crate::meter::RunMeter;
fn render(
    value: &Value,
    tables: &hir::Tables,
    meter: &RunMeter,
) -> Result<String, Reason> {
    show_with(value, tables, &mut |amount| {
        meter.reserve(amount).map_err(|_| Reason::Budget)
    })
}
#[test]
fn metered_spelling_matches_ordinary_and_refuses_before_expansion() {
    let tables = hir::Tables::default();
    let value = Value::Tuple(Rc::new(alloc::vec![
        Value::text("a\n\"\u{7f}"),
        Value::Int(-17),
        Value::F64(0.5)
    ]));
    let meter = RunMeter::new(RunLimits::default());
    assert_eq!(
        render(&value, &tables, &meter).unwrap(),
        show(&value, &tables)
    );
    let exact = meter.charges();
    assert!(render(
        &value,
        &tables,
        &RunMeter::new(RunLimits {
            nodes: exact.nodes,
            edges: exact.edges,
            members: 0,
            work: exact.work
        })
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
        assert!(render(&value, &tables, &RunMeter::new(limits)).is_err());
    }
    let mut dag = Value::Int(1);
    for _ in 0..48 {
        dag = Value::Tuple(Rc::new(alloc::vec![dag.clone(), dag]));
    }
    assert!(render(
        &dag,
        &tables,
        &RunMeter::new(RunLimits {
            work: 256,
            ..RunLimits::default()
        })
    )
    .is_err());
    let invalid = Value::Record(Rc::new(Record {
        meaning: 0,
        constructor: 0,
        fields: Vec::new(),
    }));
    assert!(matches!(
        render(&invalid, &tables, &RunMeter::new(RunLimits::default())),
        Err(Reason::Host(_))
    ));
}
