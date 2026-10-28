use super::*;

#[test]
fn docs_keep_text_and_comments_keep_spans() {
    let input = "# ordinary\n##x\n## x\n##  x\n##! module\n";
    let result = lex(input);
    assert_eq!(result.errors, []);
    assert_eq!(result.comments, [Span { start: 0, end: 10 }]);
    assert_eq!(
        Source::new(input).slice(result.comments[0]),
        Some("# ordinary")
    );
    tokens(
        input,
        vec![
            Kind::Newline,
            Kind::Doc("x".into()),
            Kind::Newline,
            Kind::Doc("x".into()),
            Kind::Newline,
            Kind::Doc(" x".into()),
            Kind::Newline,
            Kind::Doc("! module".into()),
            Kind::Newline,
        ],
    );
    tokens(
        "a | ## doc\nb",
        vec![name("a"), S(Pipe), Kind::Doc("doc".into()), name("b")],
    );
    for input in ["##\0", "##!\u{200b}"] {
        assert_eq!(lex(input).errors.len(), 1);
    }
    for kind in [Kind::Doc(" x".into()), Kind::Doc(String::new())] {
        assert_eq!(lex(&kind.to_string()).tokens[0].kind, kind);
    }
}

#[test]
fn doc_content_ranges_exclude_markers_optional_space_and_crlf() {
    for source in ["##Résumé\r\n## value\n##\r\n## \r\n", "##\r", "## \r"] {
        let lexed = lex(source);
        assert!(lexed.errors.is_empty());
        let tokens: Vec<_> = lexed
            .tokens
            .iter()
            .filter_map(|token| {
                if let Kind::Doc(text) = &token.kind {
                    Some(text)
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(lexed.doc_lines.len(), tokens.len());
        for (line, text) in lexed.doc_lines.iter().zip(tokens) {
            assert_eq!(
                Source::new(source).slice(line.source),
                Some(text.as_str())
            );
            assert_eq!(
                line.text,
                Span {
                    start: 0,
                    end: text.len()
                }
            );
        }
    }
}

#[test]
fn multiline_quotes_keep_bytes_affixes_and_physical_positions() {
    let input = "re'한\n # \"'i |\nnext";
    let result = lex(input);
    assert_eq!(result.errors, []);
    assert_eq!(result.comments, []);
    assert_eq!(
        result.tokens[0].kind,
        affixed(
            "re",
            Written::Text {
                value: "한\n # \"".as_bytes().to_vec(),
                raw: true,
            },
            "i"
        )
    );
    assert_eq!(
        Source::new(input).slice(result.tokens[0].span),
        Some("re'한\n # \"'i")
    );
    assert_eq!(
        Source::new(input).line_col(result.tokens[2].span.start),
        (3, 1)
    );
    tokens(
        "'\n  Fipe\n    a pipeline language\n'",
        vec![string("\n  Fipe\n    a pipeline language\n", true)],
    );
    tokens(
        "\"the file \\\n       was not found\"",
        vec![string("the file was not found", false)],
    );
    tokens(
        "\"line one\\n\\\n\t\u{3000}line two\"",
        vec![string("line one\nline two", false)],
    );
    tokens("b\"a\\\n  \\xFF\"", vec![text("b", b"a\xff", "")]);
    let result = lex("'unfinished\nnext");
    assert_eq!(
        result.errors[0].reason,
        fipe::lex::Reason::UnterminatedQuote
    );
    assert_eq!(result.errors[0].span, Span { start: 0, end: 16 });
    assert_eq!(result.tokens.len(), 1);
    let result = lex("\"unfinished\nnext");
    assert_eq!(result.errors[0].span.end, 11);
    assert_eq!(result.tokens[1].kind, name("next"));
}

#[test]
fn c3_crlf_docs_drop_only_the_line_end_cr() {
    tokens(
        "## d \r\n##! m\r\n",
        vec![
            Kind::Doc("d ".into()),
            Kind::Newline,
            Kind::Doc("! m".into()),
            Kind::Newline,
        ],
    );
    tokens("## d\r", vec![Kind::Doc("d\r".into())]);
}

#[test]
fn banners_are_comments() {
    let result = lex("### x\n##########\n");
    assert_eq!(result.comments.len(), 2);
    assert!(result
        .tokens
        .iter()
        .all(|t| matches!(t.kind, Kind::Newline | Kind::Eof)));
}

#[test]
fn crlf_quotes_keep_raw_and_drop_joins() {
    tokens("'a\r\nb'", vec![string("a\r\nb", true)]);
    tokens("\"a\\\r\n  b\"", vec![string("ab", false)]);
    assert_eq!(
        lex("'a\rb'").errors[0].reason,
        fipe::lex::Reason::Stray('\r')
    );
}
