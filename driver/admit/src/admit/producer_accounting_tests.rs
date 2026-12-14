use super::checked_session::{execute_metered, CheckedSession};
use super::preparation::CompileContext;
use super::*;
use crate::check;
use crate::embed::Outcome;
use crate::{
    admit::{Limits, PrepareError, ProducerLimits, RunLimits},
    value::Value,
    vm::Machine,
};
#[test]
fn original_compile_fuel_zero_exact_and_one_less_are_independent_of_proofs() {
    let declarations = crate::decl::Declarations::new();
    let text = "Compile (1 + 2)";
    let module = crate::parse::parse(crate::lex::lex(text)).unwrap();
    let exact = (0..128)
        .find(|budget| {
            check::check(
                &module,
                &declarations,
                &[],
                check::Options {
                    compile_budget: *budget,
                    ..check::Options::default()
                },
            )
            .is_ok()
        })
        .expect("bounded ordinary fuel control");
    assert!(exact > 0);
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(Ok(prefix)) = checked.line("x = 1") else {
        panic!("original prefix")
    };
    let ticket = prefix.accepted().unwrap().clone();
    let catalog =
        Rc::clone(checked.owner.published.borrow().latest.as_ref().unwrap());
    for budget in [0, exact - 1] {
        checked.source.compile_budget(budget);
        let Outcome::Done(Ok(report)) = checked.line(text) else {
            panic!("fuel is not a preparation quota error")
        };
        assert!(report.executable().is_none());
        assert!(report.diagnostics().iter().any(|error| matches!(
            error,
            check::Error::Compile {
                reason: crate::value::Reason::Budget,
                ..
            }
        )));
        assert_eq!(checked.source.source(), "x = 1\n\n");
        assert!(Rc::ptr_eq(
            checked.owner.published.borrow().latest.as_ref().unwrap(),
            &catalog
        ));
    }
    let limits = checked.limits;
    checked.limits = ProducerLimits { work: 0, ..limits };
    assert!(matches!(
        checked.line(text),
        Outcome::Done(Err(PrepareError::LimitExceeded {
            bound: RunBound::Work
        }))
    ));
    assert_eq!(checked.source.source(), "x = 1\n\n");
    assert!(Rc::ptr_eq(
        checked.owner.published.borrow().latest.as_ref().unwrap(),
        &catalog
    ));
    checked.limits = limits;
    assert!(checked.withdraw(&ticket).unwrap().is_some());
    checked.source.compile_budget(exact);
    let Outcome::Done(Ok(report)) = checked.line(text) else {
        panic!("exact ordinary fuel")
    };
    assert!(
        report.diagnostics().is_empty(),
        "exact fuel={exact}: {:?}",
        report.diagnostics()
    );
    assert!(report.executable().is_some());
}

#[test]
fn repeated_resource_free_packs_share_proof_quota_without_changing_fuel() {
    let mut checked = CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let source = "type Key where self.inspect: Integer\ntype A: Key { n: Integer }\nimpl A: Key { inspect = self => self.n }\nf: Key -> Key = x => x\n(f (A 1), f (A 2))";
    let Outcome::Done(Ok(report)) = checked.line(source) else {
        panic!("genuine pack source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let code = &report.executable().unwrap().0;
    assert!(!code.program.tables.borrow().has_resources);
    let mut legacy = Machine::new(None);
    assert!(matches!(
        legacy.run(&code.program),
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    let context = CompileContext::new(
        Rc::clone(&checked.owner),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        Limits::default(),
    );
    let execute = |limits| execute_metered(&checked, code, &context, limits);
    let (outcome, fuel, meter) = execute(RunLimits::default());
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Tuple(_)))));
    assert_eq!(fuel, legacy.charged());
    let exact = meter.charges();
    assert!(exact.nodes > 0 && exact.edges > 0 && exact.work > 0);
    let exact_limits = RunLimits {
        nodes: exact.nodes,
        edges: exact.edges,
        members: exact.members,
        work: exact.work,
    };
    assert!(matches!(
        execute(exact_limits).0,
        Outcome::Done(Ok(Value::Tuple(_)))
    ));
    for limits in [
        RunLimits {
            nodes: 0,
            ..RunLimits::default()
        },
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
        let (outcome, _, meter) = execute(limits);
        assert!(matches!(outcome, Outcome::Done(Err(_))));
        assert!(meter.exhausted().is_some());
    }
}
