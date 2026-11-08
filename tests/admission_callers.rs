//! The one-shot script producer through public paths: the semantics of
//! `check::check_at`, where a session line differs.

use fipe::admission::{Executable, Limits, PrepareError, ProducerLimits};
use fipe::{check, decl::Declarations, lex::lex, parse::parse};

/// The std host's declarations, as `fipe_host::declarations` loads them.
fn std_declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .commands(include_str!("../tools/host/decl/commands.fipe"))
        .unwrap();
    for (name, text) in [
        ("fs", include_str!("../tools/host/decl/fs.fipe")),
        ("sys", include_str!("../tools/host/decl/sys.fipe")),
        ("cli", include_str!("../tools/host/decl/cli.fipe")),
        ("text", include_str!("../tools/host/decl/text.fipe")),
    ] {
        declarations.module(name, text).unwrap();
    }
    declarations
}

fn script(
    source: &str,
    home: &str,
    files: &[(&str, &str)],
    declarations: &Declarations,
) -> fipe::admission::CheckedReport {
    Executable::check_script(
        source,
        home,
        files
            .iter()
            .map(|(stem, text)| ((*stem).into(), (*text).into()))
            .collect(),
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

/// The legacy `check_at` over the same parsed graph.
fn legacy(
    source: &str,
    home: &str,
    files: &[(&str, &str)],
    declarations: &Declarations,
) -> Result<(), Vec<check::Error>> {
    let files: Vec<_> = files
        .iter()
        .map(|(stem, text)| ((*stem).into(), parse(lex(text)).unwrap()))
        .collect();
    check::check_at(
        &parse(lex(source)).unwrap(),
        declarations,
        &files,
        check::Options::default(),
        Some(home),
    )
    .map(drop)
}

#[test]
fn script_producer_matches_check_at_where_a_session_line_refuses_docs() {
    let geometry = include_str!("../Documentation/examples/geometry.fipe");
    let types = include_str!("../Documentation/examples/03-types.fipe");
    let modules = include_str!("../Documentation/examples/05-modules.fipe");
    for (home, source, files) in [
        ("geometry", geometry, &[][..]),
        ("03-types", types, &[][..]),
        ("05-modules", modules, &[("geometry", geometry)][..]),
    ] {
        assert_eq!(legacy(source, home, files, &std_declarations()), Ok(()));
        let report = script(source, home, files, &std_declarations());
        assert!(
            report.diagnostics().is_empty(),
            "{home}: {:?}",
            report.diagnostics()
        );
        assert!(report.executable().is_some(), "{home}");
        assert!(report.accepted().is_none(), "a script is not a session");
        assert_eq!(report.source(), source);
    }
    // The same entry as one session line: whole-file docs do not attach.
    for source in [geometry, types] {
        let line = Executable::check_source(
            source,
            std_declarations(),
            Vec::new(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        );
        assert!(matches!(line, Err(PrepareError::InvalidSource { .. })));
    }
}

#[test]
fn script_producer_returns_every_diagnostic_check_at_does() {
    let source = "a = missing_one\nb = missing_two\nuse self.absent\na";
    let Err(expected) = legacy(source, "app", &[], &Declarations::new()) else {
        panic!("the script does not check")
    };
    assert!(expected.len() > 1, "{expected:?}");
    let report = script(source, "app", &[], &Declarations::new());
    assert_eq!(report.diagnostics(), &expected[..]);
    assert!(report.executable().is_none());
    // Syntax errors of the entry and of a file are all reported.
    let report =
        script("a = (", "app", &[("app.b", "b = )")], &Declarations::new());
    assert!(
        report.diagnostics().len() >= 2
            && report
                .diagnostics()
                .iter()
                .any(|error| matches!(error, check::Error::File { stem, .. } if stem == "app.b")),
        "{:?}",
        report.diagnostics()
    );
    assert!(report.executable().is_none());
}
