//! Documentation ownership, locations and validation in session lines.

use super::*;

#[test]
fn a_line_of_docs_alone_checks_as_a_script_does() {
    let mut session = Session::new(host());
    for text in ["## only a comment", "## one\n## two\n", "# plain", ""] {
        let report = ok(&mut session, text);
        assert!(report.entries().is_empty(), "{text:?}");
    }
    // A gap ends the leading docs; what follows has no owner, as in a
    // script.
    let text = "## one\n\n## two";
    assert!(fipe::parse::parse(fipe::lex::lex(text)).is_err());
    let report = done(session.line(text));
    assert!(
        matches!(
            report.diagnostics.as_slice(),
            [Diagnostic::Syntax(fipe::parse::Error {
                reason: fipe::parse::Reason::UnattachedDoc,
                ..
            })]
        ),
        "{:?}",
        report.diagnostics
    );
    // A doc alone documents no later line; a doc before code does.
    ok(&mut session, "## alone");
    ok(&mut session, "x = 1");
    ok(&mut session, "## Owned\ny = 2");
    for (name, doc) in [("x", None), ("y", Some("Owned"))] {
        let report = ok(&mut session, name);
        let Entry::Line(id) = report.entries()[0] else {
            panic!()
        };
        assert_eq!(session.documentation(&report, id), doc, "{name}");
    }
}

#[test]
fn documentation_follows_resolved_owners_and_shadowing() {
    let mut session = Session::new(host());
    ok(&mut session, "## Original\nx = 1");
    let report = ok(&mut session, "# retained\nx");
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    assert_eq!(session.documentation(&report, id), Some("Original"));
    let comment = report.module.as_ref().unwrap().comments[0];
    assert_eq!(comment.start, report.offset);
    ok(&mut session, "x = 2");
    let report = ok(&mut session, "x");
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    assert_eq!(session.documentation(&report, id), None);
    let report = done(session.query("ls"));
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    assert!(session
        .documentation(&report, id)
        .unwrap()
        .contains("- depth: how far down to look"));
    let outcome = session.line("use documented.f");
    assert!(matches!(outcome, Outcome::Request(Request::File { .. })));
    let report = done(session.reply(Reply::File(Some(
        "##\n\n## Imported\npub f: Integer -> Integer = x => x".into(),
    ))));
    assert_eq!(report.diagnostics, []);
    let report = done(session.query("f"));
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    assert_eq!(session.documentation(&report, id), Some("Imported"));
}

#[test]
fn documentation_locations_follow_the_session_source_offset() {
    let mut session = Session::new(host());
    ok(&mut session, "seed = 1");
    let report = ok(&mut session, "## Résumé [`seed`].\r\nx = 2");
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    let fipe::ast::ExprKind::Bind {
        doc: Some(text), ..
    } = &report.module.as_ref().unwrap().expr(id).unwrap().kind
    else {
        panic!()
    };
    let link = &fipe::documentation::parse(text).links[0];
    let location = text.source_span(link.span).unwrap();
    assert!(location.start >= report.offset);
    assert_eq!(&session.source()[location.start..location.end], "[`seed`]");
}

#[test]
fn program_docs_never_validate_spot_lists() {
    let mut session = Session::new(host());
    ok(&mut session, "## - absent: opaque Markdown\nf = x => x");
    let report = done(session.query("f"));
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    assert_eq!(
        session.documentation(&report, id),
        Some("- absent: opaque Markdown")
    );
}
