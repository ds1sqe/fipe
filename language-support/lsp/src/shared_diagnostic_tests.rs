use super::*;
use analysis::Primary;
use fipe_lex::lex;
use fipe_parse::parse;

fn server() -> Server {
    Server {
        formatting: None,
        host: Host::default(),
        host_dir: None,
        declaration_file_base: Host::default(),
        declaration_files: Vec::new(),
        reload_error: None,
        encoding: Encoding::Utf16,
        asked: Asked { inlay_hints: true },
        phase: Phase::Running,
        documents: BTreeMap::new(),
        analyses: RefCell::new(BTreeMap::new()),
    }
}

#[test]
fn shared_severity_codes_map_to_all_four_wire_values() {
    let server = server();
    let mut analysis = Analysis::new("missing", None, &server.host, &|_| None);
    assert_eq!(analysis.common.len(), 1);
    let location = analysis.common[0].location.clone();
    let span = (location.span.start, location.span.end);
    let message = analysis.common[0].message.clone();
    for (severity, number) in [
        (fipe_analysis::analysis::Severity::Error, 1),
        (fipe_analysis::analysis::Severity::Warning, 2),
        (fipe_analysis::analysis::Severity::Information, 3),
        (fipe_analysis::analysis::Severity::Hint, 4),
    ] {
        analysis.common[0].severity = severity;
        let diagnostic = server.analysis_diagnostic(
            &analysis,
            "file:///shared-diagnostic.fipe",
            &analysis::RenderedDiagnostic {
                span,
                message: message.clone(),
                primary: Primary::Shared(0),
                additional: Vec::new(),
            },
        );
        let wire = serde_json::to_value(diagnostic).unwrap();
        assert_eq!(wire["severity"], number);
        assert_eq!(wire["code"], "resolve.unknown-name");
    }
}

#[test]
fn imported_diagnostic_keeps_file_location_in_wire_related_information() {
    let server = server();
    let text = "use broken\nbroken.value";
    let file = "pub value: Integer = True";
    let mut analysis = Analysis::new(text, None, &server.host, &|_| None);
    let parsed = parse::parse_partial(lex::lex(file));
    let pairs = vec![(String::from("broken"), parsed.clone())];
    let origins = [(resolve::Origin::File(String::from("broken")), 1)];
    let snapshot = fipe_analysis::analysis::analyze(
        &analysis.module,
        &server.host.declarations,
        &pairs,
        fipe_analysis::analysis::Sources {
            texts: &[text, file],
            current: 0,
            origins: &origins,
            current_file: None,
        },
        fipe_analysis::analysis::Options::default(),
    )
    .unwrap();
    analysis.files.push(loader::File {
        stem: String::from("broken"),
        path: std::env::temp_dir().join("shared-diagnostic-broken.fipe"),
        text: String::from(file),
        module: parsed,
        read_error: None,
    });
    analysis.common = snapshot.diagnostics;
    analysis.diagnostic_sources = vec![Source::This, Source::File(0)];
    let (index, common) = analysis
        .common
        .iter()
        .enumerate()
        .find(|(_, diagnostic)| diagnostic.location.source == 1)
        .unwrap();
    let imported = common
        .related
        .iter()
        .find(|related| related.message == "imported here")
        .unwrap();
    let span = (imported.location.span.start, imported.location.span.end);
    let diagnostic = server.analysis_diagnostic(
        &analysis,
        "file:///shared-diagnostic-main.fipe",
        &analysis::RenderedDiagnostic {
            span,
            message: String::from("file error summary"),
            primary: Primary::Shared(index),
            additional: Vec::new(),
        },
    );
    assert_eq!(
        diagnostic.code,
        Some(lsp_types::NumberOrString::String(common.entry.code.into()))
    );
    let related = diagnostic.related_information.unwrap();
    assert!(related.iter().any(|item| {
        item.location.uri == uri::of(&analysis.files[0].path)
            && item.message == common.message
    }));
    assert!(related.iter().any(|item| item.message == "imported here"));
}
fn nested_analysis(server: &Server) -> Analysis {
    let path = std::env::temp_dir().join("shared-diagnostic-main.fipe");
    Analysis::new("use a", Some(&path), &server.host, &|path| match path
        .file_stem()
        .and_then(|stem| stem.to_str())
    {
        Some("a") => Some(String::from("use b")),
        Some("b") => Some(String::from(
            "pub first: Integer = True\npub second: I64 = 2.5",
        )),
        _ => None,
    })
}

#[test]
fn nested_file_summary_uses_the_actual_reaching_import() {
    let server = server();
    let analysis = nested_analysis(&server);
    let (rendered, primary) = analysis
        .rendered
        .iter()
        .find_map(|rendered| {
            let Primary::Shared(index) = rendered.primary else {
                return None;
            };
            std::iter::once(&index)
                .chain(&rendered.additional)
                .any(|&i| analysis.common[i].entry.code == "type.not-exact")
                .then_some((rendered, index))
        })
        .unwrap();
    assert_eq!(rendered.span, (4, 5));
    let wire = server.analysis_diagnostic(
        &analysis,
        "file:///shared-diagnostic-main.fipe",
        rendered,
    );
    assert_eq!(
        wire.code,
        Some(lsp_types::NumberOrString::String(
            analysis.common[primary].entry.code.into(),
        ))
    );
    let related = wire.related_information.unwrap();
    let file = analysis.files.iter().find(|file| file.stem == "b").unwrap();
    assert!(related
        .iter()
        .any(|item| item.location.uri == uri::of(&file.path)));
}

#[test]
fn same_use_diagnostics_keep_distinct_codes_despite_identical_summary_words() {
    let server = server();
    let mut analysis = nested_analysis(&server);
    for (_, message) in &mut analysis.diagnostics {
        *message = String::from("legacy wording changed");
    }
    let mut codes = std::collections::BTreeSet::new();
    let mut indices = std::collections::BTreeSet::new();
    for rendered in &mut analysis.rendered {
        rendered.message = String::from("identical presentation words");
    }
    for (index, common) in analysis.common.iter().enumerate() {
        let rendered = analysis::RenderedDiagnostic {
            span: (4, 5),
            message: String::from("identical presentation words"),
            primary: Primary::Shared(index),
            additional: Vec::new(),
        };
        if !["type.mismatch", "type.not-exact"].contains(&common.entry.code) {
            continue;
        }
        assert_eq!(rendered.span, (4, 5));
        let wire = server.analysis_diagnostic(
            &analysis,
            "file:///shared-diagnostic-main.fipe",
            &rendered,
        );
        assert_eq!(
            wire.code,
            Some(lsp_types::NumberOrString::String(common.entry.code.into()))
        );
        assert_eq!(wire.message, "identical presentation words");
        let file = analysis.files.iter().find(|file| file.stem == "b").unwrap();
        assert!(wire.related_information.unwrap().iter().any(|item| {
            item.location.uri == uri::of(&file.path)
                && item.message == common.message
        }));
        codes.insert(common.entry.code);
        indices.insert(index);
    }
    assert_eq!(
        codes,
        std::collections::BTreeSet::from(["type.mismatch", "type.not-exact"])
    );
    assert_eq!(indices.len(), 2);
}
#[test]
fn nested_file_wire_group_keeps_every_actual_related_error_once() {
    let server = server();
    let analysis = nested_analysis(&server);
    assert_eq!(analysis.diagnostics.len(), 1);
    assert!(analysis.diagnostics[0].1.ends_with("(and 1 more)"));
    assert_eq!(analysis.rendered.len(), 1);
    let rendered = &analysis.rendered[0];
    assert_eq!(rendered.span, (4, 5));
    assert_eq!(rendered.additional.len(), 1);
    let Primary::Shared(primary) = rendered.primary else {
        panic!("expected an imported diagnostic");
    };
    let first = &analysis.common[primary];
    let wire = server.analysis_diagnostic(
        &analysis,
        "file:///shared-diagnostic-main.fipe",
        rendered,
    );
    assert_eq!(
        wire.code,
        Some(lsp_types::NumberOrString::String(first.entry.code.into()))
    );
    assert_eq!(wire.data, Some(json!({"id": first.entry.id})));
    let related = wire.related_information.unwrap();
    for index in std::iter::once(&primary).chain(&rendered.additional) {
        let common = &analysis.common[*index];
        let source = &analysis.diagnostic_sources[common.location.source];
        let expected = server
            .location(
                &analysis,
                &"file:///shared-diagnostic-main.fipe".parse().unwrap(),
                &(
                    source.clone(),
                    (common.location.span.start, common.location.span.end),
                ),
            )
            .unwrap();
        assert!(related.iter().any(|item| {
            item.location == expected && item.message == common.message
        }));
    }
    assert_eq!(
        related
            .iter()
            .filter(|item| item.message == "imported here")
            .count(),
        1
    );
}

#[test]
fn host_messages_share_the_configuration_entry() {
    let mut server = server();
    let uri = "file:///configuration.fipe";
    server.documents.insert(uri.into(), String::from("1"));
    server.host.errors = vec![String::from("one"), String::from("two")];
    let published = server.diagnose(uri).unwrap();
    let errors = published["params"]["diagnostics"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    for (error, detail) in errors.iter().zip(["one", "two"]) {
        assert_eq!(error["code"], "host.configuration");
        assert_eq!(error["data"], json!({"id":"HST019"}));
        assert_eq!(error["message"], format!("host declarations: {detail}"));
        assert_eq!(error["severity"], 1);
    }
}
