//! Claim availability, conflicts and member lookup across lines.

use super::*;

#[test]
fn conversion_overloads_and_conflicts_span_session_lines() {
    let mut session = Session::new(host());
    ok(&mut session, "type P: From<Integer> & From<String> & TryFrom<Integer, String> { n: Integer }");
    ok(
        &mut session,
        "impl P: From<Integer> { from: Integer -> Self = n => Self n }",
    );
    ok(
        &mut session,
        "impl P: From<String> { from: String -> Self = s => Self 0 }",
    );
    assert_eq!(line_type(&mut session, "1 | to<P>"), "P");
    assert_eq!(line_type(&mut session, "\"s\" | to<P>"), "P");
    let report = done(session.line("impl P: TryFrom<Integer, String> { try_from: Integer -> Result<Self, String> = n => Ok (Self n) }"));
    assert!(report.diagnostics.iter().any(|d| matches!(
        d,
        Diagnostic::Type(fipe::infer::Error {
            reason: fipe::infer::Reason::ConflictingConversion,
            ..
        })
    )));
}

#[test]
fn named_member_folds_span_session_lines() {
    let mut session = Session::new(host());
    ok(&mut session, "type Named where self.name: String");
    ok(&mut session, "f: Named a => a -> String = x => x.name");
    assert_eq!(query(&mut session, "f"), "Named a => a -> String");
}

#[test]
fn a_session_claim_holds_only_after_its_block() {
    let mut session = Session::new(host());
    ok(&mut session, "type V: Add { x: F64 }");
    let report = done(session.line("(V 1) + (V 2)"));
    assert!(report.diagnostics.iter().any(|d| matches!(d,Diagnostic::Type(e) if matches!(e.reason,fipe::infer::Reason::MissingClaim { .. }))));
    ok(
        &mut session,
        "impl V: Add { add = other self => Self (self.x + other.x) }",
    );
    ok(&mut session, "(V 1) + (V 2)");
}

#[test]
fn an_unwritten_static_claim_names_the_missing_claim() {
    let mut session = Session::new(host());
    ok(&mut session, "type V: Zero { x: F64 }");
    let report = done(session.line("V.zero"));
    assert!(report.diagnostics.iter().any(|d| matches!(d,Diagnostic::Type(e) if matches!(&e.reason,fipe::infer::Reason::MissingClaim { claim, .. } if claim.to_string() == "Zero"))),"{:?}",report.diagnostics);
    ok(&mut session, "impl V: Zero { zero = Self 0.0 }");
    assert_eq!(line_type(&mut session, "V.zero"), "V");
}

#[test]
fn a_shadowing_type_does_not_supply_an_earlier_types_claim() {
    let mut session = Session::new(host());
    ok(&mut session, "type V: Add { x: F64 }");
    ok(&mut session, "old = V 1");
    let report = done(session.line("type V: Add { x: F64 }\nimpl V: Add { add = other self => Self (self.x + other.x) }\nold + old"));
    assert!(report.diagnostics.iter().any(|d| matches!(d,Diagnostic::Type(e) if matches!(e.reason,fipe::infer::Reason::MissingClaim { .. }))),"{:?}",report.diagnostics);
}

#[test]
fn session_plain_and_claim_members_conflict_in_either_order() {
    for (first, second) in [
        (
            "impl W: Zero { zero = Self 0.0 }",
            "impl W { zero = Self 1.0 }",
        ),
        (
            "impl W { zero = Self 1.0 }",
            "impl W: Zero { zero = Self 0.0 }",
        ),
    ] {
        let mut session = Session::new(host());
        ok(&mut session, "type W: Zero { x: F64 }");
        ok(&mut session, first);
        let report = done(session.line(second));
        assert!(report.diagnostics.iter().any(|d| (matches!(d, Diagnostic::Type(e) if matches!(&e.reason, fipe::infer::Reason::ClaimBlock { problem, .. } if problem.contains("plain impl"))) || matches!(d, Diagnostic::Resolve(fipe::resolve::Error { reason: Reason::Duplicate { .. }, .. })))), "{:?}", report.diagnostics);
    }
}

#[test]
fn plain_member_cannot_be_replaced() {
    let mut session = Session::new(host());
    ok(&mut session, "type A { v: String }");
    ok(&mut session, "impl A { get = self => self.v }");
    assert_ne!(
        done(session.line("impl A { get = self => 1 }")).diagnostics,
        []
    );
}

#[test]
fn underivable_claim_waits_for_its_session_block() {
    let mut session = Session::new(host());
    ok(&mut session, "type S: Show { f: Integer -> Integer }");
    ok(&mut session, "impl S: Show { show = self => \"s\" }");
    ok(&mut session, "type D: Default { n: Integer }");
    ok(&mut session, "impl D: Default { default = Self 0 }");
}

#[test]
fn claim_qualifiers_failed_local_query_and_line_preserve_prior_facts() {
    let mut session = Session::new(Declarations::new());
    ok(&mut session, "keep = 7");
    let before = session.source().to_owned();
    let invalid = "type Key where self.inspect: Integer\ntype Cell<T>: Key { value: T }\nimpl Cell<U>: Key { inspect: Eq U => Self -> Integer = self => 1 }";
    for read_only in [true, false] {
        let report = done(if read_only {
            session.query(invalid)
        } else {
            session.line(invalid)
        });
        assert!(
            report.diagnostics.iter().any(|d| matches!(
                d,
                Diagnostic::Type(fipe::infer::Error {
                    reason: fipe::infer::Reason::ClaimBlock { .. },
                    ..
                })
            )),
            "{:?}",
            report.diagnostics
        );
        assert!(report.accepted.is_none());
        assert_eq!(session.source(), before);
        assert_eq!(query(&mut session, "keep"), "Integer");
    }
    let report = done(session.query("Cell"));
    assert!(!report.diagnostics.is_empty());
    ok(&mut session, "keep");
}

#[test]
fn claim_qualifiers_loaded_unused_members_keep_foreign_spans() {
    for (bound, valid) in [("", false), (": Eq", true)] {
        let mut session = Session::new(Declarations::new());
        ok(&mut session, "keep = 7");
        assert!(
            matches!(session.line("use foreign"), Outcome::Request(Request::File { stem }) if stem == "foreign")
        );
        let source = format!("pub type Key where self.inspect: Integer\npub type Cell<T{bound}>: Key {{ pub value: T }}\nimpl Cell<U>: Key {{ inspect: Eq U => Self -> Integer = self => 1 }}\npub accept: Key -> Key = x => x");
        let report = done(session.reply(Reply::File(Some(source.clone()))));
        let failures: Vec<_> = report
            .diagnostics
            .iter()
            .filter_map(|d| match d {
                Diagnostic::FileType { stem, error }
                    if matches!(
                        error.reason,
                        fipe::infer::Reason::ClaimBlock { .. }
                    ) =>
                {
                    Some((stem, error))
                }
                _ => None,
            })
            .collect();
        if valid {
            assert_eq!(report.diagnostics, []);
        } else {
            assert!(!failures.is_empty(), "{:?}", report.diagnostics);
            for (stem, error) in failures {
                assert_eq!(stem, "foreign");
                assert_eq!(
                    fipe::token::Source::new(&source).slice(error.span),
                    Some("inspect")
                );
            }
        }
        // Foreign diagnostics are reported once, while invalid source still
        // prevents an executable unit. Recovery typing remains available.
        for read_only in [true, false] {
            let text = if read_only {
                "foreign.accept (foreign.Cell 1)"
            } else {
                "packed = foreign.accept (foreign.Cell 1)"
            };
            let report = done(if read_only {
                session.query(text)
            } else {
                session.line(text)
            });
            assert_eq!(report.diagnostics, []);
            assert_eq!(report.unit.is_some(), valid);
            assert_eq!(report.accepted.is_none(), read_only);
        }
        assert_eq!(query(&mut session, "keep"), "Integer");
    }
}

#[test]
fn a_pending_generic_member_cannot_be_selected_as_a_function() {
    let mut session = Session::new(host());
    ok(&mut session, "type Box<T>: Eq { leaf: T }");
    ok(&mut session, "item: Box<Integer> = Box 13");
    let rejected = done(session.line("fun = item.eq"));
    assert!(!rejected.diagnostics.is_empty());
    assert!(rejected.accepted.is_none());
    ok(&mut session, "impl Box<a>: Eq { eq = other self => True }");
    ok(&mut session, "fun = item.eq");
    assert_eq!(query(&mut session, "fun item"), "Bool");
}
