use fipe::documentation::{parse, Kind};

#[test]
fn structural_entries_keep_markdown_continuations_and_exact_byte_ranges() {
    let text = "Résumé.\r\n- x: First `value`.\r\n  More about x.\r\n\r\n  Another paragraph.\r\n- y:\r\n-> Result.\r\n  More result.\r\n";
    let doc = parse(text);
    assert_eq!(doc.entries.len(), 3);
    assert_eq!(doc.entries[0].kind, Kind::Parameter("x"));
    assert_eq!(
        doc.entries[0].description,
        "First `value`.\r\n  More about x.\r\n\r\n  Another paragraph."
    );
    assert_eq!(doc.entries[1].description, "");
    assert_eq!(doc.entries[2].kind, Kind::Return);
    assert_eq!(doc.entries[2].description, "Result.\r\n  More result.");
    for entry in &doc.entries {
        assert!(
            text[entry.span.start..entry.span.end].ends_with(entry.description)
        );
    }
}

#[test]
fn fences_protect_tags_and_only_explicit_test_metadata_requests_execution() {
    let text = "````fipe\n- missing: literal\n```\n-> literal\n`````\n~~~fipe test\nTrue\n~~~\n```fipe test ignored\nFalse\n```\n- x: Actual.\n-> Actual result.";
    let doc = parse(text);
    assert_eq!(doc.entries.len(), 2);
    assert_eq!(doc.examples.len(), 3);
    assert_eq!(
        doc.examples[0].code,
        "- missing: literal\n```\n-> literal\n"
    );
    assert!(!doc.examples[0].is_test());
    assert!(doc.examples[1].is_test());
    assert!(!doc.examples[2].is_test());
    for example in &doc.examples {
        assert!(example.closed);
        assert_eq!(
            text.get(example.code_span.start..example.code_span.end),
            Some(example.code)
        );
        assert!(!text[example.span.start..example.span.end].is_empty());
    }
}

#[test]
fn quotes_indented_code_and_non_structural_prose_are_literal() {
    let text = "> - missing: quoted\n    - missing: indented\n\t- missing: tab\n* missing: another list\n- missing:text\n- two words: text\n- X: capital\n->not a return\ntext -> prose\n  - x: Actual.\n   -> Actual result.";
    let doc = parse(text);
    assert_eq!(doc.entries.len(), 2);
    assert_eq!(doc.entries[0].kind, Kind::Parameter("x"));
    assert_eq!(doc.entries[1].kind, Kind::Return);
}

#[test]
fn malformed_or_unclosed_fences_cannot_expose_structural_heads() {
    let text = "  ```fipe test\r\nTrue\r\n~~~\r\n``` trailing\r\n- missing: still code";
    let doc = parse(text);
    assert!(doc.entries.is_empty());
    assert_eq!(doc.examples.len(), 1);
    let example = &doc.examples[0];
    assert!(example.is_test());
    assert!(!example.closed);
    assert_eq!(
        example.code,
        "True\r\n~~~\r\n``` trailing\r\n- missing: still code"
    );
    assert_eq!(example.span.end, text.len());
    assert!(parse("```fipe`bad\n- x: prose").examples.is_empty());
    assert!(parse("    ```fipe\n").examples.is_empty());
}

#[test]
fn duplicate_entries_are_retained_without_interpreting_their_prose() {
    let doc = parse("- x: first\n- x: second\n-> first\n-> second");
    assert_eq!(doc.entries.len(), 4);
    assert_eq!(doc.entries[0].description, "first");
    assert_eq!(doc.entries[1].description, "second");
    assert_eq!(doc.entries[2].kind, Kind::Return);
    assert_eq!(doc.entries[3].kind, Kind::Return);
}

#[test]
fn symbol_links_keep_dot_paths_and_exclude_literal_code_and_markdown_links() {
    let text = "Résumé: [`Type`], [`function`], [`self.helper.Type.field`].\n`code` and `` [`literal`] ``; \\[`escaped`] and [`web`](https://example.com).\n![`image`] and [`reference`][label].\n```fipe\n[`example`]\n```\n    [`indented`]\n> [`quoted`]\n[`bad..path`] [`Type<T>`] [`2bad`]";
    let doc = parse(text);
    assert_eq!(
        doc.links.iter().map(|link| link.target).collect::<Vec<_>>(),
        ["Type", "function", "self.helper.Type.field"]
    );
    for link in &doc.links {
        assert_eq!(
            &text[link.span.start..link.span.end],
            format!("[`{}`]", link.target)
        );
    }
}

#[test]
fn multiline_inline_code_and_unicode_escapes_remain_literal() {
    let doc = parse(
        "A ``multiline\n[`literal`]\ncode`` then [`actual`].\n\\한 [`Type`]\\",
    );
    assert_eq!(
        doc.links.iter().map(|link| link.target).collect::<Vec<_>>(),
        ["actual", "Type"]
    );
    for text in [
        "\\",
        "[`",
        "[`x`",
        "``",
        "한\\글",
        "\\é[`x`]",
        "`[`x`]",
        "[`한글`]",
    ] {
        let _ = parse(text);
    }
}

#[test]
fn ordinary_markdown_links_own_their_labels_and_destinations() {
    let doc = parse("[See [`Type`]](https://example.com/[`url`]) and ![an [`image`]](image.png).\n[Another [`label`]][reference] then [`actual`].");
    assert_eq!(
        doc.links.iter().map(|link| link.target).collect::<Vec<_>>(),
        ["actual"]
    );
}

#[test]
fn long_unmatched_bracket_runs_do_not_rescan_the_remaining_document() {
    let text = format!("{} [guide](url) then [`actual`].", "[".repeat(20_000));
    let doc = parse(&text);
    assert_eq!(doc.links.len(), 1);
    assert_eq!(doc.links[0].target, "actual");
}

#[test]
fn parsed_documentation_maps_links_and_examples_to_original_crlf_source() {
    use fipe::token::Span;

    let source = "\u{feff}#!/usr/bin/env -S fipe run\r\n# License.\r\n\r\n## Résumé [`Type`].\r\n##\r\n## ```fipe test\r\n## True\r\n## ```\r\n\r\n## Definition [`other`].\r\npub x = 1\r\n";
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let text = module.doc.as_ref().unwrap();
    let document = parse(text);
    let span = text.source_span(document.links[0].span).unwrap();
    assert_eq!(&source[span.start..span.end], "[`Type`]");
    let example = &document.examples[0];
    let code = example.code_span.start;
    let location = text
        .source_span(Span {
            start: code,
            end: code + 4,
        })
        .unwrap();
    assert_eq!(&source[location.start..location.end], "True");
    for offset in 0..=text.len() {
        if text.is_char_boundary(offset) {
            let original = text.source_offset(offset).unwrap();
            assert_eq!(text.text_offset(original), Some(offset));
        } else {
            assert_eq!(text.source_offset(offset), None);
        }
    }
    let marker = source.find("## Résumé").unwrap();
    assert_eq!(text.text_offset(marker), None);
    assert_eq!(text.text_offset(marker + 1), None);
    assert_eq!(text.text_offset(marker + 2), None);
    assert_eq!(text.source_offset(text.len() + 1), None);
    assert_eq!(text.source_span(Span { start: 2, end: 1 }), None);
    assert_eq!(text.source_offset(usize::MAX), None);
    let fipe::ast::Entry::Line(id) = module.entries[0] else {
        panic!()
    };
    let fipe::ast::ExprKind::Bind {
        doc: Some(definition),
        ..
    } = &module.expr(id).unwrap().kind
    else {
        panic!()
    };
    let link = &parse(definition).links[0];
    let location = definition.source_span(link.span).unwrap();
    assert_eq!(&source[location.start..location.end], "[`other`]");
}

#[test]
fn caller_owned_plain_documentation_has_no_fabricated_source_location() {
    let text = fipe::documentation::Text::from(String::from("Plain text."));
    assert_eq!(&*text, "Plain text.");
    assert_eq!(text.source_offset(0), None);
    assert_eq!(text.text_offset(0), None);
}

#[test]
fn malformed_caller_owned_mappings_do_not_panic_or_map_unrelated_bytes() {
    use fipe::{
        documentation::{Line, Text},
        token::Span,
    };
    for line in [
        Line {
            text: Span { start: 0, end: 2 },
            source: Span { start: 4, end: 5 },
        },
        Line {
            text: Span { start: 0, end: 1 },
            source: Span { start: 4, end: 5 },
        },
        Line {
            text: Span { start: 3, end: 2 },
            source: Span { start: 4, end: 5 },
        },
        Line {
            text: Span { start: 0, end: 2 },
            source: Span {
                start: usize::MAX,
                end: 0,
            },
        },
    ] {
        let text = Text {
            text: "é".into(),
            lines: vec![line],
        };
        assert_eq!(text.source_offset(0), None);
        assert_eq!(text.source_offset(1), None);
        assert_eq!(text.text_offset(4), None);
    }
}

#[test]
fn source_blocks_keep_every_owner_and_never_inherit_parent_documentation() {
    let source = "## Module.\n\n## Type.\npub type T {\n## Field.\npub x: I64,\n}\ntype Choice {\n## Choice.\nOne(x: I64), None\n}\n## Implementation.\nimpl T {\n## Member.\nget = self => self.x,\n## Construction.\nx => Self { x },\n}\n## Function.\nf = x => {\n## Local.\ny = x\ny\n}";
    let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let blocks = module.documentation_blocks();
    assert_eq!(
        blocks
            .iter()
            .map(|block| block.text.text.as_str())
            .collect::<Vec<_>>(),
        [
            "Module.",
            "Type.",
            "Field.",
            "Choice.",
            "Implementation.",
            "Member.",
            "Construction.",
            "Function.",
            "Local."
        ]
    );
    assert!(blocks[0].owner.is_none());
    assert!(blocks[4].name.is_none());
    assert!(blocks[6].name.is_none());
    for block in blocks {
        for line in &block.text.lines {
            assert_eq!(
                &source[line.source.start..line.source.end],
                &block.text[line.text.start..line.text.end]
            );
        }
        if let Some(name) = block.name {
            assert_eq!(
                module.documentation_at(name.start),
                Some(&**block.text)
            );
            assert!(core::ptr::eq(
                module.documentation_text_at(name.start).unwrap(),
                block.text
            ));
        }
    }
    assert_eq!(
        module.documentation_at(source.find("Choice {").unwrap()),
        None
    );
    assert_eq!(
        module.documentation_at(source.find("self.x").unwrap()),
        None
    );
}

#[test]
fn recovered_entries_do_not_publish_unattached_documentation_blocks() {
    let source = "## Module.\n\nf = x => {\n## Local.\ny = 1\nz = }\n";
    let module = fipe::parse::parse_partial(fipe::lex::lex(source));
    assert!(!module.errors.is_empty());
    let blocks = module.documentation_blocks();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].text.text, "Module.");
}

#[test]
fn short_malformed_markdown_keeps_all_ranges_on_utf8_boundaries() {
    let alphabet = [
        "[", "]", "`", "\\", "é", "한", "\n", " ", "~", "x", ":", "-", ">",
    ];
    for a in alphabet {
        for b in alphabet {
            for c in alphabet {
                let source = format!("{a}{b}{c}");
                let doc = parse(&source);
                for entry in doc.entries {
                    assert!(source
                        .get(entry.span.start..entry.span.end)
                        .is_some());
                }
                for example in doc.examples {
                    assert!(source
                        .get(example.span.start..example.span.end)
                        .is_some());
                    assert_eq!(
                        source.get(
                            example.code_span.start..example.code_span.end
                        ),
                        Some(example.code)
                    );
                }
                for link in doc.links {
                    assert!(source
                        .get(link.span.start..link.span.end)
                        .is_some());
                }
            }
        }
    }
}

#[test]
fn ordinary_link_labels_ignore_inline_code_brackets_and_escapes() {
    for marker in ["]", "[", "\\]", "\\["] {
        let text = format!("[Guide `{marker}` then [`x`]](https://example.com) then [`actual`].");
        let doc = parse(&text);
        assert_eq!(
            doc.links.iter().map(|link| link.target).collect::<Vec<_>>(),
            ["actual"],
            "{text}"
        );
    }
}

#[test]
fn multiline_inline_code_protects_structural_heads_and_unicode_spans() {
    for newline in ["\n", "\r\n"] {
        let text = "Résumé ``example\n- missing: literal\n-> literal\n`` then prose.\n- x: Actual.\n-> Result.".replace('\n', newline);
        let doc = parse(&text);
        assert_eq!(
            doc.entries
                .iter()
                .map(|entry| entry.kind)
                .collect::<Vec<_>>(),
            [Kind::Parameter("x"), Kind::Return]
        );
        for entry in doc.entries {
            assert!(text[entry.span.start..entry.span.end]
                .ends_with(entry.description));
        }
    }
    assert_eq!(parse("Unclosed ``code\n- x: Actual.").entries.len(), 1);
    assert_eq!(parse("Escaped \\`code\n- x: Actual.\n`").entries.len(), 1);
}

#[test]
fn literal_heads_do_not_interrupt_a_real_entry_continuation() {
    let text =
        "- x: An ``example\n  - missing: literal\n  `` then prose.\n-> Actual.";
    let doc = parse(text);
    assert_eq!(doc.entries.len(), 2);
    assert_eq!(
        doc.entries[0].description,
        "An ``example\n  - missing: literal\n  `` then prose."
    );
    assert_eq!(doc.entries[1].kind, Kind::Return);
}

#[test]
fn markdown_destination_backticks_do_not_open_prose_code_spans() {
    let doc = parse("[Guide](url`) then [`actual`].\nAn `example\n- missing: literal\n` then prose.\n- x: Actual.");
    assert_eq!(
        doc.links.iter().map(|link| link.target).collect::<Vec<_>>(),
        ["actual"]
    );
    assert_eq!(
        doc.entries
            .iter()
            .map(|entry| entry.kind)
            .collect::<Vec<_>>(),
        [Kind::Parameter("x")]
    );
}

#[test]
fn ordinary_link_labels_keep_parentheses_literal() {
    for marker in ["(", ")", "\\(", "\\)", "`(`", "`)`"] {
        for destination in [
            "(https://example.com/a(b)c)",
            "(https://example.com/a\\)b)",
            "(https://example.com/[literal)",
            "[reference]",
        ] {
            let text = format!(
                "[Guide {marker} then [`x`]]{destination} then [`actual`]."
            );
            let doc = parse(&text);
            assert_eq!(
                doc.links.iter().map(|link| link.target).collect::<Vec<_>>(),
                ["actual"],
                "{text}"
            );
            let link = &doc.links[0];
            assert_eq!(&text[link.span.start..link.span.end], "[`actual`]");
        }
    }
}
