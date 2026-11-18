//! Raw import semantics, pinned before adding prepared source routing.
use fipe::{
    admission::{CheckedSession, Executable, Limits, ProducerLimits},
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    lex::lex,
    parse::parse,
    resolve::{self, Origin, Reason},
};

fn files(texts: &[(&str, &str)]) -> Vec<(String, fipe::ast::Module)> {
    texts
        .iter()
        .map(|(name, text)| (String::from(*name), parse(lex(text)).unwrap()))
        .collect()
}

#[test]
fn dotted_import_uses_public_exports_instead_of_matching_filenames() {
    let declarations = Declarations::new();
    for (root, expected) in [
        ("pub use other as path", Some("other")),
        ("use other as path", None),
    ] {
        let modules = files(&[
            ("std", root),
            ("std.path", "pub value = 99"),
            ("other", "pub value = 7"),
        ]);
        let main = parse(lex("use std.path")).unwrap();
        let (resolved, errors) =
            resolve::resolve_partial(&main, &declarations, &modules);
        assert_eq!(resolved.imports[0].root, Origin::File("std".into()));
        assert!(resolved.references.iter().any(|reference| reference
            .span
            .start
            == 4
            && reference.target
                == resolve::Target::Module(Origin::File("std".into()))));
        match expected {
            Some(name) => {
                assert!(errors.is_empty(), "{errors:?}");
                assert_eq!(
                    resolved.imports[0].module,
                    Origin::File(name.into())
                );
            }
            None => assert_eq!(errors[0].reason, Reason::NotExported),
        }
    }
}

#[test]
fn self_alias_host_and_nonmodule_precedence_are_unchanged() {
    let mut declarations = Declarations::new();
    declarations.module("path", "pub value: Integer").unwrap();
    let modules = files(&[
        ("std.env.path", "pub value = 1"),
        ("other", "pub value = 2"),
        ("path", "pub value = 3"),
    ]);
    for (source, expected) in [
        ("use self.path", Origin::File("std.env.path".into())),
        (
            "use other as path\nuse path.value as selected",
            Origin::File("other".into()),
        ),
        ("use path", Origin::Host("path".into())),
    ] {
        let main = parse(lex(source)).unwrap();
        let (resolved, errors) = resolve::resolve_partial_at(
            &main,
            &declarations,
            &modules,
            Some("std.env"),
        );
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(resolved.imports.last().unwrap().module, expected);
    }
    let main = parse(lex("path = 0\nuse path")).unwrap();
    let (_, errors) = resolve::resolve_partial(&main, &declarations, &modules);
    assert_eq!(errors[0].reason, Reason::UnknownModule);
}

#[test]
fn raw_checked_script_and_session_cannot_use_an_owner_fallback() {
    let texts = [
        ("std", "pub use self.env\npub use self.path"),
        ("std.env", "use path\npub value = 7"),
        ("std.path", "pub value = 9"),
    ];
    let report = Executable::check_script(
        "use std.env\nenv.value",
        "main",
        texts
            .iter()
            .map(|(n, t)| (String::from(*n), String::from(*t)))
            .collect(),
        &Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(report.executable().is_none());
    let refusals = |diagnostics: &[check::Error]| {
        diagnostics
            .iter()
            .filter_map(|error| match error {
                check::Error::FileResolve { stem, error } => {
                    Some((stem.clone(), error.reason.clone()))
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        refusals(report.diagnostics()),
        [("std.env".into(), Reason::UnknownModule)]
    );
    let mut session = CheckedSession::new(
        Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut outcome = session.line("use std.env\nenv.value");
    loop {
        outcome = match outcome {
            Outcome::Request(Request::File { stem }) => {
                let text = texts
                    .iter()
                    .find(|(name, _)| *name == stem)
                    .map(|(_, text)| String::from(*text));
                session.reply(Reply::File(text)).unwrap()
            }
            Outcome::Done(report) => {
                let report = report.unwrap();
                assert!(report.executable().is_none());
                assert_eq!(
                    refusals(report.diagnostics()),
                    [("std.env".into(), Reason::UnknownModule)]
                );
                break;
            }
            Outcome::Request(Request::Call { .. }) => {
                panic!("unexpected host request")
            }
        };
    }
}

#[test]
fn raw_program_preparation_charges_are_stable() {
    let report = Executable::check_script(
        "answer = x => x + 1\nanswer 6",
        "main",
        Vec::new(),
        &Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(report.diagnostics().is_empty());
    let charges = report.executable().unwrap().preparation_charges();
    assert_eq!(
        charges,
        fipe::admission::Charges {
            nodes: 151_383,
            edges: 151_841,
            members: 306,
            work: 2_359_942,
        }
    );
}

fn raw_reexport_diagnostic(span: fipe::token::Span) -> check::Error {
    check::Error::FileResolve {
        stem: "a".into(),
        error: resolve::Error {
            span,
            reason: Reason::UnknownModule,
        },
    }
}

fn legacy_line(
    session: &mut fipe::session::Session,
    source: &str,
    texts: &[(&str, &str)],
) -> fipe::session::Report {
    let mut outcome = session.line(source);
    loop {
        outcome = match outcome {
            Outcome::Request(Request::File { stem }) => {
                session.reply(Reply::File(
                    texts
                        .iter()
                        .find(|(n, _)| *n == stem)
                        .map(|(_, t)| String::from(*t)),
                ))
            }
            Outcome::Done(report) => return report,
            Outcome::Request(Request::Call { .. }) => {
                panic!("unexpected host call")
            }
        };
    }
}

fn checked_line(
    session: &mut CheckedSession,
    source: &str,
    texts: &[(&str, &str)],
) -> Vec<check::Error> {
    let mut outcome = session.line(source);
    loop {
        outcome = match outcome {
            Outcome::Request(Request::File { stem }) => session
                .reply(Reply::File(
                    texts
                        .iter()
                        .find(|(n, _)| *n == stem)
                        .map(|(_, t)| String::from(*t)),
                ))
                .unwrap(),
            Outcome::Done(report) => {
                return report.unwrap().diagnostics().to_vec()
            }
            Outcome::Request(Request::Call { .. }) => {
                panic!("unexpected host call")
            }
        };
    }
}

fn assert_raw_reexport(
    texts: &[(&str, &str)],
    span: fipe::token::Span,
    imported_shadow: bool,
) {
    use fipe::{session::Session, token::Span, value::Value, vm::Machine};
    let declarations = Declarations::new();
    let source = "use a.value\nvalue";
    let module = parse(lex(source)).unwrap();
    let expected = vec![raw_reexport_diagnostic(span)];
    assert_eq!(
        check::check(
            &module,
            &declarations,
            &files(texts),
            check::Options::default()
        )
        .unwrap_err(),
        expected
    );
    let checked = Executable::check_script(
        source,
        "main",
        texts
            .iter()
            .map(|(n, t)| (String::from(*n), String::from(*t)))
            .collect(),
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert_eq!(checked.diagnostics(), expected);

    let mut expected_line = expected;
    if imported_shadow {
        expected_line.push(check::Error::Resolve(resolve::Error {
            span: Span { start: 4, end: 11 },
            reason: Reason::NotExported,
        }));
    }
    let mut legacy = Session::new(declarations.clone());
    let first = legacy_line(&mut legacy, "use a.value", texts);
    assert_eq!(first.diagnostics, expected_line);
    let mut machine = Machine::new(Some(1_000_000));
    if let Some(unit) = first.unit {
        assert!(matches!(
            machine.run(&fipe::compile::compile(&unit)),
            Outcome::Done(Ok(_))
        ));
    }
    let later = legacy_line(&mut legacy, "value", texts);
    let unknown = vec![check::Error::Resolve(resolve::Error {
        span: Span { start: 0, end: 5 },
        reason: Reason::UnknownName,
    })];
    if imported_shadow {
        assert_eq!(later.diagnostics, unknown);
    } else {
        assert!(later.diagnostics.is_empty());
        assert_eq!(
            machine.run(&fipe::compile::compile(later.unit.as_ref().unwrap())),
            Outcome::Done(Ok(Value::Int(99)))
        );
    }
    let mut checked = CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert_eq!(
        checked_line(&mut checked, "use a.value", texts),
        expected_line
    );
    assert_eq!(checked_line(&mut checked, "value", texts), unknown);
}

#[test]
fn raw_imported_value_reexport_shadow_keeps_diagnostics() {
    assert_raw_reexport(
        &[
            ("a", "use b.value as c\npub use c.value"),
            ("b", "pub value = 2"),
            ("c", "pub value = 99"),
        ],
        fipe::token::Span { start: 25, end: 32 },
        true,
    );
}

#[test]
fn raw_prelude_reexport_shadow_keeps_diagnostics_and_failed_line_state() {
    assert_raw_reexport(
        &[("a", "pub use map.value"), ("map", "pub value = 99")],
        fipe::token::Span { start: 8, end: 17 },
        false,
    );
}
