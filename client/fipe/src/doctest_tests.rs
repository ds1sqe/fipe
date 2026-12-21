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
        fence_start: example.span.start,
        code_start: example.code_span.start,
        code: example.code,
    };
    let eof = Span {
        start: example.code.len(),
        end: example.code.len(),
    };
    assert_eq!(
        case.location(&graph, &Origin::This, eof, None).unwrap(),
        format!("{}:2:8", display_path(&path))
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
    assert!(error
        .message
        .starts_with("error[CLI042] cli.test.defect: source mapping error: "));
}

#[test]
fn context_requests_keep_each_cause_distinct_from_check_diagnostics() {
    let directory = Directory::new().unwrap();
    let path = directory.0.join("owner.fipe");
    fs::write(
        &path,
        "## ```fipe test\n## a = missing\n## b = absent\n## True\n## ```\n",
    )
    .unwrap();
    let graph = Graph::read(&path).unwrap();
    let blocks = graph.entry().1.logical_documentation_blocks();
    let text = &blocks[0].text;
    let example = &documentation::parse_body(text).examples[0];
    let case = Case {
        graph: &graph,
        owner: None,
        file: graph.entry().0,
        text,
        fence_start: example.span.start,
        code_start: example.code_span.start,
        code: example.code,
    };
    let fragment = parse::parse(lex::lex(case.code)).unwrap();
    let error = |context| {
        let error =
            check_fragment(&graph, context, check::COMPILE_BUDGET).unwrap_err();
        case.context_error(&graph, error, None)
    };
    assert_eq!(
        error(Context::File {
            stem: "a bé\nc",
            fragment: &fragment
        }),
        r"invalid test context: error[CHK010] check.missing-owner: missing fragment owner 'a bé\nc'"
    );
    let entry = |fragment_start| Context::Entry {
        module: &fragment,
        fragment_start,
        home: None,
    };
    assert_eq!(
        error(entry(2)),
        "invalid test context: error[CHK011] check.fragment-boundary: fragment starts inside a top-level item or expression"
    );
    let name = display_path(&path);
    let reason = "error[RES003] resolve.unknown-name: unknown name";
    assert_eq!(
        error(entry(0)),
        format!("{name}:2:8: {reason}\n{name}:3:8: {reason}")
    );
}

#[test]
fn case_setup_keeps_system_details_on_one_line() {
    let error = std::io::Error::other("a\nb\tc");
    let failure = Failure::setup(
        &cli::TEST_DIRECTORY,
        format_args!("case policy: {error}"),
    );
    assert_eq!(failure.code, 2);
    assert_eq!(
        failure.message,
        r"error[CLI040] cli.test-directory: case policy: a\nb\tc"
    );
    assert_eq!(error.to_string(), "a\nb\tc");
}
