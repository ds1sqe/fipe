use super::checked_session::{execute_metered, CheckedSession};
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::embed::Outcome;
use crate::{
    admit::{Limits, ProducerLimits, RunLimits},
    value::Value,
    vm::Machine,
};

#[test]
fn genuine_globals_repeat_and_captured_closure_keep_values_fuel_and_exact_quotas(
) {
    let mut session = CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(report)) = session.line("type Box { xs: [Maybe<Integer>; 32] }\nmake = x => { y => x + y }\nf = make 3\nk = 6\nm = k * 7\nb: Box = Box\n(b, f 4, m)") else { panic!("genuine source") };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    let nothing =
        crate::value::Prelude::new(&code.program.tables.borrow()).nothing();
    let verify = |outcome| {
        let Outcome::Done(Ok(Value::Tuple(parts))) = outcome else {
            panic!("source must finish")
        };
        assert_eq!(&parts[1..], &[Value::Int(7), Value::Int(42)]);
        let Value::Record(record) = &parts[0] else {
            panic!("Box")
        };
        let Value::Seq(parts) = &record.fields[0] else {
            panic!("repeated array")
        };
        assert_eq!(parts.len(), 32);
        assert!(parts.iter().all(|value| *value == nothing));
    };
    let mut legacy = Machine::new(None);
    verify(legacy.run(&code.program));
    let context = CompileContext::new(
        Rc::clone(&session.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    let execute = |limits| execute_metered(&session, code, &context, limits);
    let (outcome, fuel, meter) = execute(RunLimits::default());
    verify(outcome);
    assert_eq!(fuel, legacy.charged());
    let charges = meter.charges();
    let exact = RunLimits {
        nodes: charges.nodes,
        edges: charges.edges,
        members: charges.members,
        work: charges.work,
    };
    verify(execute(exact).0);
    for (limits, bound) in [
        (RunLimits { nodes: 0, ..exact }, RunBound::Nodes),
        (
            RunLimits {
                nodes: exact.nodes - 1,
                ..exact
            },
            RunBound::Nodes,
        ),
        (RunLimits { edges: 0, ..exact }, RunBound::Edges),
        (
            RunLimits {
                edges: exact.edges - 1,
                ..exact
            },
            RunBound::Edges,
        ),
        (RunLimits { work: 0, ..exact }, RunBound::Work),
        (
            RunLimits {
                work: exact.work - 1,
                ..exact
            },
            RunBound::Work,
        ),
    ] {
        let (outcome, _, meter) = execute(limits);
        assert!(matches!(
            outcome,
            Outcome::Done(Err(crate::vm::Fault {
                reason: crate::value::Reason::Budget,
                ..
            }))
        ));
        assert_eq!(meter.exhausted(), Some(bound));
    }
    verify(execute(RunLimits::default()).0);
}
