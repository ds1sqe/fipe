//! Strict checking and diagnostics at failed entries.

use super::*;

#[test]
fn strict_session_rejects_open_entries_and_reports_plain_entries() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let report = line(&mut session, "sum2: U8 -> U8 -> U8 = x y => x + y");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks.len(), 1);
    assert_eq!(session.checks(Some("sum2")).len(), 1);
    session.strict(true);
    assert_ne!(
        line(&mut session, "sum3: U8 -> U8 -> U8 = x y => x + y").diagnostics,
        []
    );
    assert_eq!(line(&mut session, "n: U8 = 200").diagnostics, []);
}

#[test]
fn strict_checks_include_imported_modules_and_file_facts_keep_identity() {
    use fipe::embed::{Outcome, Reply};
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    session.strict(true);
    assert!(matches!(session.line("use numbers"), Outcome::Request(_)));
    let Outcome::Done(report) = session.reply(Reply::File(Some(
        "pub sum2: U8 -> U8 -> U8 = x y => x + y".into(),
    ))) else {
        panic!()
    };
    assert!(report.diagnostics.iter().any(|d| matches!(d, fipe::session::Diagnostic::FileType { stem, .. } if stem == "numbers")));
    assert!(report.checks.iter().any(
        |c| c.place_origin == fipe::resolve::Origin::File("numbers".into())
    ));
}

#[test]
fn entry_places_keep_names_and_precise_result_and_argument_spans() {
    use fipe::{token::Source, typed::Place};
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let result = line(&mut session, "sum2: U8 -> U8 -> U8 = x y => x + y");
    assert_eq!(result.checks.len(), 1);
    assert_eq!(result.checks[0].place_kind, Place::Result);
    assert_eq!(
        Source::new(session.source()).slice(result.checks[0].place),
        Some("U8")
    );
    assert_eq!(
        line(&mut session, "take: U8 -> Integer = amount => amount")
            .diagnostics,
        []
    );
    let call = line(&mut session, "use_it = x => take -amount=x");
    assert_eq!(call.diagnostics, []);
    assert_ne!(call.checks, []);
    for check in call.checks {
        assert_eq!(check.place_kind, Place::Parameter(Some("amount".into())));
        assert_eq!(Source::new(session.source()).slice(check.place), Some("x"));
    }
}

#[test]
fn strict_division_is_planned_and_allowed() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    assert_eq!(line(&mut session, "use cli").diagnostics, []);
    session.strict(true);
    let report = line(&mut session, "x = 10 / cli.port");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks.len(), 1);
    let report = line(&mut session, "type Q: Integer where 100 / self <= 10");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks, []);
}

#[test]
fn untyped_try_reports_one_diagnostic() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "probe = input => input | try")
            .diagnostics
            .len(),
        1
    );
}

#[test]
fn element_errors_point_at_the_failed_element() {
    use fipe::session::Diagnostic;
    for text in ["xs: [U8; 3] = [1, 2, 300]", "xs: Vec<U8> = [1, 2, 300]"] {
        let mut session =
            fipe::session::Session::new(fipe::decl::Declarations::new());
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics.len(), 1, "{report:?}");
        assert!(report.diagnostics.iter().any(|d| matches!(d, Diagnostic::Type(e) if &text[e.span.start..e.span.end] == "300")), "{:?}", report.diagnostics);
    }
}

#[test]
fn conflicting_limit_clauses_report_one_refutation() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(
            &mut session,
            "type Empty: Integer where self < 5, self > 10"
        )
        .diagnostics,
        []
    );
    assert_eq!(line(&mut session, "x: Empty = 7").diagnostics.len(), 1);
}

#[test]
fn array_length_and_holding_conflicts_report_one_cause() {
    for text in ["z: [Integer; 2] = [1, 2, 3]", "hb: Bits<8> & Bits<16> = 1"] {
        let mut session =
            fipe::session::Session::new(fipe::decl::Declarations::new());
        assert_eq!(line(&mut session, text).diagnostics.len(), 1, "{text}");
    }
}

#[test]
fn conversion_and_strict_entries_report_one_cause() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(line(&mut session, "xs = [300]").diagnostics, []);
    let report = line(&mut session, "vy: Vec<U8> = xs | to<Vec<U8>>");
    assert_eq!(report.diagnostics, []);
    assert_ne!(report.checks, []);
    assert!(report.checks.iter().all(|check| check.gate));
    session.strict(true);
    assert_eq!(
        line(&mut session, "f: Integer -> I8 = x => x")
            .diagnostics
            .len(),
        1
    );
}
