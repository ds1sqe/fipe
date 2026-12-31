use super::*;
use crate::admit::producer::{CheckedReport, CheckedSession};
use crate::admit::{Limits, ProducerLimits, RunError, RunLimits};
use crate::embed::Outcome;
use crate::value::typework;
use crate::vm::shape::project_context;
use alloc::vec::Vec;

fn checked(source: &mut CheckedSession, text: &str) -> CheckedReport {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report
}
fn new_source() -> CheckedSession {
    CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "test scenario: one linear fixture and its assertions"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn original_weak_slot_completion_uses_latest_type_origin_and_reuse_refuses() {
    let mut source = new_source();
    let original = checked(&mut source, "[empty] = [[]]\nempty");
    let code = original.executable().unwrap();
    let slot = code
        .0
        .catalog
        .tables
        .borrow()
        .session_meanings
        .iter()
        .position(Option::is_none)
        .expect("actual weak Session slot");
    let mut pending =
        alloc::vec![&code.0.program.bodies[code.0.program.main].locals[0].ty];
    let setup =
        typework::Work::bounded(Rc::new(RunMeter::new(RunLimits::default())));
    let mut observed = false;
    while let Some(ty) = pending.pop() {
        if matches!(ty, Type::Session(index) if *index == slot) {
            observed = true;
        }
        crate::value::current::children(ty, &mut pending, &setup).unwrap();
    }
    assert!(
        observed,
        "actual old main result contains the unresolved witness"
    );
    let fixed = checked(&mut source, "type Token: Default {}\nimpl Token: Default { default = Self {} }\ntype Holder: Default { item: Token }\nfixed: [Token; 0] = empty\nliteral: Token = Token {}\nHolder.default");
    let target = &fixed.executable().unwrap().0.catalog;
    let token = target
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Token")
        .unwrap();
    assert!(code
        .0
        .catalog
        .generations
        .get(Space::Meaning, token)
        .is_none());
    assert_eq!(
        code.0.catalog.generations.get(Space::Session, slot),
        target.generations.get(Space::Session, slot)
    );
    assert!(matches!(&target.tables.borrow().session_meanings[slot],
        Some(Type::Meaning {index, arguments}) if *index == token && arguments.is_empty()));
    let shapes = code
        .0
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect::<Vec<_>>();
    let meter = Rc::new(RunMeter::new(RunLimits::default()));
    let references = program_generation_references(
        &code.0.program,
        &shapes,
        &[code.0.program.main],
        ReferenceOrigins::Uniform(&code.0.catalog),
        target,
        &meter,
    )
    .unwrap();
    assert!(references.contains(&(code.0.program.main, 0)));
    let used = meter.charges();
    let origins = code
        .0
        .program
        .bodies
        .iter()
        .map(|_| Rc::clone(&code.0.catalog))
        .collect::<Vec<_>>();
    program_generation_references(
        &code.0.program,
        &shapes,
        &[code.0.program.main],
        ReferenceOrigins::Bodies(&origins),
        target,
        &Rc::new(RunMeter::new(RunLimits::default())),
    )
    .unwrap();
    let refreshed = code
        .to_run(Some(target), &Rc::new(RunMeter::new(RunLimits::default())))
        .unwrap();
    assert!(Rc::ptr_eq(&refreshed.0.catalog, target));
    assert!(Rc::ptr_eq(&refreshed.0.owner, &code.0.owner));
    assert_eq!(refreshed.0.roots, code.0.roots);
    assert!(
        code.0.catalog.tables.borrow().session_meanings[slot].is_none(),
        "old accepted catalog remains frozen"
    );
    let mut ordinary = crate::vm::Machine::new(None);
    assert!(
        matches!(ordinary.run(&refreshed.0.program), Outcome::Done(Ok(crate::value::Value::Seq(values)))
        if values.is_empty())
    );
    let exact = RunLimits {
        nodes: used.nodes,
        edges: used.edges,
        members: used.members,
        work: used.work,
    };
    program_generation_references(
        &code.0.program,
        &shapes,
        &[code.0.program.main],
        ReferenceOrigins::Uniform(&code.0.catalog),
        target,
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
                matches!(program_generation_references(&code.0.program, &shapes,
                &[code.0.program.main], ReferenceOrigins::Uniform(&code.0.catalog), target,
                &Rc::new(RunMeter::new(limits))),
                Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
            );
        }
    }
    // The type/route classifier is not call-owned evidence. Project the
    // surviving old body's actual Session result, then select in the target.
    let mut installed = crate::vm::Machine::new(None);
    let setup = Rc::new(RunMeter::new(RunLimits::default()));
    let ready = prepare_program(&installed, code, &[], None, true, &setup)
        .unwrap()
        .finish(&[], &setup)
        .unwrap();
    let (old_program, owners, _lease) = ready.install(&mut installed);
    assert!(
        matches!(run_installed(&mut installed), Outcome::Done(Ok(crate::value::Value::Seq(values))) if values.is_empty())
    );
    let kept_body = old_program.main;
    let selected_from = |prepared: &PreparedProgram| {
        let program = prepared.program();
        let body = &program.bodies[kept_body];
        let shape = prepared.shapes()[kept_body].as_ref().unwrap();
        assert!(body.hidden.is_empty() && shape.parameters.is_empty());
        let proof = Rc::new(RunMeter::new(RunLimits::default()));
        let actual = project_context(
            &body.locals[0].ty,
            body,
            shape,
            &[],
            &program.tables.borrow(),
            &typework::Work::bounded(Rc::clone(&proof)),
        )
        .unwrap();
        let Type::Array { element, .. } = &actual.0[0] else {
            panic!("actual weak-result array");
        };
        assert!(matches!(&**element, Type::Meaning {index, arguments} if *index == token && arguments.is_empty()),
            "actual projected element must be the new target Meaning: {element:?}");
        assert!(
            classify_default_leaf(
                program,
                prepared.shapes(),
                (kept_body, 0),
                element,
                prepared.prelude(),
                &proof,
                Some(prepared)
            )
            .unwrap()
            .is_none(),
            "the actual newly selected written route remains nonintrinsic"
        );
        let work = typework::Work::bounded(proof);
        let tables = program.tables.borrow();
        let member =
            crate::vm::natives::default_member(&tables, &work).unwrap();
        let (member, selected) = crate::vm::defaults::selection(
            &tables,
            prepared.prelude(),
            member,
            element,
            &work,
        )
        .unwrap()
        .expect("actual written Default selection");
        assert!(matches!(
            tables.dispatch[member].rows[selected.row].target,
            hir::Implementation::Definition { .. }
        ));
        (member, selected.row)
    };
    let prepared = prepare_program(
        &installed,
        fixed.executable().unwrap(),
        &owners,
        Some(&code.0.catalog),
        false,
        &setup,
    )
    .unwrap();
    assert!(Rc::ptr_eq(&prepared.owners()[kept_body], &code.0.catalog));
    program_generation_references(
        prepared.program(),
        prepared.shapes(),
        &[kept_body],
        ReferenceOrigins::Bodies(prepared.owners()),
        target,
        &setup,
    )
    .unwrap();
    {
        let mut control = crate::vm::Machine::new(None);
        let ready = prepare_program(&control, code, &[], None, true, &setup)
            .unwrap()
            .finish(&[], &setup)
            .unwrap();
        let (_old, control_owners, _lease) = ready.install(&mut control);
        assert!(
            matches!(run_installed(&mut control), Outcome::Done(Ok(crate::value::Value::Seq(values))) if values.is_empty())
        );
        let plan = prepare_program(
            &control,
            fixed.executable().unwrap(),
            &control_owners,
            Some(&code.0.catalog),
            false,
            &setup,
        )
        .unwrap();
        let mut natives = Vec::new();
        for body in &plan.program().bodies {
            for block in &body.blocks {
                for statement in &block.statements {
                    if let crate::mir::Statement::Assign(
                        _,
                        crate::mir::Rvalue::Native { op, .. },
                    ) = statement
                    {
                        if !natives.contains(op) {
                            natives.push(*op);
                        }
                    }
                }
                if let crate::mir::Terminator::Call {
                    callee: crate::mir::Callee::Native(op),
                    ..
                } = &block.terminator
                {
                    if !natives.contains(op) {
                        natives.push(*op);
                    }
                }
            }
        }
        let (_program, _owners, _lease) =
            plan.finish(&natives, &setup).unwrap().install(&mut control);
        assert!(matches!(run_installed(&mut control), Outcome::Done(Ok(crate::value::Value::Record(holder)))
            if matches!(holder.fields.as_slice(), [crate::value::Value::Record(value)] if value.meaning == token && value.fields.is_empty())),
            "the actual demanded written default is used by the composite default");
    }
    let selected = selected_from(&prepared);
    let (member, row) = selected;
    assert!(code.0.catalog.generations.row(member, row).is_none());
    let first_row = target
        .generations
        .row(member, row)
        .expect("new target owns its selected row");
    source.withdraw(fixed.accepted().unwrap()).unwrap().unwrap();
    let replacement = checked(&mut source, "type Replacement: Default {}\nimpl Replacement: Default { default = Self {} }\ntype Holder: Default { item: Replacement }\nfixed: [Replacement; 0] = empty\nliteral: Replacement = Replacement {}\nHolder.default");
    let current = &replacement.executable().unwrap().0.catalog;
    let replacement_type = current
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Replacement")
        .unwrap();
    assert_eq!(
        replacement_type, token,
        "actual withdrawn Meaning index is reused"
    );
    let next = prepare_program(
        &installed,
        replacement.executable().unwrap(),
        &owners,
        Some(&code.0.catalog),
        false,
        &setup,
    )
    .unwrap();
    program_generation_references(
        next.program(),
        next.shapes(),
        &[kept_body],
        ReferenceOrigins::Bodies(next.owners()),
        current,
        &setup,
    )
    .unwrap();
    let fresh_selected = selected_from(&next);
    assert_eq!(
        fresh_selected,
        (member, row),
        "actual selected row index is reused"
    );
    assert_ne!(current.generations.row(member, row), Some(first_row));
    assert_ne!(
        target.generations.get(Space::Meaning, token),
        current.generations.get(Space::Meaning, token)
    );
    assert_eq!(
        selected_from(&prepared),
        selected,
        "held proof snapshot keeps its original row/type authority"
    );
    assert!(!Rc::ptr_eq(
        &prepared.program().tables,
        &next.program().tables
    ));
    assert_eq!(
        prepared.program().tables.borrow().meanings[token].label,
        "Token"
    );
    assert_eq!(
        next.program().tables.borrow().meanings[token].label,
        "Replacement"
    );
    assert!(matches!(fixed.executable().unwrap().to_run(None, &setup), Err(RunError::StaleContext {..})),
        "withdrawn literal source cannot be rebased onto reused numeric indices");
    assert!(core::ptr::eq(
        installed.program().unwrap(),
        old_program.as_ref()
    ));
    let mut other = new_source();
    let old = checked(&mut other, "[empty] = [[]]\nempty");
    let old_code = old.executable().unwrap();
    let slot = old_code
        .0
        .catalog
        .tables
        .borrow()
        .session_meanings
        .iter()
        .position(Option::is_none)
        .unwrap();
    other.withdraw(old.accepted().unwrap()).unwrap().unwrap();
    let replacement = checked(&mut other, "[other] = [[]]\nother");
    let current = &replacement.executable().unwrap().0.catalog;
    assert!(matches!(
        old_code.to_run(None, &Rc::new(RunMeter::new(RunLimits::default()))),
        Err(RunError::StaleContext { .. })
    ));
    assert!(current.tables.borrow().session_meanings.get(slot).is_some());
    assert_ne!(
        old_code.0.catalog.generations.get(Space::Session, slot),
        current.generations.get(Space::Session, slot)
    );
    let shapes = old_code
        .0
        .shapes
        .iter()
        .map(|shape| Some(Rc::clone(shape)))
        .collect::<Vec<_>>();
    assert!(matches!(
        program_generation_references(
            &old_code.0.program,
            &shapes,
            &[old_code.0.program.main],
            ReferenceOrigins::Uniform(&old_code.0.catalog),
            current,
            &Rc::new(RunMeter::new(RunLimits::default()))
        ),
        Err(RunError::StaleContext { .. })
    ));
}
