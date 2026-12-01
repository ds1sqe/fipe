use super::*;
#[test]
fn mapping_rejects_missing_origins_invalid_spans_and_the_real_entry_barrier() {
    let directory = Directory::new().unwrap();
    let path = directory.0.join("entry.fipe");
    let source = "## ```fipe test\n## True\n## ```\n";
    fs::write(&path, source).unwrap();
    let graph = Graph::read(&path).unwrap();
    let blocks = graph.entry().1.logical_documentation_blocks();
    let text = &blocks[0].text;
    let example = &documentation::parse_body(text).examples[0];
    let case = Case {
        graph: &graph,
        owner: None,
        file: graph.entry().0,
        text,
        code_start: example.code_span.start,
        code: example.code,
    };
    let eof = Span {
        start: example.code.len(),
        end: example.code.len(),
    };
    assert_eq!(
        case.location(&graph, &Origin::This, eof, None).unwrap(),
        format!("{}:2:8", path.display())
    );
    let barrier = Span {
        start: source.len(),
        end: source.len() + 1,
    };
    assert!(case
        .location(&graph, &Origin::This, barrier, Some(source.len() + 2))
        .is_err());
    assert!(case
        .location(
            &graph,
            &Origin::File("missing".into()),
            Span { start: 0, end: 0 },
            None
        )
        .is_err());
    let missing = Text {
        text: text.text.clone(),
        lines: Vec::new(),
    };
    let missing_case = Case {
        text: &missing,
        ..case
    };
    assert!(missing_case
        .location(&graph, &Origin::This, Span { start: 0, end: 1 }, None)
        .is_err());
    let error = missing_case
        .execute(&Options {
            file: path,
            budget: 1000,
            compile_budget: 1000,
            standard: false,
            profile: SourceProfile::Legacy,
        })
        .err()
        .unwrap();
    assert_eq!(error.code, 2);
    assert!(error.message.contains("source mapping error"));
}
