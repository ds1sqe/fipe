use std::fmt::Write as _;

use fipe::{
    format::{format, format_with, Options},
    lex::lex,
    parse::parse,
};

const SOURCE: &str = "## Arithmetic.\n\n## Add four inputs.\n## -> Their sum.\n## - x: First [`blend`] input.\n## - y: Second input.\n##   \\ ```fipe test\n##   \\ false\n##   \\ ```\n## - z: Third input.\n## - w: Fourth input.\npub blend: I64 -> I64 -> I64 -> I64 -> I64 =\n           x      y      z      w => if x == 0 { y + z + w } else { x + y + z + w }\n";

#[test]
fn selected_defaults_share_columns_and_hoist_tests() {
    let formatted = format(SOURCE).unwrap();
    assert_eq!(format(&formatted).unwrap(), formatted);
    let module = parse(lex(&formatted)).unwrap();
    assert!(module.documentation_issues().is_empty());
    assert!(
        formatted.find("## false").unwrap()
            < formatted.find("pub blend:").unwrap()
    );
    assert!(formatted.contains("\n    if x == 0 {\n        y + z + w\n    } else {\n        x + y + z + w\n    }"));
    let types = formatted
        .lines()
        .find(|line| line.trim_start().starts_with("I64"))
        .unwrap();
    let args = formatted
        .lines()
        .find(|line| line.contains("w =>"))
        .unwrap();
    let type_columns: Vec<_> =
        types.match_indices("I64").map(|(at, _)| at).collect();
    for (slot, name) in ["x", "y", "z", "w"].iter().enumerate() {
        assert_eq!(args.find(name).unwrap(), type_columns[slot]);
    }
    let before = parse(lex(SOURCE)).unwrap();
    let examples = |module: &fipe::ast::Module| {
        module
            .logical_documentation_blocks()
            .iter()
            .flat_map(|block| {
                fipe::documentation::parse_body(&block.text)
                    .examples
                    .into_iter()
                    .map(|example| {
                        (
                            example.info.to_owned(),
                            example.code.to_owned(),
                            example.closed,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(examples(&before), examples(&module));
}

#[test]
fn annotation_accepts_one_continuation_but_not_blank_lines() {
    assert!(parse(lex("f:\n    I64 -> I64 = x => x\n")).is_ok());
    assert!(parse(lex("f:\n\n    I64 -> I64 = x => x\n")).is_err());
}

#[test]
fn shared_spacing_is_width_bound_and_a_fixed_point() {
    for width in [16, 32, 60, 80, 100, 120] {
        let options = Options {
            width,
            ..Options::default()
        };
        let formatted = format_with(SOURCE, options).unwrap();
        assert_eq!(
            format_with(&formatted, options).unwrap(),
            formatted,
            "width {width}: {formatted}"
        );
    }
}

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn default_wrapping_keeps_rich_markdown_and_source_maps() {
    let source = SOURCE.replace("Fourth input.", "Fourth input with a long description that must wrap around indivisible [`blend`] links and preserve every word in its original order.");
    for width in [60, 80, 100, 120] {
        for newline in ["\n", "\r\n"] {
            let input = source.replace('\n', newline);
            let options = Options {
                width,
                ..Options::default()
            };
            let output = format_with(&input, options).unwrap();
            assert_eq!(format_with(&output, options).unwrap(), output);
            let module = parse(lex(&output)).unwrap();
            for block in module.logical_documentation_blocks() {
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
            assert!(output.contains("[`blend`]"));
            if newline == "\r\n" {
                assert!(!output.replace("\r\n", "").contains('\n'));
            }
        }
    }
}

#[test]
fn explicit_styles_and_unequal_patterns_share_only_proven_columns() {
    let source = "## Module.\n\n## - first_value: A value.\n## - y: Another value.\nf: I64 -> I64 -> I64 = first_value y => first_value + y\n";
    for docs in [
        "entries",
        "staircase",
        "staircase-named",
        "beside",
        "preserve",
    ] {
        for signature in
            ["shared", "compact", "aligned", "aligned-arrow", "preserve"]
        {
            let mut options = Options::default();
            options.set("docs", docs).unwrap();
            options.set("signature", signature).unwrap();
            let output = format_with(source, options).unwrap();
            assert_eq!(
                format_with(&output, options).unwrap(),
                output,
                "{docs}/{signature}: {output}"
            );
            assert!(parse(lex(&output))
                .unwrap()
                .documentation_issues()
                .is_empty());
        }
    }
}

#[test]
fn literal_markdown_and_ordered_examples_survive_hoisting() {
    let source = "## Module.\n\n## Function.\n## ```fipe\n## 1\n## ```\n## - x: Keep hard break.  \n##   \\ | A | B |\n##   \\ |---|---|\n##   \\ ```fipe test\n##   \\ true\n##   \\ ```\n##   \\     code with  spaces\n## - y: Last.\nf: I64 -> I64 -> I64 = x y => x + y\n";
    let output = format(source).unwrap();
    assert_eq!(format(&output).unwrap(), output);
    assert!(output.contains("Keep hard break.  "));
    assert!(output.contains("code with  spaces"));
    let read = |text: &str| {
        let module = parse(lex(text)).unwrap();
        module
            .logical_documentation_blocks()
            .iter()
            .flat_map(|block| {
                fipe::documentation::parse_body(&block.text)
                    .examples
                    .into_iter()
                    .map(|example| {
                        (
                            example.info.to_owned(),
                            example.code.to_owned(),
                            example.closed,
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(read(source), read(&output));
}

#[test]
fn unrepresentable_widths_are_rejected_before_allocating_padding() {
    for width in [0, 4097, usize::MAX] {
        assert!(format_with(
            SOURCE,
            Options {
                width,
                ..Options::default()
            }
        )
        .is_err());
        assert!(Options::default().set("width", &width.to_string()).is_err());
    }
}

#[test]
fn named_unannotated_functions_still_get_default_documentation_placement() {
    let source = "## Module.\n\n## Add inputs.\n## - x: First.\n## - y: Second.\n##   \\ ```fipe test\n##   \\ true\n##   \\ ```\nf = x y => x + y\n";
    let output = format(source).unwrap();
    assert_eq!(format(&output).unwrap(), output);
    let name = output.find("f =").unwrap();
    assert!(output.find("## true").unwrap() < name);
    assert!(output.find("- x: First.").unwrap() > name);
    let module = parse(lex(&output)).unwrap();
    assert!(module.documentation_issues().is_empty());
}

#[test]
fn structural_and_literal_markdown_keeps_its_exact_logical_body() {
    let bodies = [
        "Heading\n=======",
        "Heading\n-------",
        "Before.\n___\nAfter.",
        "Before.\n_ _ _\nAfter.",
        "Before.\n***\nAfter.",
        "# Heading\n> Quoted.\n- Listed.\n| A | B |\n|---|---|",
        "<pre>\nalpha\nbeta\n</pre>",
        "<PRE class=\"literal\">\nalpha  beta\n gamma \n\n</PRE>",
        "  <Pre data-kind='literal'>\nalpha\nbeta\n  </Pre>",
        "Before.\n<div>\n<pre>\nalpha\nbeta\n</pre>\n</div>\nAfter.",
        "<!-- HTML context\nalpha\nbeta\n-->",
        "    alpha  beta\n    gamma",
        "Keep hard break.  \nNext.\nBreak here.\\\nLast.",
        "`alpha beta`",
    ];
    for body in bodies {
        let mut lines = body.split('\n');
        let mut source =
            format!("## Module.\n\n## - x: {}\n", lines.next().unwrap());
        for line in lines {
            writeln!(source, "##   \\ {line}").unwrap();
        }
        source.push_str("f: I64 -> I64 = x => x\n");
        for width in [16, 40, 100] {
            for newline in ["\n", "\r\n"] {
                let options = Options {
                    width,
                    ..Options::default()
                };
                let output =
                    format_with(&source.replace('\n', newline), options)
                        .unwrap();
                let module = parse(lex(&output)).unwrap();
                let blocks = module.logical_documentation_blocks();
                let parameter = blocks
                    .iter()
                    .find(|block| block.parameter.is_some())
                    .unwrap();
                assert_eq!(&*parameter.text, body, "width {width}: {output}");
                assert_eq!(format_with(&output, options).unwrap(), output);
                if newline == "\r\n" {
                    assert!(!output.replace("\r\n", "").contains('\n'));
                }
            }
        }
    }
}

#[test]
fn ordinary_prose_still_wraps_between_indivisible_inline_tokens() {
    let body = "This ordinary description wraps around `alpha beta` and [the guide](guide) while keeping the same words.";
    let source =
        format!("## Module.\n\n## - x: {body}\nf: I64 -> I64 = x => x\n");
    let options = Options {
        width: 40,
        ..Options::default()
    };
    let output = format_with(&source, options).unwrap();
    let module = parse(lex(&output)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameter = blocks
        .iter()
        .find(|block| block.parameter.is_some())
        .unwrap();
    assert!(parameter.text.contains('\n'), "{output}");
    assert_eq!(parameter.text.replace('\n', " "), body);
    assert!(parameter.text.contains("`alpha beta`"));
    assert!(parameter.text.contains("[the guide](guide)"));
    assert_eq!(format_with(&output, options).unwrap(), output);
}

#[test]
fn literal_fences_keep_exact_payloads_when_hoisted() {
    for (fence, info) in [("```", "text"), ("~~~", "fipe test")] {
        let source = format!(
            "## Module.\n\n## - x: Description.\n##   \\ {fence}{info}\n##   \\ alpha  beta\n##   \\ gamma\n##   \\ {fence}\nf: I64 -> I64 = x => x\n"
        );
        for width in [16, 40, 100] {
            for newline in ["\n", "\r\n"] {
                let options = Options {
                    width,
                    ..Options::default()
                };
                let output =
                    format_with(&source.replace('\n', newline), options)
                        .unwrap();
                let module = parse(lex(&output)).unwrap();
                let examples: Vec<_> = module
                    .logical_documentation_blocks()
                    .iter()
                    .flat_map(|block| {
                        fipe::documentation::parse_body(&block.text)
                            .examples
                            .into_iter()
                            .map(|example| {
                                (
                                    example.info.to_owned(),
                                    example.code.to_owned(),
                                    example.closed,
                                )
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
                assert_eq!(
                    examples,
                    [(
                        info.to_owned(),
                        "alpha  beta\ngamma\n".to_owned(),
                        true
                    )]
                );
                assert_eq!(format_with(&output, options).unwrap(), output);
            }
        }
    }
}

#[test]
fn ordinary_inline_markdown_keeps_safe_wrap_boundaries() {
    let default_body = "This description ordinary ordinary ordinary ordinary ordinary ordinary ordinary ordinary *emphasis on several words* and explanatory prose.";
    let bodies = [
        default_body,
        "Unicode 한글 prose contains *emphasis on several words* and _more emphasis_ with # ___ - + > ~ ! = 123 1. 2) tokens and a backslash\\ followed by prose.",
        "Ordinary prose wraps around `alpha beta` and [the guide](guide) with *emphasis* and explanatory words.",
    ];
    for body in bodies {
        for width in [1, 16, 40, 100] {
            for newline in ["\n", "\r\n"] {
                let source = format!(
                    "## Module.\n\n## - x: {body}\nf: I64 -> I64 = x => x\n"
                )
                .replace('\n', newline);
                let options = Options {
                    width,
                    ..Options::default()
                };
                let output = format_with(&source, options).unwrap();
                let module = parse(lex(&output)).unwrap();
                assert!(module.documentation_issues().is_empty());
                let blocks = module.logical_documentation_blocks();
                let parameter = blocks
                    .iter()
                    .find(|block| block.parameter.is_some())
                    .unwrap();
                assert_eq!(
                    parameter.text.replace('\n', " "),
                    body,
                    "width {width}: {output}"
                );
                for line in parameter.text.lines() {
                    assert!(!line.starts_with([
                        '#', '>', '-', '*', '+', '|', '~', '!', '<', '=', '_'
                    ]));
                    assert!(!line.chars().next().unwrap().is_ascii_digit());
                    assert!(!line.ends_with('\\'));
                }
                for line in &parameter.text.lines {
                    assert_eq!(
                        &parameter.text[line.text.start..line.text.end],
                        &output[line.source.start..line.source.end]
                    );
                }
                if width == 100 {
                    assert!(
                        parameter.text.contains('\n'),
                        "ordinary prose must still wrap: {output}"
                    );
                }
                assert_eq!(format_with(&output, options).unwrap(), output);
                if newline == "\r\n" {
                    assert!(!output.replace("\r\n", "").contains('\n'));
                }
            }
        }
    }
}
