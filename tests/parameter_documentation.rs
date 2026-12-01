use std::fmt::Write as _;

use fipe::{
    documentation::{parse_body, IssueReason},
    lex::lex,
    parse::parse,
    token::Span,
};

const BODIES: [&str; 4] = [
    "First [`blend`].\n\n| Column | Meaning |\n|---|---|\n| x | First |\n- literal: list\n-> literal return",
    "Second.\n```fipe test\nblend 1 2 3 4\n```\n    indented\n\\path  ",
    "Third.",
    "Fourth.",
];

fn fixture(style: usize) -> String {
    let mut source = String::from(
        "## Arithmetic.\n\n## Add four inputs.\n## -> Their sum.\n",
    );
    if style == 0 {
        for (name, body) in ["x", "y", "z", "w"].into_iter().zip(BODIES) {
            let mut lines = body.split('\n');
            writeln!(source, "## - {name}: {}", lines.next().unwrap()).unwrap();
            for line in lines {
                writeln!(source, "##   \\ {line}").unwrap();
            }
        }
    }
    source.push_str("pub blend: I64 -> I64 -> I64 -> I64 -> I64 =\n");
    if style == 1 || style == 2 {
        for (slot, (name, body)) in
            ["x", "y", "z", "w"].into_iter().zip(BODIES).enumerate()
        {
            for (row, line) in body.split('\n').enumerate() {
                let guides = "| ".repeat(slot);
                let payload = if style == 1 && row == 0 {
                    format!("- {name}: {line}")
                } else {
                    format!("\\{line}")
                };
                writeln!(source, "    ## {guides}{payload}").unwrap();
            }
        }
    }
    if style == 3 {
        for (name, body) in ["x", "y", "z", "w"].into_iter().zip(BODIES) {
            let mut lines = body.split('\n');
            writeln!(source, "    {name} ## {}", lines.next().unwrap())
                .unwrap();
            for line in lines {
                writeln!(source, "      ## {line}").unwrap();
            }
        }
        source.push_str("    => x + y + z + w\n");
    } else {
        source.push_str("    x y z w => x + y + z + w\n");
    }
    source.push_str("blend 1 2 3 4\n");
    source
}

#[test]
#[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn all_four_rich_presentations_have_one_owner_and_truthful_maps() {
    for style in 0..4 {
        let source = fixture(style).replace('\n', "\r\n");
        let module = parse(lex(&source))
            .unwrap_or_else(|errors| panic!("{source}\n{errors:?}"));
        assert_eq!(module.documentation_issues(), [], "{source}");
        let blocks = module.logical_documentation_blocks();
        let parameters: Vec<_> = blocks
            .iter()
            .filter(|block| block.parameter.is_some())
            .collect();
        assert_eq!(parameters.len(), 4, "{blocks:?}");
        for (slot, (block, expected)) in
            parameters.into_iter().zip(BODIES).enumerate()
        {
            let parameter = block.parameter.as_ref().unwrap();
            assert_eq!(parameter.slot, Some(slot));
            assert!(parameter.pattern.is_some());
            assert_eq!(&**block.text, expected, "{style}");
            for line in &block.text.lines {
                assert_eq!(
                    &block.text[line.text.start..line.text.end],
                    &source[line.source.start..line.source.end]
                );
                for offset in line.text.start..=line.text.end {
                    if block.text.is_char_boundary(offset) {
                        let mapped = block.text.source_offset(offset).unwrap();
                        assert_eq!(
                            block.text.text_offset(mapped),
                            Some(offset)
                        );
                    }
                }
            }
        }
        assert_eq!(
            blocks
                .iter()
                .map(|block| parse_body(&block.text).links.len())
                .sum::<usize>(),
            1
        );
        assert_eq!(
            blocks
                .iter()
                .map(|block| parse_body(&block.text).examples.len())
                .sum::<usize>(),
            1
        );
        let declarations = fipe::decl::Declarations::new();
        let resolved =
            fipe::resolve::resolve(&module, &declarations, &[]).unwrap();
        assert_eq!(resolved.documentation_links.len(), 1);
        assert!(resolved.documentation_links[0].target.is_some());
        let unit = fipe::check::check(
            &module,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
        let program = fipe::compile::compile(&unit);
        assert!(matches!(
            fipe::vm::Machine::new(Some(10_000)).run(&program),
            fipe::embed::Outcome::Done(Ok(fipe::value::Value::Int(10)))
        ));
        let mut preserve = fipe::format::Options::default();
        preserve.set("signature", "preserve").unwrap();
        preserve.set("docs", "preserve").unwrap();
        for options in [preserve, fipe::format::Options::default()] {
            let shared =
                options.signature == fipe::format::SignatureStyle::Shared;
            let output = fipe::format::format_with(&source, options).unwrap();
            assert_eq!(
                fipe::format::format_with(&output, options).unwrap(),
                output
            );
            assert!(!output.replace("\r\n", "").contains('\n'));
            let formatted = parse(lex(&output)).unwrap();
            assert!(formatted.documentation_issues().is_empty());
            let formatted_blocks = formatted.logical_documentation_blocks();
            let definition = formatted_blocks
                .iter()
                .find(|block| {
                    block.parameter.is_none()
                        && block.name.is_some_and(|name| {
                            &output[name.start..name.end] == "blend"
                        })
                })
                .unwrap();
            let mut expected = BODIES;
            if shared {
                expected[1] = "Second.\n\n    indented\n\\path  ";
            }
            let parameters: Vec<_> = formatted_blocks
                .iter()
                .filter(|block| block.parameter.is_some())
                .collect();
            assert_eq!(parameters.len(), 4);
            for (slot, (block, body)) in
                parameters.iter().zip(expected).enumerate()
            {
                let parameter = block.parameter.as_ref().unwrap();
                assert_eq!(block.owner, definition.owner);
                assert_eq!(parameter.slot, Some(slot));
                assert_eq!(
                    parameter.name.as_deref(),
                    Some(["x", "y", "z", "w"][slot])
                );
                assert!(parameter.pattern.is_some());
                assert_eq!(
                    &**block.text, body,
                    "style {style}, shared {shared}"
                );
            }
            let mut examples = Vec::new();
            for block in &formatted_blocks {
                for example in parse_body(&block.text).examples {
                    assert_eq!(block.owner, definition.owner);
                    if shared {
                        assert!(block.parameter.is_none());
                    } else {
                        assert_eq!(
                            block.parameter.as_ref().unwrap().slot,
                            Some(1)
                        );
                    }
                    examples.push((
                        example.info.to_owned(),
                        example.code.to_owned(),
                        example.closed,
                    ));
                }
                for line in &block.text.lines {
                    assert_eq!(
                        &block.text[line.text.start..line.text.end],
                        &output[line.source.start..line.source.end]
                    );
                    for offset in line.text.start..=line.text.end {
                        if block.text.is_char_boundary(offset) {
                            let mapped =
                                block.text.source_offset(offset).unwrap();
                            assert_eq!(
                                block.text.text_offset(mapped),
                                Some(offset)
                            );
                        }
                    }
                }
            }
            assert_eq!(
                examples,
                [("fipe test".to_owned(), "blend 1 2 3 4\n".to_owned(), true)]
            );
        }
    }
}

#[test]
fn named_headers_keep_names_and_unnamed_headers_keep_depth_not_columns() {
    let source = "f =\n ## | | - y: y body\n ## - x: x body\n x y => x\n";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    assert_eq!(blocks[0].parameter.as_ref().unwrap().slot, Some(1));
    assert_eq!(blocks[1].parameter.as_ref().unwrap().slot, Some(0));
    assert!(module.documentation_issues().is_empty());
    let source = "f =\n ## \\- x: literal\n ## | second\n ## | \\| table\n ## | \\\\path\n x y => x\n";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    assert_eq!(&**blocks[0].text, "- x: literal");
    assert_eq!(&**blocks[1].text, "second\n| table\n\\path");
}

#[test]
fn inline_header_docs_keep_physical_blank_boundaries_after_every_pipe() {
    for newline in ["\n", "\r\n"] {
        for operator in ["|", "|:", "|!", "||", "&&"] {
            for tail in [
                "## First.\n\nx => x",
                "## First.\n \t\n## Second.\nx y => x",
                "## First.\nx ## Beside.\n\n=> x",
                "## First.\nx ## Beside.\n\nif x > 0 => x",
            ] {
                let source =
                    format!("1 {operator} {tail}").replace('\n', newline);
                assert!(parse(lex(&source)).is_err(), "{source:?}");
                let partial = fipe::parse::parse_partial(lex(&source));
                assert!(!partial.errors.is_empty(), "{source:?}");
                assert!(
                    partial
                        .logical_documentation_blocks()
                        .iter()
                        .all(|block| !block.text.text.contains("First.")),
                    "detached docs acquired an owner: {source:?}"
                );
            }
            for tail in [
                "## First.\nx => x",
                "## First.\n## Second.\nx => x",
                "## First.\nx ## Beside.\n=> x",
                "## First.\nx ## Beside.\nif x > 0 => x",
            ] {
                let source =
                    format!("1 {operator} {tail}").replace('\n', newline);
                let module = parse(lex(&source)).unwrap();
                for block in module.logical_documentation_blocks() {
                    assert!(block.parameter.is_some(), "{source:?}");
                    for line in &block.text.lines {
                        assert_eq!(
                            &block.text.text[line.text.start..line.text.end],
                            &source[line.source.start..line.source.end]
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn ordinary_header_docs_do_not_fold_a_blank_before_a_guard_or_arrow() {
    for newline in ["\n", "\r\n"] {
        for source in [
            "f =\n## First.\nx ## Beside.\n\n=> x",
            "f =\n## First.\nx ## Beside.\n\nif x > 0 => x",
            "f = ## First.\n\nx => x",
            "f =\n## First.\n\nx => x",
        ] {
            let source = source.replace('\n', newline);
            assert!(parse(lex(&source)).is_err(), "{source:?}");
        }
    }
}

#[test]
fn invalid_attachments_are_visible_separate_issues() {
    let source = "## module\n\n## - x: canonical\nf =\n ## - absent: unknown\n ## - x: duplicate\n x => x\n";
    let module = parse(lex(source)).unwrap();
    let issues = module.documentation_issues();
    assert!(
        issues.iter().any(|issue| matches!(
            issue.reason,
            IssueReason::UnknownParameter(_)
        )),
        "{issues:?}"
    );
    assert!(
        issues
            .iter()
            .any(|issue| issue.reason == IssueReason::DuplicateParameter),
        "{issues:?}"
    );
    assert_eq!(
        module
            .logical_documentation_blocks()
            .iter()
            .filter(|block| block.parameter.is_some())
            .count(),
        3
    );
    assert!(fipe::resolve::resolve(
        &module,
        &fipe::decl::Declarations::new(),
        &[]
    )
    .is_ok());
    let module = parse(lex(
        "f =\n ## | second\n ## first again\n ## | | nonexistent\n x y => x\n",
    ))
    .unwrap();
    let issues = module.documentation_issues();
    assert!(issues
        .iter()
        .any(|issue| issue.reason == IssueReason::DecreasingDepth));
    assert!(issues
        .iter()
        .any(|issue| issue.reason == IssueReason::MissingParameter(2)));
}

#[test]
fn canonical_indented_heads_remain_heads_and_quoted_rows_are_body() {
    let source = "## module\n\n## - x: first\n##   - y: second\n##   \\ - literal: retained\n##   \\ -> retained\n## Other prose.\nf = x y => x\n";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameters: Vec<_> = blocks
        .iter()
        .filter(|block| block.parameter.is_some())
        .collect();
    assert_eq!(parameters.len(), 2);
    assert_eq!(
        &**parameters[1].text,
        "second\n- literal: retained\n-> retained"
    );
    assert!(blocks.iter().any(|block| &**block.text == "Other prose."));
    assert!(parse_body(&parameters[1].text).entries.is_empty());
    let span = parameters[1]
        .text
        .source_span(Span { start: 7, end: 16 })
        .unwrap();
    assert_eq!(&source[span.start..span.end], "- literal");
}

#[test]
fn moving_documentation_does_not_change_lexical_link_scope() {
    for documentation in [
        "## - x: [`x`] [`f`]\nf = x => x",
        "f =\n## - x: [`x`] [`f`]\nx => x",
        "f =\n## [`x`] [`f`]\nx => x",
        "f = x ## [`x`] [`f`]\n=> x",
    ] {
        let source = format!("## module\n\nx = 42\n{documentation}\n");
        let module = parse(lex(&source)).unwrap();
        let resolved = fipe::resolve::resolve(
            &module,
            &fipe::decl::Declarations::new(),
            &[],
        )
        .unwrap();
        assert_eq!(resolved.documentation_links.len(), 2);
        let outer = Span {
            start: source.find("x = 42").unwrap(),
            end: source.find("x = 42").unwrap() + 1,
        };
        assert_eq!(
            resolved.documentation_links[0].target,
            Some(fipe::resolve::Target::Local { site: outer }),
            "{documentation}"
        );
        assert!(resolved.documentation_links[1].target.is_some());
    }
}

#[test]
fn header_transport_preserves_unicode_whitespace_empty_rows_and_fence_heads() {
    let source = "f =\r\n ## - x: Résumé 😀\r\n ## \\\t  \r\n ## \\\\path\r\n ## ```text\r\n ## - y: literal in fence\r\n ## ```\r\n ## - y: second\r\n x y => x\r\n";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    assert_eq!(blocks.len(), 2);
    assert_eq!(
        &**blocks[0].text,
        "Résumé 😀\n\t  \n\\path\n```text\n- y: literal in fence\n```"
    );
    assert_eq!(parse_body(&blocks[0].text).examples.len(), 1);
    for block in blocks {
        for line in &block.text.lines {
            assert_eq!(
                &block.text[line.text.start..line.text.end],
                &source[line.source.start..line.source.end]
            );
        }
    }
}

#[test]
fn actual_arms_returning_functions_patterns_and_physical_gaps_remain_structural(
) {
    let source = "f: I64 -> I64 -> I64 =\n ## Only the actual first argument.\n x => (y => x + y)";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].parameter.as_ref().unwrap().slot, Some(0));
    let module = parse(lex("f =\n## whole tuple\n(x, y) => x")).unwrap();
    let blocks = module.logical_documentation_blocks();
    assert!(blocks[0].parameter.as_ref().unwrap().name.is_none());
    assert!(blocks[0].parameter.as_ref().unwrap().pattern.is_some());
    for source in [
        "f = x ## one\n\n=> x",
        "f =\n## first\n\nx => x",
        "f = x\n## detached\n=> x",
        "x = 1 ## trailing expression\ny = 2",
    ] {
        assert!(parse(lex(source)).is_err(), "{source}");
    }
    let source = "f =\n## - x: defaulted\n(x = 1) if x > 0 => x";
    let module = parse(lex(source)).unwrap();
    assert_eq!(
        module.logical_documentation_blocks()[0]
            .parameter
            .as_ref()
            .unwrap()
            .name
            .as_deref(),
        Some("x")
    );
}

#[test]
fn unmapped_synthetic_definition_bodies_keep_text_without_fabricating_maps() {
    let mut module = parse(lex("f: (x: I64) -> I64")).unwrap();
    let fipe::ast::Entry::Item(item) = &mut module.entries[0] else {
        panic!()
    };
    item.doc = Some(String::from("- x: synthetic\n  \\ | table").into());
    let blocks = module.logical_documentation_blocks();
    assert_eq!(&**blocks[0].text, "synthetic\n| table");
    assert!(blocks[0].text.lines.is_empty());
}

#[test]
fn legacy_escaped_links_unc_paths_and_hard_breaks_keep_their_meaning() {
    let source = "## module\n\n## - x: First.  \n##   \\[`missing`]\n##   \\\\server\\share  \n##   More.  \nf = x => x";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameter = blocks
        .iter()
        .find(|block| block.parameter.is_some())
        .unwrap();
    assert_eq!(
        &**parameter.text,
        "First.  \n\\[`missing`]\n\\\\server\\share  \nMore.  "
    );
    assert!(parse_body(&parameter.text).links.is_empty());
    let resolved =
        fipe::resolve::resolve(&module, &fipe::decl::Declarations::new(), &[])
            .unwrap();
    assert!(resolved.documentation_links.is_empty());
    for line in &parameter.text.lines {
        assert_eq!(
            &parameter.text[line.text.start..line.text.end],
            &source[line.source.start..line.source.end]
        );
    }
}

#[test]
fn compatible_multiple_arms_keep_slots_and_ambiguous_names_are_preserved() {
    for (patterns, expected) in
        [("x => x, x => x", Some(0)), ("x => x, y => y", None)]
    {
        let source = format!("## module\n\n## - x: shared\nf = {patterns}");
        let module = parse(lex(&source)).unwrap();
        let blocks = module.logical_documentation_blocks();
        let parameter = blocks
            .iter()
            .find_map(|block| block.parameter.as_ref())
            .unwrap();
        assert_eq!(parameter.slot, expected);
        assert!(parameter.pattern.is_none());
        if expected.is_none() {
            assert!(module.documentation_issues().iter().any(
                |issue| matches!(
                    issue.reason,
                    IssueReason::AmbiguousParameter(_)
                )
            ));
        } else {
            assert!(module.documentation_issues().is_empty());
        }
    }
}

#[test]
fn separate_arm_headers_do_not_share_duplicate_or_depth_state() {
    for source in [
        "f =\n## - x: first arm\nx if x > 0 => x,\n## - y: fallback arm\ny => y\nf 1",
        "f =\n## - x: first arm\nx if x > 0 => x,\n## - x: fallback arm\nx => x\nf 1",
        "f =\n## | second slot in first arm\nx y if x > 0 => y,\n## first slot in fallback arm\na b => a\nf 1 2",
    ] {
        let module = parse(lex(source)).unwrap();
        assert_eq!(module.documentation_issues(), [], "{source}");
        let blocks = module.logical_documentation_blocks();
        let parameters: Vec<_> = blocks
            .iter()
            .filter_map(|block| block.parameter.as_ref())
            .collect();
        assert_eq!(parameters.len(), 2);
        assert_ne!(parameters[0].arm, parameters[1].arm);
        assert_ne!(parameters[0].pattern, parameters[1].pattern);
        assert!(fipe::check::check(
            &module,
            &fipe::decl::Declarations::new(),
            &[],
            fipe::check::Options::default(),
        )
        .is_ok());
    }
}

#[test]
fn unknown_header_names_are_not_resolved_in_another_arm() {
    let module = parse(lex(
        "f =\n## - y: invalid for this arm\nx if x > 0 => x, y => y\nf 1",
    ))
    .unwrap();
    let issues = module.documentation_issues();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].reason, IssueReason::UnknownParameter("y".into()));
    assert_eq!(
        &**module.logical_documentation_blocks()[0].text,
        "invalid for this arm"
    );
}

#[test]
fn proven_shared_canonical_slots_overlap_each_actual_arm_only() {
    for (second, duplicate_count) in [("x", 2), ("y", 0)] {
        let source = format!(
            "## module\n\n## - x: shared\nf =\n## - x: first arm\nx if x > 0 => x,\n## - {second}: fallback arm\n{second} => {second}\nf 1"
        );
        let module = parse(lex(&source)).unwrap();
        let issues = module.documentation_issues();
        assert_eq!(
            issues
                .iter()
                .filter(|issue| issue.reason == IssueReason::DuplicateParameter)
                .count(),
            duplicate_count,
            "{issues:?}"
        );
        assert_eq!(
            issues.iter().any(|issue| matches!(
                issue.reason,
                IssueReason::AmbiguousParameter(_)
            )),
            second == "y",
            "{issues:?}"
        );
    }
    let module = parse(lex("f =\n## - x: header\nx ## beside\n=> x")).unwrap();
    let issues = module.documentation_issues();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].reason, IssueReason::DuplicateParameter);
}

#[test]
fn existing_layout_options_preserve_header_ownership_and_body_maps() {
    use fipe::format::{format_with, Options};
    for style in 0..4 {
        let source = fixture(style);
        for signature in ["preserve", "aligned", "aligned-arrow"] {
            for body in ["preserve", "compact", "expanded"] {
                for pipes in ["preserve", "inline", "aligned", "indented"] {
                    let mut options = Options::default();
                    options.set("signature", signature).unwrap();
                    options.set("body", body).unwrap();
                    options.set("pipes", pipes).unwrap();
                    options.set("width", "40").unwrap();
                    let output = format_with(&source, options).unwrap();
                    assert_eq!(format_with(&output, options).unwrap(), output);
                    let module = parse(lex(&output)).unwrap();
                    assert_eq!(
                        module
                            .logical_documentation_blocks()
                            .iter()
                            .filter(|block| block.parameter.is_some())
                            .map(|block| block.text.text.clone())
                            .collect::<Vec<_>>(),
                        BODIES
                    );
                }
            }
        }
    }
}

#[test]
fn session_header_payload_maps_use_accumulated_source_offsets() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let fipe::embed::Outcome::Done(first) = session.line("earlier = 1") else {
        panic!()
    };
    assert!(first.diagnostics.is_empty());
    let text = "f =\n## Résumé [`earlier`] 😀\nx => x";
    let fipe::embed::Outcome::Done(report) = session.line(text) else {
        panic!()
    };
    assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
    let module = report.module.as_ref().unwrap();
    let blocks = module.logical_documentation_blocks();
    let block = &blocks[0];
    let link = &parse_body(&block.text).links[0];
    let source = block.text.source_span(link.span).unwrap();
    assert!(source.start > report.offset);
    assert_eq!(&session.source()[source.start..source.end], "[`earlier`]");
    assert_eq!(
        report.resolved.as_ref().unwrap().documentation_links.len(),
        1
    );
}

#[test]
fn canonical_reserved_introducer_can_itself_be_quoted_losslessly() {
    let source =
        "## module\n\n## - x: first\n##   \\ \\ literal prefix  \nf = x => x";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let body = blocks
        .iter()
        .find(|block| block.parameter.is_some())
        .unwrap();
    assert_eq!(&**body.text, "first\n\\ literal prefix  ");
    for line in &body.text.lines {
        assert_eq!(
            &body.text[line.text.start..line.text.end],
            &source[line.source.start..line.source.end]
        );
    }
}

#[test]
fn many_documented_definitions_have_bounded_owner_enumeration() {
    let mut source = String::from("## module\n\n");
    for index in 0..5_000 {
        writeln!(source, "## - x: entry\nf{index} = x => x").unwrap();
    }
    let module = parse(lex(&source)).unwrap();
    assert_eq!(module.logical_documentation_blocks().len(), 5_001);
    assert!(module.documentation_issues().is_empty());
}

#[test]
fn module_metadata_looking_markdown_keeps_its_original_module_owner() {
    let source = "#!/usr/bin/env fipe\n# license\n\n## - x: module prose\n## | decorative module pipe\n##   \\ [`missing`]\n\nf = x => x";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].owner.is_none());
    assert!(blocks[0].parameter.is_none());
    assert_eq!(
        &**blocks[0].text,
        "- x: module prose\n| decorative module pipe\n  \\ [`missing`]"
    );
    assert_eq!(module.comments.len(), 2);
}

#[test]
fn canonical_heads_on_non_functions_report_unknown_parameters_without_code_errors(
) {
    let source = "## module\n\n## - x: retained\nf = 1";
    let module = parse(lex(source)).unwrap();
    assert!(module
        .documentation_issues()
        .iter()
        .any(|issue| matches!(issue.reason, IssueReason::UnknownParameter(_))));
    assert!(fipe::check::check(
        &module,
        &fipe::decl::Declarations::new(),
        &[],
        fipe::check::Options::default()
    )
    .is_ok());
}

#[test]
fn direct_signature_labels_and_actual_patterns_share_a_slot_without_name_guessing(
) {
    for documentation in [
        "## - api: canonical\nf: (api: I64) -> I64 = impl_arg => impl_arg",
        "f: (api: I64) -> I64 =\n## - impl_arg: named\nimpl_arg => impl_arg",
        "f: (api: I64) -> I64 =\n## unnamed\nimpl_arg => impl_arg",
        "f: (api: I64) -> I64 = impl_arg ## beside\n=> impl_arg",
    ] {
        let source =
            format!("## module\n\n{}", documentation.replace("f:", "pub f:"));
        let mut declarations = fipe::decl::Declarations::new();
        declarations.module("labels", &source).unwrap();
        let module = &declarations.get_module("labels").unwrap().module;
        assert!(
            module.documentation_issues().is_empty(),
            "{:?}",
            module.documentation_issues()
        );
        let blocks = module.logical_documentation_blocks();
        let parameter = blocks
            .iter()
            .find_map(|block| block.parameter.as_ref())
            .unwrap();
        assert_eq!(parameter.slot, Some(0));
        assert_eq!(parameter.label.as_deref(), Some("api"));
        assert!(parameter.pattern.is_some());
        let caller = parse(lex("use labels.f\nf 1")).unwrap();
        let unit = fipe::check::check(
            &caller,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
        let program = fipe::compile::compile(&unit);
        assert!(matches!(
            fipe::vm::Machine::new(Some(10_000)).run(&program),
            fipe::embed::Outcome::Done(Ok(fipe::value::Value::Int(1)))
        ));
        let script = parse(lex(documentation)).unwrap();
        assert!(fipe::check::check(
            &script,
            &fipe::decl::Declarations::new(),
            &[],
            fipe::check::Options::default()
        )
        .is_err());
    }
    let source = "## module\n\n## - api: canonical\nf: (api: I64) -> I64 =\n## - impl_arg: duplicate\nimpl_arg => impl_arg";
    let module = parse(lex(source)).unwrap();
    assert!(module
        .documentation_issues()
        .iter()
        .any(|issue| issue.reason == IssueReason::DuplicateParameter));
    let source = "## module\n\n## - x: public second\npub f: (y: I64) -> (x: I64) -> I64 =\n## - x: actual first\nx y => x + y";
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("crossed", source).unwrap();
    let module = &declarations.get_module("crossed").unwrap().module;
    assert!(module.documentation_issues().is_empty());
    let slots: Vec<_> = module
        .logical_documentation_blocks()
        .iter()
        .filter_map(|block| {
            block.parameter.as_ref().map(|parameter| parameter.slot)
        })
        .collect();
    assert_eq!(slots, [Some(1), Some(0)]);
}

#[test]
fn session_logical_view_includes_header_only_docs_without_changing_raw_api() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let fipe::embed::Outcome::Done(first) =
        session.line("f = x ## Header only.\n=> x")
    else {
        panic!()
    };
    assert!(first.diagnostics.is_empty());
    let fipe::embed::Outcome::Done(report) = session.query("f") else {
        panic!()
    };
    let fipe::ast::Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    assert_eq!(session.documentation(&report, id), None);
    let blocks = session.documentation_view(&report, id);
    assert_eq!(blocks.len(), 1);
    assert_eq!(&**blocks[0].text, "Header only.");
    assert_eq!(blocks[0].parameter.as_ref().unwrap().slot, Some(0));
}

#[test]
fn admitted_header_docs_validate_actual_attachments_and_canonical_public_labels(
) {
    for source in [
        "## module\n\n## - impl_arg: wrong public label\npub f: (api: I64) -> I64 = impl_arg => impl_arg",
        "pub f: (api: I64) -> I64 =\n## - api: wrong actual header name\nimpl_arg => impl_arg",
        "pub f: (api: I64) -> I64 =\n## | nonexistent slot\nimpl_arg => impl_arg",
    ] {
        let mut declarations = fipe::decl::Declarations::new();
        let errors = declarations.module("invalid", source).unwrap_err();
        assert!(errors.iter().any(|error| matches!(error.reason, fipe::decl::Reason::UnknownDocSpot { .. })), "{errors:?}");
    }
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("skipped", "pub f: (api: I64) -> (other: I64) -> I64 =\n## | only second\nx y => x + y").unwrap();
}

#[test]
fn grouped_names_are_transparent_and_constructor_patterns_do_not_invent_names()
{
    let source = "## module\n\n## - x: grouped\nf = (x) => x";
    let module = parse(lex(source)).unwrap();
    assert!(module.documentation_issues().is_empty());
    let blocks = module.logical_documentation_blocks();
    let parameter = blocks
        .iter()
        .find_map(|block| block.parameter.as_ref())
        .unwrap();
    assert_eq!(parameter.slot, Some(0));
    assert!(parameter.pattern.is_some());
    let source =
        "type Choice { C, D }\nf =\n## whole constructor-pattern slot\nC => 1";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameter = blocks
        .iter()
        .find_map(|block| block.parameter.as_ref())
        .unwrap();
    assert_eq!(parameter.slot, Some(0));
    assert!(parameter.pattern.is_some());
    assert!(parameter.name.is_none());
    let source = "f: (first: I64) -> (returned: I64) -> I64 =\n## | nonexistent outer slot\nx => (y => x + y)";
    let module = parse(lex(source)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameter = blocks
        .iter()
        .find_map(|block| block.parameter.as_ref())
        .unwrap();
    assert_eq!(parameter.slot, Some(1));
    assert!(parameter.pattern.is_none());
    assert!(parameter.label.is_none());
    assert!(module
        .documentation_issues()
        .iter()
        .any(|issue| issue.reason == IssueReason::MissingParameter(1)));
}
