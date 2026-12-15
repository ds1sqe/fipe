//! Written conversions, constructors and member result types.

use super::*;

#[test]
fn explicit_conversions_keep_the_written_target_and_allow_fallible_failure() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["try<U8> 300", "to<U8> 3", "read<U8> \"3\""] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
    assert_ne!(line(&mut session, "to<U8> 300").diagnostics, []);
    session.strict(true);
    let report = line(&mut session, "g: Integer -> U8 = n => U8 n");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
}

#[test]
fn written_conversions_drop_source_parts() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type A { n: Integer }",
        "type B: From<A> { n: Integer }",
        "impl B: From<A> { from = a => B (a.n + 1000) }",
        "b = to<B> (A 5)",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    let report = line(&mut session, "x: U8 = b.n");
    assert!(
        report
            .checks
            .iter()
            .any(|check| check.reason == fipe::typed::CheckReason::UnknownInput),
        "{report:?}"
    );
}

#[test]
fn written_sequences_drop_bracket_parts() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Buf<T>: Sequence<T> { len: Integer }",
        "impl Buf<T>: Sequence<T> { sequence = slots => Self 1000 }",
        "b: Buf<Integer> = [1, 2, 3]",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    let report = line(&mut session, "x: U8 = b.len");
    assert!(
        report
            .checks
            .iter()
            .any(|check| check.reason == fipe::typed::CheckReason::UnknownInput),
        "{report:?}"
    );
}

#[test]
fn impl_arms_share_the_same_result_meaning() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["n = 1", "type P { x: Integer }"] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    let report =
        line(&mut session, "impl P { f = { True => n, False => 2.5 } }");
    assert_ne!(report.diagnostics, []);
}

#[test]
fn written_constructor_arms_return_the_enclosing_type() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["n = 1", "type P { x: Integer }"] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    assert_ne!(
        line(&mut session, "impl P { f = True => n, False => 2.5 }")
            .diagnostics,
        []
    );
}

#[test]
fn written_constructors_do_not_keep_argument_parts() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type C { n: Integer }",
        "impl C { n => Self { n: n + 300 } }",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    // Known by its declared result alone: no part of `5` is kept.
    let report = line(&mut session, "k: U8 = (C 5).n");
    assert_eq!(report.diagnostics, []);
    assert!(
        !report.checks.is_empty()
            && report.checks.iter().all(|check| {
                check.reason == fipe::typed::CheckReason::UnknownInput
            }),
        "{report:?}"
    );
}

#[test]
fn claimed_members_accept_their_result_meaning() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type L1: Len { n: Natural }").diagnostics,
        []
    );
    assert_eq!(
        line(&mut session, "impl L1: Len { len = self => self.n }").diagnostics,
        []
    );
}

#[test]
fn a_cast_value_enters_by_its_meaning_alone() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Three: String where self.len == 3",
        "type Short: Vec<U8> where self.len < 3",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    // A Show cast: the text of `[1, 2, 3]` is nine bytes, of `(1, 2)`
    // six; the list's length and the tuple's parts say nothing.
    for text in [
        "c: Three = [1, 2, 3]",
        "d: Three = (1, 2)",
        "e: Three = [1, 2]",
        "f: Short = (1, 2, 3, 4, 5, 6)",
        "g: Three = { 1 }",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
        let entry = report
            .checks
            .iter()
            .find(|check| check.name == "Three" || check.name == "Short");
        let entry =
            entry.unwrap_or_else(|| panic!("{text}: {:?}", report.checks));
        assert_eq!(entry.known.parts, [], "{text}");
    }
    // A Bytes cast keeps a text literal's byte length, the bytes' own.
    let short = line(&mut session, "s: Short = \"ab\"");
    assert_eq!(short.diagnostics, []);
    assert!(short.checks.iter().all(|check| check.name != "Short"));
    assert_ne!(line(&mut session, "t: Short = \"abcdef\"").diagnostics, []);
    // A cast argument enters its parameter's place too.
    let declared = line(&mut session, "shout: Short -> Integer = s => 0");
    assert_eq!(declared.diagnostics, [], "{:?}", declared.diagnostics);
    let report = line(&mut session, "shout (1, 2)");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    assert!(
        report.checks.iter().any(|check| check.name == "Short"),
        "{:?}",
        report.checks
    );
    let unit = report.unit.unwrap();
    assert!(
        unit.tables()
            .nodes
            .iter()
            .any(|node| matches!(node.kind, fipe::hir::Kind::Enter { .. })),
        "the unit enters the cast argument"
    );
}
