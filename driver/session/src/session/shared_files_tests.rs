use super::*;
use crate::token::Span;
use crate::{
    library::{self, Binding, Limits, Prepared, Source},
    value::Value,
    vm::Machine,
};

fn prepared() -> Prepared {
    library::prepare_bound(
        &[
            Source {
                name: "owner",
                text: "pub use leaf.value",
                dependencies: &["target"],
            },
            Source {
                name: "target",
                text: "pub value = 7",
                dependencies: &[],
            },
        ],
        &["owner"],
        &Declarations::new(),
        Limits {
            modules: 4,
            source_bytes: 1024,
        },
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap()
}

fn done(outcome: Outcome<Report>) -> Report {
    let Outcome::Done(report) = outcome else {
        panic!("unexpected request: {outcome:?}");
    };
    report
}

fn load(session: &mut Session, text: &str) -> Report {
    assert_eq!(
        session.line("use raw\nraw.value + owner.value"),
        Outcome::Request(Request::File { stem: "raw".into() })
    );
    done(session.reply(Reply::File(Some(text.into()))))
}

fn run(machine: &mut Machine, report: &Report, expected: Value) {
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_eq!(
        machine.run(&crate::check::program(report.unit.as_ref().unwrap())),
        Outcome::Done(Ok(expected))
    );
}

#[test]
fn prepared_sessions_and_clones_share_the_original_module_allocation() {
    let prepared = prepared();
    let mut session = Session::with_prepared(prepared.clone());
    let cloned = session.clone();
    assert_eq!(session.files.as_ptr(), prepared.modules().as_ptr());
    assert_eq!(cloned.files.as_ptr(), prepared.modules().as_ptr());
    let line = done(session.line("use owner"));
    assert!(session.withdraw(line.accepted.unwrap()).is_some());
    assert_eq!(session.files.as_ptr(), prepared.modules().as_ptr());
}

#[test]
fn raw_append_copies_the_prepared_prefix_and_isolates_other_sessions() {
    let prepared = prepared();
    let original = prepared.modules().to_vec();
    let mut session = Session::with_prepared(prepared.clone());
    assert!(done(session.line("use owner")).diagnostics.is_empty());
    let other = Session::with_prepared(prepared.clone());
    let cloned = session.clone();
    let report = load(&mut session, "pub value = 11");
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    assert_ne!(session.files.as_ptr(), prepared.modules().as_ptr());
    assert_eq!(&session.files[..original.len()], original);
    assert_eq!(session.files.last().unwrap().0, "raw");
    assert_eq!(prepared.modules(), original);
    for untouched in [other, cloned] {
        assert_eq!(untouched.files.as_ptr(), prepared.modules().as_ptr());
        assert_eq!(&*untouched.files, original);
    }
}

#[test]
fn missing_and_unparsable_replies_keep_prepared_bodies_shared() {
    let prepared = prepared();
    for reply in [None, Some("pub value = |".into())] {
        let mut session = Session::with_prepared(prepared.clone());
        assert!(matches!(session.line("use raw"), Outcome::Request(_)));
        assert!(!done(session.reply(Reply::File(reply)))
            .diagnostics
            .is_empty());
        assert_eq!(session.files.as_ptr(), prepared.modules().as_ptr());
    }
}

#[test]
fn raw_withdrawal_and_reload_preserve_rows_values_and_file_order() {
    let prepared = prepared();
    let mut session = Session::with_prepared(prepared.clone());
    let mut machine = Machine::new(Some(100_000));
    run(&mut machine, &done(session.line("use owner")), Value::Unit);
    run(
        &mut machine,
        &done(session.line("owner.value")),
        Value::Int(7),
    );
    let report = load(&mut session, "pub value = 11");
    run(&mut machine, &report, Value::Int(18));
    machine.withdraw(&session.withdraw(report.accepted.unwrap()).unwrap());
    assert_eq!(&*session.files, prepared.modules());
    let missing = done(session.query("raw.value"));
    assert_eq!(
        missing.diagnostics,
        [Diagnostic::Resolve(resolve::Error {
            span: Span { start: 0, end: 9 },
            reason: resolve::Reason::UnknownName,
        })]
    );
    let report = load(&mut session, "pub value = 23");
    run(&mut machine, &report, Value::Int(30));
    assert_eq!(
        &session.files[..prepared.modules().len()],
        prepared.modules()
    );
    assert_eq!(session.files.last().unwrap().0, "raw");
}
