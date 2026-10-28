use fipe::{
    ast::{Entry, ExprKind, ImplMember, ItemKind, Member},
    lex::lex,
    parse::{parse, Reason},
};

#[test]
fn docs_attach_to_each_owner_and_preserve_trivia() {
    let source = "## Module\n\nuse fs\n# ordinary\n## a\n##\n## b\n\nx = 1\n## Record\ntype P {\n## horizontal\npub x: I64,\n}\ntype S {\n## choice\nC,\n}\nimpl P {\n## member\nf = self => self,\n## constructor\nx => Self { x },\n}\nf = {\n## local\ny = 2\ny\n}";
    let module = parse(lex(source)).unwrap();
    assert_eq!(module.doc.as_deref(), Some("Module"));
    assert_eq!(module.comments.len(), 1);
    assert_eq!(
        &source[module.comments[0].start..module.comments[0].end],
        "# ordinary"
    );
    let Entry::Line(id) = module.entries[1] else {
        panic!()
    };
    assert!(
        matches!(&module.expr(id).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc == "a\n\nb")
    );
    let Entry::Item(item) = &module.entries[2] else {
        panic!()
    };
    assert_eq!(item.doc.as_deref(), Some("Record"));
    let ItemKind::Type {
        members: Some(members),
        ..
    } = &item.kind
    else {
        panic!()
    };
    assert!(
        matches!(&members[0], Member::Field(field) if field.doc.as_deref() == Some("horizontal"))
    );
    let Entry::Item(item) = &module.entries[3] else {
        panic!()
    };
    let ItemKind::Type {
        members: Some(members),
        ..
    } = &item.kind
    else {
        panic!()
    };
    assert!(
        matches!(&members[0], Member::Constructor { doc: Some(doc), .. } if doc == "choice")
    );
    let Entry::Item(item) = &module.entries[4] else {
        panic!()
    };
    let ItemKind::Impl { members, .. } = &item.kind else {
        panic!()
    };
    assert!(
        matches!(&members[0], ImplMember::Named { doc: Some(doc), .. } if doc == "member")
    );
    assert!(
        matches!(&members[1], ImplMember::Constructor { doc: Some(doc), .. } if doc == "constructor")
    );
    let Entry::Line(id) = module.entries[5] else {
        panic!()
    };
    let ExprKind::Bind { value, .. } = module.expr(id).unwrap().kind else {
        panic!()
    };
    let ExprKind::Block(lines) = &module.expr(value).unwrap().kind else {
        panic!()
    };
    assert!(
        matches!(&module.expr(lines[0]).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc == "local")
    );
}

#[test]
fn misplaced_docs_are_syntax_errors() {
    for source in [
        "x = 0\n## orphan",
        "x = 0\n## doc\n1",
        "x = 0\n## doc\nuse fs",
        "x = 0\n## doc\n\n## second\ny = 1",
        "type P {\n## orphan\n}",
    ] {
        let errors = parse(lex(source)).unwrap_err();
        assert_eq!(errors[0].reason, Reason::UnattachedDoc, "{source}");
    }
    assert!(parse(lex("type S { C(\n## field\nx: I64) }")).is_err());
}

#[test]
fn invalid_comment_spans_are_rejected() {
    use fipe::token::Span;
    for spans in [
        vec![Span { start: 0, end: 1 }],
        vec![Span { start: 2, end: 10 }],
        vec![Span { start: 2, end: 2 }],
        vec![Span { start: 2, end: 5 }, Span { start: 3, end: 4 }],
    ] {
        let mut input = lex("x # c");
        input.comments = spans;
        assert_eq!(
            parse(input).unwrap_err()[0].reason,
            Reason::InvalidTokenStream
        );
    }
}

#[test]
fn separated_doc_runs_preserve_paragraphs() {
    let module =
        parse(lex("## module\n\n## first\n##\n## second\nx = 1")).unwrap();
    assert_eq!(module.doc.as_deref(), Some("module"));
    let Entry::Line(id) = module.entries[0] else {
        panic!()
    };
    assert!(
        matches!(&module.expr(id).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc == "first\n\nsecond")
    );
}

#[test]
fn the_ruled_doc_example_parses() {
    let chapter = include_str!("../../Documentation/spec/02-syntax.md");
    let source = chapter
        .rsplit_once("```fipe\n")
        .unwrap()
        .1
        .split("```")
        .next()
        .unwrap();
    let module = parse(lex(source)).unwrap();
    assert_eq!(
        module.doc.as_deref(),
        Some("Files: the shell reading of Fipe.")
    );
    let Entry::Line(id) = module.entries[1] else {
        panic!()
    };
    assert!(
        matches!(&module.expr(id).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc.contains("- depth: how far down to look"))
    );
}

#[test]
fn c1_docs_cannot_start_a_value() {
    for source in [
        "x = ## d\ny = 2",
        "impl P { f = ## d\ny = 2 }",
        "P { x: ## d\ny = 2 }",
    ] {
        assert_eq!(
            parse(lex(source)).unwrap_err()[0].reason,
            Reason::UnattachedDoc,
            "{source}"
        );
    }
    for source in ["y = 2", "f(## d\nx = 1)", "[## d\nx = 1]"] {
        assert!(parse(lex(source)).is_ok(), "{source}");
    }
}

#[test]
fn c2_name_patterns_do_not_scan_the_file() {
    let count = if cfg!(debug_assertions) {
        10_000
    } else {
        100_000
    };
    let source = "## d\nx = 1\n".repeat(count);
    let lexed = lex(&source);
    let start = std::time::Instant::now();
    assert_eq!(parse(lexed).unwrap().entries.len(), count);
    assert!(start.elapsed() < std::time::Duration::from_secs(1));
}

#[test]
fn c4_doc_before_use_points_at_doc() {
    let source = "## Module\n\n## d\nuse fs\n";
    let error = &parse(lex(source)).unwrap_err()[0];
    assert_eq!(error.reason, Reason::UnattachedDoc);
    let start = source.find("## d").unwrap();
    assert_eq!(
        error.span,
        fipe::token::Span {
            start,
            end: start + 4
        }
    );
}

#[test]
fn annotation_continuation_reaches_assignment() {
    for source in [
        "h: Integer ->\nInteger = n => n",
        "t: Integer &\nNatural = 3",
    ] {
        let module = parse(lex(source)).unwrap();
        assert!(matches!(module.entries[0], Entry::Line(_)));
    }
}

#[test]
fn prefix_chain_has_a_safe_limit() {
    let errors = parse(lex(&format!("{}True", "!".repeat(3_000)))).unwrap_err();
    assert_eq!(errors[0].reason, Reason::NestingLimit);
}

#[test]
fn trailing_assignment_continues_one_line() {
    assert!(parse(lex("z =\n5")).is_ok());
    assert!(parse(lex("z =\n\n5")).is_err());
}

#[test]
fn leading_blanks_comments_and_shebang_do_not_change_module_doc_ownership() {
    for prefix in [
        "",
        "\n\n",
        "# License.\n\n",
        "#!/path/to/fipe-runner\n# License.\n\n",
        "\u{feff}#!/path/to/fipe-runner\n\n",
    ] {
        let source = format!("{prefix}## Module.\n##\n## More module text.\n\n## Function.\npub f = x => x\n");
        let module = parse(lex(&source)).unwrap();
        assert_eq!(module.doc.as_deref(), Some("Module.\n\nMore module text."));
        let Entry::Line(id) = module.entries[0] else {
            panic!()
        };
        assert!(
            matches!(&module.expr(id).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc == "Function.")
        );
    }
}

#[test]
fn module_only_empty_module_and_interactive_docs_have_distinct_owners() {
    let module = parse(lex("# lead\n\n## Module only.")).unwrap();
    assert!(module.entries.is_empty());
    assert_eq!(module.doc.as_deref(), Some("Module only."));
    let module = parse(lex("##\n\n## First definition.\nx = 1")).unwrap();
    assert_eq!(module.doc.as_deref(), Some(""));
    let line =
        fipe::parse::parse_line(lex("## First definition.\nx = 1")).unwrap();
    assert!(line.doc.is_none());
    let Entry::Line(id) = line.entries[0] else {
        panic!()
    };
    assert!(
        matches!(&line.expr(id).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc == "First definition.")
    );
}

#[test]
fn the_old_module_marker_has_no_special_meaning() {
    let module =
        parse(lex("##! prose\n\nx = 1\n##! definition\ny = 2")).unwrap();
    assert_eq!(module.doc.as_deref(), Some("! prose"));
    let Entry::Line(id) = module.entries[1] else {
        panic!()
    };
    assert!(
        matches!(&module.expr(id).unwrap().kind, ExprKind::Bind { doc: Some(doc), .. } if doc == "! definition")
    );
}
