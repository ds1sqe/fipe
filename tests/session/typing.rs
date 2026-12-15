//! Types and inferred schemes of session expressions and queries.

use super::*;

#[test]
fn a_line_carries_its_types() {
    let mut session = Session::new(host());
    let report = ok(&mut session, "add = a b => a + b");
    let [fipe::ast::Entry::Line(id)] = report.entries() else {
        panic!()
    };
    let typed = report.typed.as_ref().unwrap();
    let scheme = typed.binding(*id).unwrap();
    assert_eq!(scheme.to_string(), "Add<b> a => a -> b -> a");
    for (line, ty) in
        [("add 2", "Integer -> Integer"), ("add 2.0", "F64 -> F64")]
    {
        let report = ok(&mut session, line);
        let [fipe::ast::Entry::Line(id)] = report.entries() else {
            panic!()
        };
        let typed = report.typed.as_ref().unwrap();
        assert_eq!(typed.expr(*id).unwrap().to_string(), ty);
    }
    let report = done(session.line("add \"a\" \"b\""));
    let [Diagnostic::Type(error)] = report.diagnostics.as_slice() else {
        panic!("{:?}", report.diagnostics)
    };
    assert_eq!(error.span, span(0, 3));
    assert!(report.typed.is_none());
}

#[test]
fn a_query_reports_a_scheme() {
    let mut session = Session::new(host());
    ok(&mut session, "add = a b => a + b");
    ok(&mut session, "rr = Ok 1");
    assert_eq!(query(&mut session, "add"), "Add<b> a => a -> b -> a");
    assert_eq!(query(&mut session, ".name"), "a.name: b => a -> b");
    assert_eq!(query(&mut session, "(x => x)"), "a -> a");
    assert_eq!(query(&mut session, "[]"), "[a; 0]");
    assert_eq!(query(&mut session, "rr"), "Result<Integer, a>");
    assert_eq!(
        query(&mut session, "add 2"),
        "Add<a> b, Literal b => a -> b"
    );
    assert_eq!(query(&mut session, "1 + 1"), "Integer");
    assert_eq!(
        query(&mut session, "read \"8080\""),
        "Read a => Result<a, ParseError>"
    );
    // A main line cannot choose a meaning from a member alone.
    let report = done(session.line("add"));
    assert!(matches!(
        report.diagnostics.as_slice(),
        [Diagnostic::Type(fipe::infer::Error {
            reason: fipe::infer::Reason::Ambiguous { .. },
            ..
        })]
    ));
}

#[test]
fn a_line_whose_read_target_is_unknown_is_ambiguous() {
    let mut session = Session::new(host());
    let report = done(session.line("read \"8080\""));
    let [Diagnostic::Type(error)] = report.diagnostics.as_slice() else {
        panic!("{:?}", report.diagnostics)
    };
    assert_eq!(
        error.reason,
        fipe::infer::Reason::Ambiguous {
            class: "Read".into()
        }
    );
    assert_eq!(error.span, span(0, 4));
    ok(&mut session, "port = read \"8080\"");
    ok(&mut session, "read<I64> \"8080\"");
}

#[test]
fn a_long_flat_chain_does_not_overflow() {
    let mut session = Session::new(host());
    // Each stage sits one above the last and above its operand: `1` is
    // one deep, `(x => x)` three.
    let deepest = fipe::parse::MAX_DEPTH;
    for (term, operand) in [(" + 1", 1), (" | (x => x)", 3)] {
        let text = format!("1{}", term.repeat(deepest - operand));
        assert_eq!(query(&mut session, &text), "Integer");
        // Past the bound the line is a syntax error, never an overflow.
        let report = done(session.query(&format!("1{}", term.repeat(20_000))));
        let [Diagnostic::Syntax(error)] = report.diagnostics.as_slice() else {
            panic!("{:?}", report.diagnostics)
        };
        assert_eq!(error.reason, fipe::parse::Reason::DepthLimit);
    }
}

#[test]
fn a_pattern_bound_binding_stays_monomorphic_across_lines() {
    // As in a file: the first use fixes `f`, the second fails.
    let mut session = Session::new(host());
    ok(&mut session, "[f] = [(x => x)]");
    ok(&mut session, "a = f 1");
    let report = done(session.line("b = f True"));
    assert!(matches!(
        type_reasons(&report).as_slice(),
        [fipe::infer::Reason::Mismatch { .. }]
    ));
    assert_eq!(query(&mut session, "f"), "Integer -> Integer");
    // Without the line that fixed it, the variable is still free.
    let mut session = Session::new(host());
    ok(&mut session, "[f] = [(x => x)]");
    ok(&mut session, "b = f \"s\"");
    // A binding over it shares its variable; a constructor pattern too.
    let mut session = Session::new(host());
    ok(&mut session, "Just g = Just (x => x)");
    ok(&mut session, "h = y => g y");
    ok(&mut session, "c = h \"s\"");
    assert_eq!(query(&mut session, "g"), "String -> String");
    assert!(matches!(
        type_reasons(&done(session.line("h (x => x)"))).as_slice(),
        [fipe::infer::Reason::Mismatch { .. }, ..]
    ));
    // A generalized binding still freezes as a scheme.
    ok(&mut session, "id = x => x");
    ok(&mut session, "d = id 1");
    ok(&mut session, "e = id \"s\"");
}

#[test]
fn an_operand_past_the_spots_types_as_an_application_of_the_result() {
    let mut session = Session::new(host());
    ok(&mut session, "mk = c => (x => x + c)");
    ok(&mut session, "k = n => mk 1 n");
    ok(&mut session, "j = n => (mk 1) n");
    assert_eq!(query(&mut session, "k"), query(&mut session, "j"));
    assert_eq!(query(&mut session, "k"), "Add<b> a, Literal b => a -> a");
}
