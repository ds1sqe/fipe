//! Checking written constructors across module boundaries.

use super::*;

#[test]
fn foreign_written_constructor_constraints_are_checked() {
    for body in [
        "x => 7",
        "x => missing",
        "x if 1 => Self { value: x }",
        "0 => Self { value: 1 }",
    ] {
        let mut host = Declarations::new();
        host.commands(&format!(
            "pub type Wrap {{ pub value: Integer }}\nimpl Wrap {{ {body} }}"
        ))
        .unwrap();
        let module =
            fipe::parse::parse(fipe::lex::lex("f = _ => Wrap 1")).unwrap();
        assert!(
            fipe::check::check(
                &module,
                &host,
                &[],
                fipe::check::Options::default()
            )
            .is_err(),
            "{body}"
        );
    }
    for (declarations, source) in [
        (
            "pub type Wrap { pub value: Integer }\nimpl Wrap { 0 => Self { value: 1 }, n => Self { value: n + 1 } }",
            "f = _ => Wrap 2",
        ),
        (
            "pub type Wrap { pub value: Integer }\nimpl Wrap { x (y = 2) => Self { value: x + y } }",
            "f = _ => Wrap 3",
        ),
        (
            "pub type Wrap<T> { pub value: T }\nimpl Wrap<T> { x => Self { value: x } }",
            "f = _ => (Wrap 1, Wrap \"text\")",
        ),
        (
            "pub type Wrap { pub value: Integer }\nimpl Wrap { n if n > 0 => Wrap (n - 1), _ => Self { value: 0 } }",
            "f = _ => Wrap 2",
        ),
    ] {
        let mut host = Declarations::new();
        host.commands(declarations).unwrap();
        let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
    }
}

#[test]
fn direct_file_written_constructor_reuses_its_checked_definition() {
    let file = "pub type Point { pub x: Integer }\nimpl Point { x => Self { x: x + 1 } }\npub make: Integer -> Point = x => Point x";
    let files = [(
        "point".to_owned(),
        fipe::parse::parse(fipe::lex::lex(file)).unwrap(),
    )];
    for source in [
        "use point\nf = _ => point.Point 1",
        "use point\nf = _ => point.make 1",
    ] {
        let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        let unit = fipe::check::check(
            &module,
            &Declarations::new(),
            &files,
            fipe::check::Options::default(),
        )
        .unwrap();
        assert!(unit.tables().definitions.iter().any(|d| d.label == "Self"));
    }
}

#[test]
fn invalid_foreign_constructor_diagnostics_keep_main_and_owner_spans_separate()
{
    let source = "f = _ => Wrap 1";
    let supplied = format!(
        "# {}\npub type Wrap {{ pub value: Integer }}\nimpl Wrap {{ x => missing }}",
        "padding".repeat(200)
    );
    let mut host = Declarations::new();
    host.commands(&supplied).unwrap();
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let errors = fipe::check::check(
        &module,
        &host,
        &[],
        fipe::check::Options::default(),
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| matches!(error, fipe::check::Error::Type(fipe::infer::Error { span, reason: fipe::infer::Reason::DeclarationValue { declaration, .. } }) if span.end <= source.len() && declaration.start > source.len())));
    for error in errors {
        if let fipe::check::Error::Type(error) = error {
            assert!(error.span.end <= source.len(), "{error:?}");
        }
    }
    let file_source = supplied.replace("missing", "7");
    let files = [(
        "point".to_owned(),
        fipe::parse::parse(fipe::lex::lex(&file_source)).unwrap(),
    )];
    let source = "use point\nf = _ => point.Wrap 1";
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let errors = fipe::check::check(
        &module,
        &Declarations::new(),
        &files,
        fipe::check::Options::default(),
    )
    .unwrap_err();
    for error in errors {
        if let fipe::check::Error::Type(error) = error {
            assert!(error.span.end <= source.len(), "{error:?}");
        }
    }
}

#[test]
fn supplied_constructor_checks_its_group_without_unrelated_impl_bodies() {
    for (declarations, valid) in [
        (
            "pub type Wrap { pub value: Integer }\nimpl Wrap { x => Self { value: x } }\nimpl Wrap { bad = missing }",
            true,
        ),
        (
            "pub type Wrap { pub value: Integer }\nimpl Wrap { x => Self { value: x }, bad = missing }",
            false,
        ),
    ] {
        let mut host = Declarations::new();
        host.commands(declarations).unwrap();
        let module =
            fipe::parse::parse(fipe::lex::lex("f = _ => Wrap 1")).unwrap();
        let result = fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default(),
        );
        assert_eq!(result.is_ok(), valid, "{result:?}");
    }
}
