//! Alias identity and initialization of nested modules and the prelude.

use super::*;

#[test]
fn accepted_module_aliases_do_not_request_alias_named_files() {
    let mut session = Session::new(host());
    assert!(
        matches!(session.line("use original as alias"), Outcome::Request(Request::File { stem }) if stem == "original")
    );
    let report = done(session.reply(Reply::File(Some("pub n = 7".into()))));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    ok(&mut session, "use alias.n");
    ok(&mut session, "n");
    let shadow = ok(&mut session, "alias = 1").accepted.unwrap();
    let report = done(session.line("use alias.n"));
    assert!(!report.diagnostics.is_empty());
    assert!(session.withdraw(shadow).is_some());
    ok(&mut session, "use alias.n");
}

#[test]
fn an_alias_import_does_not_initialize_a_cached_unrelated_query_module() {
    let mut declarations = host();
    declarations
        .module("counter", "pub bump: Integer -> Integer")
        .unwrap();
    let mut session = Session::new(declarations);
    assert!(
        matches!(session.query("use alias"), Outcome::Request(Request::File { stem }) if stem == "alias")
    );
    let report =
        done(session.reply(Reply::File(Some("pub n = counter.bump 0".into()))));
    assert!(report.diagnostics.is_empty());
    assert!(
        matches!(session.line("use original as alias"), Outcome::Request(Request::File { stem }) if stem == "original")
    );
    let report = done(session.reply(Reply::File(Some("pub n = 7".into()))));
    assert!(report.diagnostics.is_empty());
    let mut machine = Machine::new(Some(10_000));
    assert!(matches!(
        machine.run(&check::program(report.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    let report = ok(&mut session, "use alias.n\nn");
    assert!(matches!(
        machine.run(&check::program(report.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn grouped_public_children_keep_initialization_and_identity_after_withdrawal() {
    let mut declarations = Declarations::new();
    declarations
        .module("counter", "pub next: Integer -> Integer")
        .unwrap();
    let mut session = Session::new(declarations);
    assert!(
        matches!(session.line("use feature as alias"), Outcome::Request(Request::File { stem }) if stem == "feature")
    );
    assert!(
        matches!(session.reply(Reply::File(Some("pub use self.helper as child\npub use child.[n as answer,Point as View]".into()))), Outcome::Request(Request::File { stem }) if stem == "feature.helper")
    );
    let report = done(session.reply(Reply::File(Some(
        "pub n = counter.next 0\npub type Point { pub x: Integer }".into(),
    ))));
    assert_eq!(report.diagnostics, []);
    let program = check::program(report.unit.as_ref().unwrap());
    let mut machine = Machine::new(Some(10_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("expected the original module's initialization call")
    };
    let tables = program.tables.borrow();
    let declaration = &tables.declarations[declaration];
    assert_eq!(tables.namespaces[declaration.namespace], "counter");
    assert_eq!(declaration.label, "next");
    assert_eq!(arguments, [Value::Int(0)]);
    drop(tables);
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(_))
    ));

    run_recovery_line(
        &mut session,
        &mut machine,
        "use alias.[answer as n,View]",
    );
    let report = ok(&mut session, "p: View = alias.child.Point { x: n }\np");
    let Outcome::Done(Ok(value)) =
        machine.run(&check::program(report.unit.as_ref().unwrap()))
    else {
        panic!("expected the original Point record without another call")
    };
    assert_eq!(
        file_record_identity(&report, &value).1,
        "feature.helper.Point"
    );
    run_recovery_line(&mut session, &mut machine, "frozen = alias.answer");
    assert_eq!(
        run_recovery_line(
            &mut session,
            &mut machine,
            "frozen + p.x + alias.child.n"
        ),
        Value::Int(21)
    );
    let shadow = ok(&mut session, "alias = 1\nfrozen");
    assert!(matches!(
        machine.run(&check::program(shadow.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    let refused = done(session.query("use alias.answer"));
    assert!(!refused.diagnostics.is_empty());
    assert!(refused.accepted.is_none());
    let removed = session.withdraw(shadow.accepted.unwrap()).unwrap();
    machine.withdraw(&removed);
    assert_eq!(
        run_recovery_line(
            &mut session,
            &mut machine,
            "use alias.[answer as again]\nagain + frozen + p.x"
        ),
        Value::Int(21)
    );
}

#[test]
fn companion_module_requests_repeat_at_each_depth() {
    let mut session = Session::new(Declarations::new());
    assert!(
        matches!(session.line("use feature"), Outcome::Request(Request::File { stem }) if stem == "feature")
    );
    assert!(
        matches!(session.reply(Reply::File(Some("pub use self.helper".into()))), Outcome::Request(Request::File { stem }) if stem == "feature.helper")
    );
    assert!(
        matches!(session.reply(Reply::File(Some("pub use self.detail".into()))), Outcome::Request(Request::File { stem }) if stem == "feature.helper.detail")
    );
    let report = done(session.reply(Reply::File(Some("pub x = 7".into()))));
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let mut machine = Machine::new(Some(10_000));
    assert!(matches!(
        machine.run(&check::program(report.unit.as_ref().unwrap())),
        Outcome::Done(Ok(_))
    ));
    let report = ok(&mut session, "feature.helper.detail.x");
    assert!(matches!(
        machine.run(&check::program(report.unit.as_ref().unwrap())),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}

#[test]
fn anonymous_session_has_no_implicit_self_module() {
    let mut session = Session::new(Declarations::new());
    for source in ["use self.helper", "use self"] {
        let report = done(session.line(source));
        assert!(!report.diagnostics.is_empty());
        assert!(report.accepted.is_none());
    }
}

#[test]
fn prelude_identity_follows_session_accept_query_and_withdraw() {
    let mut session = Session::new(Declarations::new());
    let first = ok(&mut session, "()").unit.unwrap();
    assert_eq!(first.tables().prelude_namespace, None);
    let mut machine = Machine::new(Some(1 << 20));
    assert!(matches!(
        machine.run(&check::program(&first)),
        Outcome::Done(Ok(Value::Unit))
    ));
    let query = done(session.query("1 == 1"));
    assert_eq!(query.diagnostics, []);
    assert_eq!(first.tables().prelude_namespace, None);
    let report = ok(&mut session, "1 == 1");
    let accepted = report.accepted.unwrap();
    let unit = report.unit.unwrap();
    let builtin = unit.tables().prelude_namespace.unwrap();
    assert_eq!(first.tables().prelude_namespace, Some(builtin));
    let program = check::program(&unit);
    let Outcome::Done(Ok(value)) = machine.run(&program) else {
        panic!("native comparison")
    };
    assert!(fipe::value::Prelude::new(&unit.tables()).is_true(&value));
    let withdrawn = session.withdraw(accepted).unwrap();
    machine.withdraw(&withdrawn);
    assert_eq!(first.tables().prelude_namespace, None);
    let unit = ok(&mut session, "1 == 2").unit.unwrap();
    assert_eq!(unit.tables().prelude_namespace, Some(builtin));
    let Outcome::Done(Ok(Value::Record(value))) =
        machine.run(&check::program(&unit))
    else {
        panic!("native comparison after withdrawal")
    };
    assert_eq!(
        (Some(value.meaning), value.constructor),
        (fipe::value::Prelude::new(&unit.tables()).bool, 1)
    );
}
