use super::checked_session::{CheckedReport, CheckedSession};
use super::preparation::CompileContext;
use super::{query_charge_tests::session, *};
use crate::check;
use crate::check::Preparation;
use crate::{
    admit::{Limits, ProducerLimits},
    embed::Outcome,
    value::copy::Copier,
};

fn report(
    outcome: Outcome<Result<CheckedReport, super::super::PrepareError>>,
) -> CheckedReport {
    let Outcome::Done(Ok(report)) = outcome else {
        panic!("genuine checked source")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report
}
#[test]
fn nominal_roles_survive_bounded_copy_and_physical_program_use() {
    let mut session = session();
    let checked =
        report(session.line(
            "type Ring<T,n> { value: T }\nx: Ring<Integer,3> = Ring 7\nx",
        ));
    let code = &checked.executable().unwrap().0;
    let tables = code.catalog.tables.borrow();
    assert!(tables.meanings.iter().all(
        |meaning| meaning.parameters.len() == meaning.parameter_kinds.len()
    ));
    let original = tables
        .meanings
        .iter()
        .find(|meaning| meaning.label == "Ring")
        .unwrap();
    assert_eq!(original.parameter_kinds, [true, false]);
    let meter = Rc::new(RunMeter::new(ProducerLimits::default()));
    let copied = Copier {
        meter: Rc::clone(&meter),
    }
    .meaning(original)
    .unwrap();
    assert_eq!(&copied, original);
    let used = meter.charges();
    let exact = ProducerLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    assert_eq!(
        Copier {
            meter: Rc::new(RunMeter::new(exact))
        }
        .meaning(original)
        .unwrap(),
        copied
    );
    for bound in [RunBound::Nodes, RunBound::Edges, RunBound::Work] {
        let mut limits = exact;
        match bound {
            RunBound::Nodes => limits.nodes -= 1,
            RunBound::Edges => limits.edges -= 1,
            RunBound::Work => limits.work -= 1,
            RunBound::Members => unreachable!(),
        }
        assert_eq!(
            Copier {
                meter: Rc::new(RunMeter::new(limits))
            }
            .meaning(original),
            Err(bound)
        );
    }
    drop(tables);
    let mut machine = crate::vm::Machine::new(None);
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &code.program,
        |_, program, _| {
            assert!(program
                .tables
                .borrow()
                .meanings
                .iter()
                .any(|meaning| meaning.label == "Ring"
                    && meaning.parameter_kinds == [true, false]));
            Ok::<_, super::super::PrepareError>(())
        },
    )
    .unwrap();
    assert!(matches!(
        outcome,
        Outcome::Done(Ok(crate::value::Value::Record(_)))
    ));
}
#[test]
fn role_precharge_failure_preserves_original_acceptance_and_index() {
    let mut session = session();
    let base = report(session.line("seed = 7\nseed"));
    let ticket = base.accepted().unwrap().clone();
    let code = base.executable().unwrap();
    let before_source = String::from(session.source.source());
    let before_lines = session.source.lines().count();
    let before = Copier {
        meter: Rc::new(RunMeter::new(ProducerLimits::default())),
    }
    .tables(&session.source.admission_tables().unwrap())
    .unwrap();
    let before_revision = session.owner.published.borrow().next_revision;
    let before_generation = session.owner.published.borrow().next_generation;
    let context = CompileContext::new(
        Rc::clone(&session.owner),
        Rc::new(RunMeter::new(ProducerLimits {
            edges: 0,
            ..ProducerLimits::default()
        })),
        Limits::default(),
    );
    let source =
        "type Phantom<T,n> { value: T }\nx: Phantom<Integer,3> = Phantom 7\nx";
    let mut generous = CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let _positive = report(generous.line(source));
    let Outcome::Done(raw) = session.source.admission_line(source, &context)
    else {
        panic!("no file request")
    };
    assert!(context.is_failed());
    assert!(raw.accepted.is_none());
    assert!(raw.unit.is_none());
    assert_eq!(context.meter().exhausted(), Some(RunBound::Edges));
    assert_eq!(session.source.source(), before_source);
    assert_eq!(session.source.lines().count(), before_lines);
    assert_eq!(&*session.source.admission_tables().unwrap(), &before);
    assert!(Rc::ptr_eq(
        session.owner.published.borrow().latest.as_ref().unwrap(),
        &code.0.catalog
    ));
    assert_eq!(
        session.owner.published.borrow().next_revision,
        before_revision
    );
    assert_eq!(
        session.owner.published.borrow().next_generation,
        before_generation
    );
    assert!(
        session.withdraw(&ticket).unwrap().is_some(),
        "original Last and accepted ticket survive exact precharge refusal"
    );
}
#[test]
fn nominal_roles_follow_shared_table_meanings_across_body_join() {
    let mut source =
        crate::session::Session::new(crate::decl::Declarations::new());
    let mut machine = crate::vm::Machine::new(None);
    let Outcome::Done(first) = source.line(
        "type Earlier<n> { value: Integer }\nx: Earlier<2> = Earlier 7\nx",
    ) else {
        panic!("original first source")
    };
    assert!(first.diagnostics.is_empty(), "{:?}", first.diagnostics);
    let first = crate::compile::admission::compile(
        first.unit.as_ref().unwrap(),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    assert!(matches!(
        machine.run(&first.program),
        Outcome::Done(Ok(crate::value::Value::Record(_)))
    ));
    let (earlier, roles) = {
        let tables = machine.program().unwrap().tables.borrow();
        let index = tables
            .meanings
            .iter()
            .position(|meaning| meaning.label == "Earlier")
            .unwrap();
        (index, tables.meanings[index].parameter_kinds.clone())
    };
    assert_eq!(roles, [false]);
    let Outcome::Done(second) = source
        .line("type Ring<T,n> { value: T }\ny: Ring<Integer,3> = Ring 8\ny")
    else {
        panic!("original second source")
    };
    assert!(second.diagnostics.is_empty(), "{:?}", second.diagnostics);
    let second = crate::compile::admission::compile(
        second.unit.as_ref().unwrap(),
        Rc::new(RunMeter::new(ProducerLimits::default())),
        crate::capture::requirements,
    )
    .unwrap();
    let original_tables = Rc::clone(&first.program.tables);
    assert!(
        Rc::ptr_eq(&original_tables, &second.program.tables),
        "genuine source lines share the original table owner"
    );
    let mut remapped = false;
    let outcome = crate::vm::retained::evaluate_prepared(
        &mut machine,
        &second.program,
        |_, program, mapping| {
            assert!(Rc::ptr_eq(&original_tables, &program.tables));
            remapped =
                mapping.iter().enumerate().any(|(original, physical)| {
                    physical.is_some_and(|physical| physical != original)
                });
            let tables = program.tables.borrow();
            assert_eq!(tables.meanings[earlier].parameter_kinds, roles);
            assert!(tables
                .meanings
                .iter()
                .any(|meaning| meaning.label == "Ring"
                    && meaning.parameter_kinds == [true, false]));
            Ok::<_, super::super::PrepareError>(())
        },
    )
    .unwrap();
    assert!(
        remapped,
        "nonempty machine joins real compiler bodies into physical indices"
    );
    assert!(matches!(
        outcome,
        Outcome::Done(Ok(crate::value::Value::Record(_)))
    ));
}
