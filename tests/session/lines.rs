//! Acceptance, resolution and shadowing across session lines.

use super::*;

#[test]
fn an_arm_binding_resolves_in_a_later_line() {
    let mut session = Session::new(host());
    ok(&mut session, "add = a b => a + b");
    let report = ok(&mut session, "add 2");
    assert_eq!(report.entries().len(), 1);
    // An accepted line's binding is frozen at its site.
    assert_eq!(
        target(&report, span(0, 3)),
        &Target::Local {
            site: Span { start: 0, end: 3 }
        }
    );
}

#[test]
fn an_erroneous_line_is_located_in_its_text_and_not_accepted() {
    let mut session = Session::new(host());
    ok(&mut session, "x = 1");
    let before = session.source().to_string();
    let report = done(session.line("x | nope 1"));
    assert_eq!(unknown_name(&report), [span(4, 8)]);
    assert!(report.resolved.is_none());
    assert_eq!(session.source(), before);
    assert_eq!(unknown_name(&done(session.line("nope 1"))), [span(0, 4)]);
    assert_eq!(unknown_name(&done(session.line("nope"))), [span(0, 4)]);
}

#[test]
fn a_syntax_error_is_located_in_the_line() {
    let mut session = Session::new(host());
    ok(&mut session, "x = 1");
    let report = done(session.line("| x"));
    assert!(report.module.is_none());
    let [Diagnostic::Syntax(error)] = report.diagnostics.as_slice() else {
        panic!("{:?}", report.diagnostics)
    };
    assert_eq!(error.span.start, 0);
    ok(&mut session, "x");
}

#[test]
fn a_query_is_not_accepted() {
    let mut session = Session::new(host());
    let report = done(session.query("y = 1"));
    assert_eq!(report.diagnostics, []);
    assert_eq!(session.source(), "");
    assert_eq!(unknown_name(&done(session.line("y"))), [span(0, 1)]);
}

#[test]
fn a_later_binding_shadows() {
    let mut session = Session::new(host());
    ok(&mut session, "x = 1");
    let second = ok(&mut session, "x = 2");
    let report = ok(&mut session, "x");
    let Target::Local { site } = target(&report, span(0, 1)) else {
        panic!()
    };
    assert_eq!(site.start, second.offset);
}

#[test]
fn an_accepted_line_is_frozen_and_a_redefinition_shadows_after_it() {
    let mut session = Session::new(host());
    ok(&mut session, "f = n => n + 1");
    ok(&mut session, "g = n => f n");
    ok(&mut session, "f = s => s | len");
    assert_eq!(line_type(&mut session, "g 3"), "Integer");
    assert_eq!(line_type(&mut session, "f \"abc\""), "Integer");
    assert_eq!(query(&mut session, "g"), "Add a, Literal a => a -> a");
    assert_eq!(query(&mut session, "f"), "Len a => a -> Integer");
    // A value, a type and an import are redefined the same way.
    ok(&mut session, "x = 1");
    ok(&mut session, "y = x + 1");
    ok(&mut session, "x = \"one\"");
    assert_eq!(query(&mut session, "y"), "Integer");
    assert_eq!(query(&mut session, "x"), "String");
    ok(&mut session, "type P { x: I64 }");
    ok(&mut session, "p = P 1");
    ok(&mut session, "type P { name: String }");
    assert_eq!(query(&mut session, "p.x"), "I64");
    assert_eq!(query(&mut session, "(P \"a\").name"), "String");
    let report = done(session.query("(P \"a\").x"));
    assert!(matches!(
        report.diagnostics.as_slice(),
        [Diagnostic::Type(fipe::infer::Error {
            reason: fipe::infer::Reason::NoField { .. },
            ..
        })]
    ));
    let Outcome::Request(_) = session.line("use points.origin") else {
        panic!()
    };
    let points = "pub origin: I64 = 0\npub label: String = \"o\"\n";
    done(session.reply(Reply::File(Some(points.into()))));
    ok(&mut session, "o = origin");
    ok(&mut session, "use points.label");
    ok(&mut session, "origin = \"shadowed\"");
    assert_eq!(query(&mut session, "o"), "I64");
    assert_eq!(query(&mut session, "origin"), "String");
}

#[test]
fn a_line_sees_no_later_line() {
    let mut session = Session::new(host());
    let report = done(
        session.line("even = n => if n == 0 { True } else { odd (n - 1) }"),
    );
    assert_eq!(only_resolve(&report), (Reason::UnknownName, span(38, 41)));
    let report = done(session.query("later"));
    assert_eq!(only_resolve(&report), (Reason::UnknownName, span(0, 5)));
    // Within one line the rules are a file's: bindings are sequential.
    let report = done(session.line(
        "even = n => if n == 0 { True } else { odd (n - 1) }\n\
         odd = n => if n == 0 { False } else { even (n - 1) }",
    ));
    assert_eq!(only_resolve(&report), (Reason::UnknownName, span(38, 41)));
    // Mutual recursion is written as the members of one impl.
    ok(&mut session, "type N {}");
    ok(
        &mut session,
        "impl N {\n\
         even = n => if n == 0 { True } else { Self.odd (n - 1) },\n\
         odd = n => if n == 0 { False } else { Self.even (n - 1) },\n}",
    );
    assert_eq!(line_type(&mut session, "N.even 4"), "Bool");
}

#[test]
fn a_type_and_its_impls_may_be_accepted_on_separate_lines() {
    let mut session = Session::new(host());
    ok(&mut session, "type P2 { x: I64 }");
    ok(&mut session, "impl P2 { dist = self q => self.x - q.x }");
    ok(&mut session, "impl P2 { show = self => show self.x }");
    // The session is one module: a private field is readable.
    assert_eq!(line_type(&mut session, "(P2 1).x"), "I64");
    assert_eq!(line_type(&mut session, "(P2 1).dist (P2 2)"), "Integer");
    // An impl's members generalize at its boundary: the dot on `q`
    // stays an obligation of the scheme.
    assert_eq!(
        query(&mut session, "P2.dist"),
        "a.x: Integer => P2 -> a -> Integer"
    );
    assert_eq!(query(&mut session, "P2.show"), "P2 -> String");
    let report = ok(&mut session, "P2 { x: 3 }");
    assert_eq!(
        report.offset,
        session.source().len() - "P2 { x: 3 }\n\n".len()
    );
}

#[test]
fn spans_stay_in_the_session_s_source() {
    let mut session = Session::new(host());
    ok(&mut session, "a = 1");
    let report = ok(&mut session, "b = a");
    assert_eq!(report.offset, "a = 1\n\n".len());
    assert_eq!(session.source(), "a = 1\n\nb = a\n\n");
    let Target::Local { site } = target(&report, span(4, 5)) else {
        panic!()
    };
    assert_eq!(*site, span(0, 1));
    // A resolve query of a name reaches the frame too.
    let report = done(session.query("b"));
    assert!(matches!(target(&report, span(0, 1)), Target::Local { .. }));
}

#[test]
fn a_session_is_rebuilt_from_its_lines() {
    let mut session = Session::new(host());
    ok(&mut session, "e = 0");
    ok(&mut session, "e = \"text\"\nf = e");
    let lines: Vec<String> = session.lines().map(String::from).collect();
    assert_eq!(lines, ["e = 0", "e = \"text\"\nf = e"]);
    // A host that edits an accepted line starts over from the lines
    // before it; the result is the session those lines make.
    let mut rebuilt = Session::new(host());
    ok(&mut rebuilt, &lines[0]);
    assert_eq!(rebuilt.source(), "e = 0\n\n");
    assert_eq!(query(&mut rebuilt, "e"), "Integer");
    assert_eq!(unknown_name(&done(rebuilt.line("f"))), [span(0, 1)]);
}

#[test]
fn a_line_costs_the_same_after_many_accepted_lines() {
    let mut session = Session::new(host());
    for n in 0..2_000 {
        ok(&mut session, &format!("v{n} = {n} + 1"));
    }
    assert_eq!(query(&mut session, "v1999 + v0"), "Integer");
}

#[test]
fn a_signature_above_its_value_is_one_line() {
    let mut session = Session::new(host());
    let report = ok(&mut session, "describe: I64 -> String\n  = x => show x");
    assert_eq!(report.entries().len(), 1);
    assert_eq!(query(&mut session, "describe"), "I64 -> String");
}

#[test]
fn separate_entries_can_rebind_constructor_names() {
    let mut session = Session::new(Declarations::new());
    for text in [
        "type Released { pub keys: Vec<U64> }",
        "type Outcome { Released(value: Released), Nothing }",
        "pub resolve: U64 -> Outcome = key => Released (Released { keys: [key] })",
    ] {
        let report = ok(&mut session, text);
        assert!(report.accepted.is_some());
        assert!(report.unit.is_some());
    }
}
