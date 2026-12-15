//! Recovery after failed checks and readiness of dependent definitions.

use super::*;

#[test]
fn recovery_only_dependencies_withhold_units_without_repeating_diagnostics() {
    for (setup, use_value) in [
        ("packed = foreign.accept (foreign.Cell 1)", "packed"),
        ("packed = foreign.accept (foreign.Cell 1)", "alias = packed"),
        ("packed = foreign.accept (foreign.Cell 1)", "f = _ => packed"),
        ("(left, right) = (foreign.accept (foreign.Cell 1), 2)", "left"),
        ("type Local { n: Integer }\nimpl Local { get = self => self.n }\nblocked = foreign.accept (foreign.Cell 1)", "(Local 1).get"),
        ("type Local { n: Integer }\nimpl Local { n => Self { n: n } }\nblocked = foreign.accept (foreign.Cell 1)", "Local 1"),
        ("type Local { n: Integer = 1 }\nblocked = foreign.accept (foreign.Cell 1)", "Local"),
        ("type Local: Eq { n: Integer }\nimpl Local: Eq { eq = other self => True }\nblocked = foreign.accept (foreign.Cell 1)", "(Local 1) == (Local 2)"),
        ("type Local: Eq { n: Integer }\nimpl Local: Eq { eq = other self => True }\nblocked = foreign.accept (foreign.Cell 1)", "same (Local 1) (Local 2)"),
        ("type Local: Show { n: Integer }\nimpl Local: Show { show = self => \"local\" }\nblocked = foreign.accept (foreign.Cell 1)", "rendered: String = Local 1"),
    ] {
        let (mut session, mut machine) = recovery_session();
        let report = ok(&mut session, setup);
        assert!(report.unit.is_none(), "{setup}");
        assert!(report.accepted.is_some());
        let before = session.source().to_owned();
        let report = done(session.query(use_value));
        assert_eq!(report.diagnostics, [], "{use_value}");
        let typed = report.typed.as_ref().unwrap();
        if use_value.starts_with("rendered:") {
            assert!(typed.casts.iter().flatten().filter_map(|cast| cast.operation.as_ref()).any(|op| matches!(op.selected, fipe::typed::Selected::Value { origin: Origin::Line(_), .. })), "real prior-line cast operation required");
        }
        if use_value.starts_with("same ") {
            assert!(typed.dispatch.iter().flat_map(|d| &d.rows).any(|row| matches!(row.selected, fipe::typed::Selected::Value { origin: Origin::Line(_), .. })), "real prior-line dispatch row required");
        }
        assert!(report.unit.is_none(), "{use_value}");
        assert!(report.accepted.is_none());
        assert_eq!(session.source(), before);
        let report = ok(&mut session, use_value);
        assert!(report.unit.is_none(), "{use_value}");
        assert!(report.accepted.is_some());
        assert_eq!(run_recovery_line(&mut session, &mut machine, "keep"), Value::Int(7));
    }
}

#[test]
fn recovery_type_data_and_unused_defaults_do_not_block_healthy_emission() {
    let (mut session, mut machine) = recovery_session();
    let report = ok(&mut session, "type Local { n: Integer = 1 }\nimpl Local { get = self => self.n }\nblocked = foreign.accept (foreign.Cell 1)");
    assert!(report.unit.is_none());
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "(Local 2).n"),
        Value::Int(2)
    );
    run_recovery_line(&mut session, &mut machine, "identity = x => x");
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "identity keep"),
        Value::Int(7)
    );
}

#[test]
fn recovery_readiness_survives_clone_withdraw_and_redefinition() {
    let (mut session, mut machine) = recovery_session();
    let recovered =
        ok(&mut session, "packed = foreign.accept (foreign.Cell 1)");
    let mut cloned = session.clone();
    let report = ok(&mut cloned, "packed");
    assert!(report.unit.is_none());
    assert!(session.withdraw(recovered.accepted.unwrap()).is_some());
    let report = done(session.query("packed"));
    assert!(!report.diagnostics.is_empty());
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "packed = keep"),
        Value::Unit
    );
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "packed"),
        Value::Int(7)
    );
    assert!(done(cloned.query("packed")).unit.is_none());
}

#[test]
fn recovery_preparation_preserves_earlier_defaults_and_weak_queries() {
    let (mut session, mut machine) = recovery_session();
    run_recovery_line(
        &mut session,
        &mut machine,
        "type R { a: Integer = keep, b: Integer = (a + keep), c: Integer = 0 }",
    );
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "(R).b"),
        Value::Int(14)
    );
    let reordered = ok(&mut session, "r = R { c: 0, a: 3 }");
    let program = check::program(reordered.unit.as_ref().unwrap());
    assert!(matches!(
        machine.run(&program),
        Outcome::Done(Ok(Value::Unit))
    ));
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "r.b"),
        Value::Int(10)
    );
    run_recovery_line(
        &mut session,
        &mut machine,
        "f = (width = keep) (cols = (width + 1)) => cols",
    );
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "f"),
        Value::Int(8)
    );
    run_recovery_line(
        &mut session,
        &mut machine,
        "type Inner { n: Integer = keep }",
    );
    run_recovery_line(
        &mut session,
        &mut machine,
        "type Outer { inner: Inner = Inner }",
    );
    run_recovery_line(&mut session, &mut machine, "outer = Outer");
    run_recovery_line(&mut session, &mut machine, "inner = outer.inner");
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "inner.n"),
        Value::Int(7)
    );
    run_recovery_line(
        &mut session,
        &mut machine,
        "g = (n = { id = x => x\nid keep }) => n",
    );
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "g"),
        Value::Int(7)
    );
    run_recovery_line(&mut session, &mut machine, "[empty] = [[]]");
    let original = done(session.query("empty")).unit.unwrap();
    let weak = original.tables().session_meanings.clone();
    ok(&mut session, "packed = foreign.accept (foreign.Cell 1)");
    let before = session.source().to_owned();
    let report = done(session.query("fixed: [Integer; 0] = empty\npacked"));
    assert_eq!(report.diagnostics, []);
    assert!(report.unit.is_none());
    assert_eq!(session.source(), before);
    assert_eq!(original.tables().session_meanings, weak);
    assert_eq!(
        done(session.query("empty"))
            .unit
            .unwrap()
            .tables()
            .session_meanings,
        weak
    );
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "keep"),
        Value::Int(7)
    );
}

#[test]
fn recovery_preparation_keeps_physical_default_order_for_private_fields() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "config",
            "pub type R { hidden: Integer = 7, pub value: Integer }",
        )
        .unwrap();
    let mut session = Session::new(declarations);
    let mut machine = Machine::new(Some(100_000));
    run_recovery_line(&mut session, &mut machine, "use config");
    let report = ok(&mut session, "r = config.R 8");
    assert!(
        report
            .typed
            .as_ref()
            .unwrap()
            .constructor_fields
            .values()
            .any(|fields| fields == &[1, 0]),
        "actual private/public physical reordering required"
    );
    let program = check::program(report.unit.as_ref().unwrap());
    assert!(matches!(
        machine.run(&program),
        Outcome::Done(Ok(Value::Unit))
    ));
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "r.value"),
        Value::Int(8)
    );
}

#[test]
fn recovery_pattern_with_live_reader_refuses_unemitted_equality() {
    let (mut session, mut machine) = recovery_session();
    run_recovery_line(&mut session, &mut machine, "type Local: Eq & Literal { n: Integer }\nimpl Local: Literal { literal: Form -> Self = form => Self 0 }");
    run_recovery_line(&mut session, &mut machine, "literal_value: Local = 1");
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "literal_value.n"),
        Value::Int(0)
    );
    run_recovery_line(
        &mut session,
        &mut machine,
        "choose: Local -> Integer = { 1 => 7, _ => 0 }",
    );
    let earlier = ok(&mut session, "choose (Local 0)");
    let earlier_program = check::program(earlier.unit.as_ref().unwrap());
    assert!(matches!(
        machine.run(&earlier_program),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    let report = ok(&mut session, "impl Local: Eq { eq = other self => False }\nblocked = foreign.accept (foreign.Cell 1)");
    assert!(report.unit.is_none());
    let report =
        done(session.query("later: Local -> Integer = { 1 => 7, _ => 0 }"));
    assert_eq!(report.diagnostics, []);
    let typed = report.typed.as_ref().unwrap();
    assert!(
        typed.pattern_equals.values().any(|op| matches!(
            op.selected,
            fipe::typed::Selected::Value {
                origin: Origin::Line(_),
                ..
            }
        )),
        "actual unavailable equality required"
    );
    let equality = typed
        .pattern_equals
        .values()
        .find(|op| {
            matches!(
                op.selected,
                fipe::typed::Selected::Value {
                    origin: Origin::Line(_),
                    ..
                }
            )
        })
        .unwrap();
    assert!(
        typed
            .dispatch
            .iter()
            .flat_map(|d| &d.rows)
            .any(|row| row.selected == equality.selected),
        "the checker records equality in both consumed paths"
    );
    assert!(report.unit.is_none());
    assert!(report.accepted.is_none());
    assert_eq!(
        run_recovery_line(&mut session, &mut machine, "literal_value.n"),
        Value::Int(0)
    );
    // A fresh call may request the newly unavailable Eq dispatch row. The
    // already emitted program and its frozen equality remain executable.
    assert!(matches!(
        machine.run(&earlier_program),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}
