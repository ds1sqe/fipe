//! Resource registration and isolation of forbidden file declarations.

use super::*;

#[test]
fn resource_markers_in_main_session_query_and_files_are_not_host_registration()
{
    use fipe::{check, lex::lex, parse::parse};
    for text in [
        "type resource Table",
        "type resource Table {}",
        "type resource Table: Integer",
        "type resource Table where self > 0",
    ] {
        let module = parse(lex(text)).unwrap();
        assert!(
            check::check(
                &module,
                &Declarations::new(),
                &[],
                check::Options::default()
            )
            .is_err(),
            "{text}"
        );
        let mut session = Session::new(Declarations::new());
        for report in [done(session.line(text)), done(session.query(text))] {
            assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::Resolve(e) if e.reason == Reason::DeclarationForm)), "{report:?}");
            assert!(report.accepted.is_none());
        }
    }
    for stem in ["csv", "main", "prelude"] {
        let mut session = Session::new(Declarations::new());
        let outcome = session.line(&format!("use {stem}"));
        let Outcome::Request(Request::File { stem: requested }) = outcome
        else {
            panic!("{stem}: {outcome:?}")
        };
        assert_eq!(requested, stem);
        let report = done(
            session
                .reply(Reply::File(Some("pub type resource Table {}".into()))),
        );
        assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::FileResolve { error, .. } if error.reason == Reason::DeclarationForm)), "{stem}: {report:?}");
        let report = done(
            session.line(&format!("f: {stem}.Table -> {stem}.Table = x => x")),
        );
        assert!(!report.diagnostics.is_empty(), "marked File export must not become a checked type: {stem}: {report:?}");
        assert!(report.accepted.is_none());
    }
}

#[test]
fn resource_private_unused_environment_fact_survives_session_and_query_fork() {
    let mut declarations = Declarations::new();
    declarations
        .module("csv.private", "type resource Hidden")
        .unwrap();
    let mut session = Session::new(declarations);
    let first = ok(&mut session, "1");
    assert!(first.unit.as_ref().unwrap().tables().has_resources);
    assert!(first
        .unit
        .as_ref()
        .unwrap()
        .tables()
        .meanings
        .iter()
        .all(|m| m.label != "Hidden"));
    let mut fork = session.clone();
    assert!(
        ok(&mut fork, "2")
            .unit
            .as_ref()
            .unwrap()
            .tables()
            .has_resources
    );
    let query = done(session.query("3"));
    assert!(query.diagnostics.is_empty());
    assert!(query.unit.as_ref().unwrap().tables().has_resources);
    assert!(
        ok(&mut session, "4")
            .unit
            .as_ref()
            .unwrap()
            .tables()
            .has_resources
    );
}

#[test]
fn resource_forbidden_file_cannot_export_indirect_or_unrelated_members() {
    let source = "type resource Secret\npub type resource Table {}\npub get: Table\npub make: () -> Table = _ => Table {}\npub type Alias: Table where True\npub type Wrap { value: Table }\npub plain = 7";
    let mut session = Session::new(Declarations::new());
    assert!(matches!(
        session.line("use bad"),
        Outcome::Request(Request::File { .. })
    ));
    let report = done(session.reply(Reply::File(Some(source.into()))));
    assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::FileResolve { error, .. } if error.reason == Reason::DeclarationForm)));
    for source in [
        "f: bad.Table -> bad.Table = x => x",
        "f = _ => bad.get",
        "f = _ => bad.make ()",
        "f: bad.Alias -> bad.Alias = x => x",
        "f: bad.Wrap -> bad.Wrap = x => x",
        "f = _ => bad.Wrap { value: bad.get }",
        "bad.plain",
    ] {
        let report = done(session.line(source));
        assert!(
            report
                .diagnostics
                .iter()
                .any(|d| matches!(d, Diagnostic::Resolve(_))),
            "{source}: {report:?}"
        );
        assert!(report.accepted.is_none());
    }
}

#[test]
fn resource_forbidden_file_does_not_leak_through_raw_host_signatures() {
    let mut declarations = Declarations::new();
    declarations.commands("pub get: csv.Table").unwrap();
    let mut session = Session::new(declarations);
    assert!(matches!(
        session.line("use csv"),
        Outcome::Request(Request::File { .. })
    ));
    let report = done(
        session.reply(Reply::File(Some("pub type resource Table {}".into()))),
    );
    assert!(!report.diagnostics.is_empty());
    let source = "f = _ => get";
    let mut fork = session.clone();
    for report in [
        done(session.line(source)),
        done(session.query(source)),
        done(fork.line(source)),
    ] {
        assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::Type(fipe::infer::Error { span, reason: fipe::infer::Reason::ResourceInFile { module } }) if module == "csv" && source.get(span.start..span.end) == Some("get"))), "{report:?}");
        assert!(report.accepted.is_none());
        assert!(report.unit.is_none());
    }
}

#[test]
fn resource_forbidden_file_cannot_leak_through_unmarked_wrapper_types() {
    let mut session = Session::new(Declarations::new());
    assert!(
        matches!(session.line("use bridge"), Outcome::Request(Request::File { ref stem }) if stem == "bridge")
    );
    let outcome = session.reply(Reply::File(Some("use bad\npub type Wrap { pub value: bad.Table }\npub type Alias: bad.Table where True".into())));
    assert!(
        matches!(outcome, Outcome::Request(Request::File { ref stem }) if stem == "bad")
    );
    let report = done(
        session.reply(Reply::File(Some("pub type resource Table {}".into()))),
    );
    assert!(!report.diagnostics.is_empty());
    for source in [
        "f: bridge.Wrap -> bridge.Wrap = x => x",
        "f: bridge.Alias -> bridge.Alias = x => x",
    ] {
        let mut fork = session.clone();
        for report in [
            done(session.line(source)),
            done(session.query(source)),
            done(fork.line(source)),
        ] {
            assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::Type(fipe::infer::Error { span, reason: fipe::infer::Reason::ResourceInFile { module } }) if module == "bad" && source.get(span.start..span.end).is_some_and(|text| text.starts_with("bridge.")))), "{source}: {report:?}");
            assert!(report.accepted.is_none());
            assert!(report.unit.is_none());
        }
    }
}

#[test]
fn resource_quarantine_preserves_ordinary_file_error_recovery() {
    let mut session = Session::new(Declarations::new());
    assert!(matches!(
        session.line("use ordinary"),
        Outcome::Request(Request::File { .. })
    ));
    let report = done(session.reply(Reply::File(Some(
        "pub okay = 7\npub broken = missing".into(),
    ))));
    assert!(!report.diagnostics.is_empty());
    let report = ok(&mut session, "f: () -> Integer = _ => ordinary.okay");
    assert!(report.accepted.is_some());
    assert!(report
        .unit
        .as_ref()
        .is_none_or(|unit| !unit.tables().has_resources));
}

#[test]
fn resource_valid_host_type_is_allowed_inside_ordinary_file_records() {
    let mut declarations = Declarations::new();
    declarations
        .module("csv", "pub type resource Table")
        .unwrap();
    let mut session = Session::new(declarations);
    assert!(matches!(
        session.line("use bridge"),
        Outcome::Request(Request::File { .. })
    ));
    let report = done(session.reply(Reply::File(Some(
        "use csv\npub type Wrap { pub value: csv.Table }".into(),
    ))));
    assert!(report.diagnostics.is_empty(), "{report:?}");
    let report = ok(&mut session, "f: bridge.Wrap -> bridge.Wrap = x => x");
    let tables = report.unit.as_ref().unwrap().tables();
    assert!(tables.has_resources);
    let resource = tables
        .meanings
        .iter()
        .find(|meaning| meaning.resource)
        .unwrap();
    assert_eq!(resource.label, "Table");
    assert_eq!(tables.namespaces[resource.namespace], "csv");
    assert!(resource.constructors.is_empty());
}
