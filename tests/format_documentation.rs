use std::fmt::Write as _;

use fipe::{
    documentation::{parse_body, ParameterStyle},
    format::{format, format_declarations_with, format_with, Options},
    lex::lex,
    parse::parse,
};

const STYLES: [(&str, ParameterStyle); 4] = [
    ("entries", ParameterStyle::Entries),
    ("staircase-named", ParameterStyle::StaircaseNamed),
    ("staircase", ParameterStyle::Staircase),
    ("beside", ParameterStyle::Beside),
];
const BODIES: [&str; 4] = [
    "First [`blend`] 😀  \n\n| Column | Meaning |\n|---|---|\n| x | First |\n- literal: list\n-> literal return",
    "Second.\n```fipe test\nfalse\n```\n    indented\n\\path  ",
    "",
    "  \n`inline` and [guide](https://example.invalid).\n\tcode",
];

fn input(style: ParameterStyle) -> String {
    let mut source = String::from(
        "## Arithmetic.\n\n## Add four inputs.\n## -> Their sum.\n",
    );
    if style == ParameterStyle::Entries {
        for (name, body) in ["x", "y", "z", "w"].iter().zip(BODIES) {
            let mut lines = body.split('\n');
            writeln!(source, "## - {name}: {}", lines.next().unwrap()).unwrap();
            for line in lines {
                writeln!(source, "##   \\ {line}").unwrap();
            }
        }
    }
    source.push_str("pub blend: I64 -> I64 -> I64 -> I64 -> I64 =\n");
    if matches!(
        style,
        ParameterStyle::Staircase | ParameterStyle::StaircaseNamed
    ) {
        for (slot, (name, body)) in
            ["x", "y", "z", "w"].iter().zip(BODIES).enumerate()
        {
            for (row, line) in body.split('\n').enumerate() {
                let guides = "| ".repeat(slot);
                if style == ParameterStyle::StaircaseNamed && row == 0 {
                    writeln!(source, "    ## {guides}- {name}: {line}")
                        .unwrap();
                } else {
                    writeln!(source, "    ## {guides}\\{line}").unwrap();
                }
            }
        }
    }
    if style == ParameterStyle::Beside {
        for (name, body) in ["x", "y", "z", "w"].iter().zip(BODIES) {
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

fn options(style: &str) -> Options {
    let mut options = Options::default();
    options.set("docs", style).unwrap();
    options
}

fn verify(source: &str, style: ParameterStyle) {
    let module = parse(lex(source))
        .unwrap_or_else(|errors| panic!("{source}\n{errors:?}"));
    assert_eq!(module.documentation_issues(), [], "{source}");
    assert_eq!(module.doc.as_deref(), Some("Arithmetic."));
    let blocks = module.logical_documentation_blocks();
    let parameters: Vec<_> = blocks
        .iter()
        .filter(|block| block.parameter.is_some())
        .collect();
    assert_eq!(parameters.len(), 4, "{source}");
    for (slot, (block, expected)) in parameters.iter().zip(BODIES).enumerate() {
        let parameter = block.parameter.as_ref().unwrap();
        assert_eq!(parameter.slot, Some(slot), "{source}");
        assert_eq!(parameter.style, style, "{source}");
        assert_eq!(&**block.text, expected, "{source}");
        for line in &block.text.lines {
            assert_eq!(
                &block.text[line.text.start..line.text.end],
                &source[line.source.start..line.source.end],
                "{source}"
            );
            for offset in line.text.start..=line.text.end {
                if block.text.is_char_boundary(offset) {
                    let mapped = block.text.source_offset(offset).unwrap();
                    assert_eq!(block.text.text_offset(mapped), Some(offset));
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
    let checked = fipe::check::check(
        &module,
        &declarations,
        &[],
        fipe::check::Options::default(),
    )
    .unwrap();
    let program = fipe::compile::compile(&checked);
    assert!(matches!(
        fipe::vm::Machine::new(Some(10_000)).run(&program),
        fipe::embed::Outcome::Done(Ok(fipe::value::Value::Int(10)))
    ));
}

#[test]
fn four_rich_presentations_swap_without_changing_owners_markdown_or_runtime() {
    for (_, original) in STYLES {
        for (name, target) in STYLES {
            for newline in ["\n", "\r\n"] {
                let source = input(original).replace('\n', newline);
                let output = format_with(&source, options(name))
                    .unwrap_or_else(|error| {
                        panic!("{original:?} -> {target:?}: {error}\n{source}")
                    });
                verify(&output, target);
                assert_eq!(
                    format_with(&output, options(name)).unwrap(),
                    output,
                    "{name}\n{output}"
                );
                if newline == "\r\n" {
                    assert!(output.replace("\r\n", "").find('\n').is_none());
                }
            }
        }
    }
}

#[test]
fn preserve_is_compatible_and_unknown_style_keeps_options_unchanged() {
    for (_, style) in STYLES {
        let source = input(style);
        assert_eq!(
            format_with(&source, options("preserve")).unwrap(),
            format(&source).unwrap()
        );
    }
    let mut options = options("beside");
    let before = options;
    assert!(options.set("docs", "unknown").is_err());
    assert_eq!(options, before);
}

#[test]
fn joined_pattern_row_preserves_actual_documentation_hard_breaks() {
    let source = "f = x \\\n    y ## A hard break.  \n    => x + y\n";
    let output = format(source).unwrap();
    let module = parse(lex(&output)).unwrap();
    assert_eq!(
        &*module.logical_documentation_blocks()[0].text,
        "A hard break.  "
    );
    assert_eq!(format(&output).unwrap(), output);
}

#[test]
fn documentation_backslash_does_not_join_the_next_comment_row() {
    let source = "## A literal backslash: \\\n## Next hard break.  \n";
    let output = format(source).unwrap();
    assert_eq!(output, source);
}

#[test]
fn partially_documented_beside_rows_use_real_joins_without_inventing_docs() {
    let source = "##\n\n## - y: Kept hard break.  \nf: I64 -> I64 -> I64 -> I64 = x y z => x + y + z\n";
    let output = format_with(source, options("beside")).unwrap();
    assert!(output.lines().any(|line| line == "    x \\"), "{output}");
    let module = parse(lex(&output)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameters: Vec<_> = blocks
        .iter()
        .filter(|block| block.parameter.is_some())
        .collect();
    assert_eq!(parameters.len(), 1, "{output}");
    assert_eq!(parameters[0].parameter.as_ref().unwrap().slot, Some(1));
    assert_eq!(&**parameters[0].text, "Kept hard break.  ");
    assert_eq!(format_with(&output, options("beside")).unwrap(), output);
}

#[test]
fn entries_before_first_public_definition_preserve_bom_shebang_and_doc_ownership(
) {
    for newline in ["\n", "\r\n"] {
        let source = "\u{feff}#!/usr/bin/env fipe\n# License.\n\npub f: I64 -> I64 =\n## Input [`f`].\nx => x\nf 3\n".replace('\n', newline);
        let output = format_with(&source, options("entries")).unwrap();
        assert!(
            output.starts_with("\u{feff}#!/usr/bin/env fipe"),
            "{output}"
        );
        let module = parse(lex(&output)).unwrap();
        assert_eq!(module.doc.as_deref(), Some(""));
        let blocks = module.logical_documentation_blocks();
        let parameter = blocks
            .iter()
            .find(|block| block.parameter.is_some())
            .unwrap();
        assert_eq!(&**parameter.text, "Input [`f`].");
        assert_eq!(
            parameter.parameter.as_ref().unwrap().style,
            ParameterStyle::Entries
        );
        assert_eq!(format_with(&output, options("entries")).unwrap(), output);
        for (name, target) in STYLES {
            let other = format_with(&output, options(name)).unwrap();
            let module = parse(lex(&other)).unwrap();
            assert_eq!(module.doc.as_deref(), Some(""));
            let blocks = module.logical_documentation_blocks();
            assert_eq!(
                blocks
                    .iter()
                    .find_map(|block| block.parameter.as_ref())
                    .unwrap()
                    .style,
                target
            );
        }
    }
}

#[test]
fn requested_docs_compose_with_existing_layouts_in_one_call() {
    let source = "## Module.\n\ntype C { short: I64, longer: String }\n## Function prose.\npub f: I64 -> I64 -> I64 =\n## - x: First.  \n## | - y: Second.\nx y => if x == 0 { y } else { x }\nresult = xs | a |: b |! c || d && e\n";
    for (docs, _) in STYLES {
        for signature in ["preserve", "aligned", "aligned-arrow"] {
            for body in ["preserve", "compact", "expanded"] {
                for pipes in ["preserve", "inline", "aligned", "indented"] {
                    let mut options = options(docs);
                    for (key, value) in [
                        ("signature", signature),
                        ("body", body),
                        ("pipes", pipes),
                        ("fields", "value-end"),
                    ] {
                        options.set(key, value).unwrap();
                    }
                    composition(source, options);
                }
            }
        }
        for fields in ["preserve", "name-end", "value-start", "value-end"] {
            let mut options = options(docs);
            options.set("fields", fields).unwrap();
            composition(source, options);
        }
        for width in ["1", "17"] {
            let mut options = options(docs);
            options.set("signature", "aligned-arrow").unwrap();
            options.set("width", width).unwrap();
            composition(source, options);
        }
    }
}

fn composition(source: &str, options: Options) {
    let output = format_with(source, options)
        .unwrap_or_else(|error| panic!("{options:?}: {error}\n{source}"));
    assert_eq!(
        format_with(&output, options).unwrap(),
        output,
        "{options:?}\n{output}"
    );
    let module = parse(lex(&output)).unwrap();
    assert_eq!(module.documentation_issues(), []);
    let blocks = module.logical_documentation_blocks();
    let parameters: Vec<_> = blocks
        .iter()
        .filter(|block| block.parameter.is_some())
        .collect();
    assert_eq!(parameters.len(), 2);
    assert_eq!(&**parameters[0].text, "First.  ");
    assert_eq!(&**parameters[1].text, "Second.");
    assert!(parameters.iter().all(|block| block
        .parameter
        .as_ref()
        .unwrap()
        .style
        == options.docs.unwrap()));
}

#[test]
fn labels_and_implementation_names_keep_actual_slots_and_admission() {
    let source = "## Module.\n\n## - public_second: Second.\n## - public_first: First.\npub f: (public_first: I64) -> (public_second: I64) -> I64 = impl_first impl_second => impl_first + impl_second\n";
    for (name, target) in STYLES {
        let output = format_with(source, options(name)).unwrap();
        let mut declarations = fipe::decl::Declarations::new();
        declarations.module("labels", &output).unwrap();
        let module = &declarations.get_module("labels").unwrap().module;
        assert_eq!(module.documentation_issues(), [], "{output}");
        let blocks = module.logical_documentation_blocks();
        let parameters: Vec<_> = blocks
            .iter()
            .filter(|block| block.parameter.is_some())
            .collect();
        assert_eq!(
            parameters
                .iter()
                .map(|block| block.parameter.as_ref().unwrap().slot)
                .collect::<Vec<_>>(),
            [Some(0), Some(1)]
        );
        assert_eq!(
            parameters
                .iter()
                .map(|block| block.text.text.as_str())
                .collect::<Vec<_>>(),
            ["First.", "Second."]
        );
        assert!(parameters.iter().all(|block| block
            .parameter
            .as_ref()
            .unwrap()
            .style
            == target));
        let caller = parse(lex("use labels.f\nf 1 2")).unwrap();
        let checked = fipe::check::check(
            &caller,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
        assert!(matches!(
            fipe::vm::Machine::new(Some(10_000))
                .run(&fipe::compile::compile(&checked)),
            fipe::embed::Outcome::Done(Ok(fipe::value::Value::Int(3)))
        ));
    }
}

#[test]
fn actual_input_count_group_defaults_guards_and_independent_arms_stay_structural(
) {
    for source in [
        "f: I64 -> I64 -> I64 =\n## Only the outer argument.\nx => (y => x + y)\n",
        "f =\n## - x: Defaulted.\n(x = 1) if x > 0 => x\n",
        "f =\n## - x: Grouped.\n(x) => x\n",
        "f =\n## - x: Guarded.\nx if accepts (y => y) => x\n",
    ] {
        for (name, target) in STYLES {
            let output = format_with(source, options(name)).unwrap();
            assert_eq!(format_with(&output, options(name)).unwrap(), output, "{output}");
            let module = parse(lex(&output)).unwrap();
            assert_eq!(module.documentation_issues(), [], "{output}");
            let blocks = module.logical_documentation_blocks();
            let parameters: Vec<_> = blocks.iter().filter_map(|block| block.parameter.as_ref()).collect();
            assert_eq!(parameters.len(), 1, "{output}");
            assert_eq!(parameters[0].slot, Some(0));
            assert_eq!(parameters[0].style, target);
        }
    }
    let source = "f =\n## - x: First arm.\nx if x > 0 => x,\n## - y: Fallback arm.\ny => y\n";
    for (name, target) in STYLES.into_iter().skip(1) {
        let output = format_with(source, options(name)).unwrap();
        let module = parse(lex(&output)).unwrap();
        assert_eq!(module.documentation_issues(), [], "{output}");
        let blocks = module.logical_documentation_blocks();
        let parameters: Vec<_> = blocks
            .iter()
            .filter_map(|block| block.parameter.as_ref())
            .collect();
        assert_eq!(parameters.len(), 2);
        assert_ne!(parameters[0].arm, parameters[1].arm);
        assert!(parameters.iter().all(|parameter| parameter.style == target));
        assert_eq!(format_with(&output, options(name)).unwrap(), output);
    }
}

#[test]
fn unsafe_identity_conversions_preserve_complete_owner_and_once_only_examples()
{
    for source in [
        "## Module.\n\n## - missing: Unknown.\n## - x: Valid.\nf = x => x\n",
        "## Module.\n\n## - x: Canonical.\nf =\n## - x: Duplicate.\nx => x\n",
        "## Module.\n\n## - x: Shared.\n##   \\ ```fipe test\n##   \\ true\n##   \\ ```\nf = x => x, x => x\n",
        "## Module.\n\n## - x: Ambiguous.\nf = x => x, y => y\n",
    ] {
        let expected = format(source).unwrap();
        for (name, _) in STYLES {
            assert_eq!(format_with(source, options(name)).unwrap(), expected, "{name}\n{source}");
        }
    }
    let source = "f =\n## Whole tuple.\n(x, y) => x\n";
    for name in ["entries", "staircase-named"] {
        assert_eq!(
            format_with(source, options(name)).unwrap(),
            format(source).unwrap()
        );
    }
    for name in ["staircase", "beside"] {
        let output = format_with(source, options(name)).unwrap();
        assert_eq!(format_with(&output, options(name)).unwrap(), output);
        let module = parse(lex(&output)).unwrap();
        assert_eq!(module.documentation_issues(), []);
        assert_eq!(
            &*module.logical_documentation_blocks()[0].text,
            "Whole tuple."
        );
    }
}

#[test]
fn moving_parameter_docs_keeps_definition_scope_and_module_literals() {
    let source = "## - x: Module prose, not a parameter.\n\nx = 42\n## - x: [`x`] [`f`]\nf = x => x\n";
    for (name, _) in STYLES {
        let output = format_with(source, options(name)).unwrap();
        let module = parse(lex(&output)).unwrap();
        assert_eq!(
            module.doc.as_deref(),
            Some("- x: Module prose, not a parameter.")
        );
        let resolved = fipe::resolve::resolve(
            &module,
            &fipe::decl::Declarations::new(),
            &[],
        )
        .unwrap();
        assert_eq!(resolved.documentation_links.len(), 2);
        let start = output.find("x = 42").unwrap();
        assert_eq!(
            resolved.documentation_links[0].target,
            Some(fipe::resolve::Target::Local {
                site: fipe::token::Span {
                    start,
                    end: start + 1
                }
            })
        );
        assert!(resolved.documentation_links[1].target.is_some());
    }
}

#[test]
fn definition_prose_return_examples_and_ordinary_comments_are_preserved() {
    let source = "## Module.\n\n# Ordinary comment.\n## Intro.\n## ```text\n## - literal: not a parameter\n## ```\n## - x: First.\n## After x.\n## -> Result.\n## - y: Second.\n## Final prose.\nf = x y => x + y\n";
    for (name, _) in STYLES {
        let output = format_with(source, options(name)).unwrap();
        assert!(output.contains("# Ordinary comment."), "{output}");
        let module = parse(lex(&output)).unwrap();
        let blocks = module.logical_documentation_blocks();
        let prose: Vec<_> = blocks
            .iter()
            .filter(|block| block.owner.is_some() && block.parameter.is_none())
            .map(|block| block.text.text.as_str())
            .collect();
        assert_eq!(prose.join("\n"), "Intro.\n```text\n- literal: not a parameter\n```\nAfter x.\n-> Result.\nFinal prose.");
        assert_eq!(
            blocks
                .iter()
                .map(|block| parse_body(&block.text).examples.len())
                .sum::<usize>(),
            1
        );
        assert_eq!(format_with(&output, options(name)).unwrap(), output);
    }
    let source = "f =\n## Argument.\nx # Header comment.\n=> x\n";
    for (name, _) in STYLES {
        assert_eq!(
            format_with(source, options(name)).unwrap(),
            format(source).unwrap()
        );
    }
}

#[test]
fn constructors_and_anonymous_headers_keep_their_actual_attachment_sites() {
    let source = "type Box { value: I64 }\nimpl Box {\n## - x: Input.\nx => Box { value: x }\n}\n";
    let beside = format_with(source, options("beside")).unwrap();
    let module = parse(lex(&beside)).unwrap();
    let blocks = module.logical_documentation_blocks();
    let parameter = blocks
        .iter()
        .find(|block| block.parameter.is_some())
        .unwrap();
    assert_eq!(
        parameter.parameter.as_ref().unwrap().style,
        ParameterStyle::Beside
    );
    assert_eq!(&**parameter.text, "Input.");
    let entries = format_with(&beside, options("entries")).unwrap();
    let module = parse(lex(&entries)).unwrap();
    assert_eq!(module.documentation_issues(), []);
    assert_eq!(
        module
            .logical_documentation_blocks()
            .iter()
            .find_map(|block| block.parameter.as_ref())
            .unwrap()
            .style,
        ParameterStyle::Entries
    );
    for name in ["staircase", "staircase-named"] {
        assert_eq!(
            format_with(&beside, options(name)).unwrap(),
            format(&beside).unwrap()
        );
    }
    let anonymous = "1 | ## Input.\nx => x\n";
    assert_eq!(
        format_with(anonymous, options("entries")).unwrap(),
        format(anonymous).unwrap()
    );
    for (name, _) in STYLES.into_iter().skip(1) {
        let output = format_with(anonymous, options(name)).unwrap();
        assert_eq!(format_with(&output, options(name)).unwrap(), output);
        assert_eq!(
            &*parse(lex(&output)).unwrap().logical_documentation_blocks()[0]
                .text,
            "Input."
        );
    }
}

#[test]
fn explicit_declaration_context_preserves_admission_without_guessing_script_role(
) {
    let unlabelled =
        "pub f: I64 -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n";
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("plain", unlabelled).unwrap();
    let script = format_with(unlabelled, options("entries")).unwrap();
    assert_eq!(
        parse(lex(&script))
            .unwrap()
            .logical_documentation_blocks()
            .iter()
            .find_map(|block| block.parameter.as_ref())
            .unwrap()
            .style,
        ParameterStyle::Entries
    );
    let output =
        format_declarations_with(unlabelled, options("entries")).unwrap();
    assert_eq!(output, format(unlabelled).unwrap());
    fipe::decl::Declarations::new()
        .module("plain", &output)
        .unwrap();
    for source in [
        "pub f: (api: I64) -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n",
        "pub f: (api: I64 = 1) -> I64 =\n## - impl_arg: Defaulted.\n(impl_arg = 1) => impl_arg\n",
        "pub f: (y: I64) -> (x: I64) -> I64 =\n## - x: First.\n## - y: Second.\nx y => x + y\n",
    ] {
        fipe::decl::Declarations::new().module("declared", source).unwrap();
        for (name, target) in STYLES {
            let output = format_declarations_with(source, options(name)).unwrap();
            fipe::decl::Declarations::new().module("declared", &output).unwrap();
            assert_eq!(format_declarations_with(&output, options(name)).unwrap(), output);
            let module = parse(lex(&output)).unwrap();
            assert!(module.logical_documentation_blocks().iter().filter_map(|block| block.parameter.as_ref()).all(|parameter| parameter.style == target));
        }
    }
}

#[test]
fn declaration_context_does_not_repair_unknown_canonical_spots_by_moving_them()
{
    for source in [
        "## Module.\n\n## - impl_arg: No public label.\npub f: I64 -> I64 = impl_arg => impl_arg\n",
        "## Module.\n\n## - impl_arg: Wrong public label.\npub f: (api: I64) -> I64 = impl_arg => impl_arg\n",
        "pub f: (api: I64) -> I64 =\n## - api: Wrong actual header name.\nimpl_arg => impl_arg\n",
    ] {
        let errors = fipe::decl::Declarations::new().module("invalid", source).unwrap_err();
        assert!(errors.iter().any(|error| matches!(error.reason, fipe::decl::Reason::UnknownDocSpot { .. })));
        for (name, _) in STYLES {
            let output = format_declarations_with(source, options(name)).unwrap();
            assert_eq!(output, format(source).unwrap());
            let errors = fipe::decl::Declarations::new().module("invalid", &output).unwrap_err();
            assert!(errors.iter().any(|error| matches!(error.reason, fipe::decl::Reason::UnknownDocSpot { .. })));
        }
    }
    let source = "## Module.\n\n## - api: Default value.\npub f: (api: I64 = 1) -> I64\n";
    for (name, _) in STYLES {
        let output = format_declarations_with(source, options(name)).unwrap();
        fipe::decl::Declarations::new()
            .module("defaulted", &output)
            .unwrap();
        assert_eq!(output, format(source).unwrap());
    }
}

#[test]
fn repeated_style_cycles_preserve_external_blanks_and_never_add_rows() {
    for initial in [
        "##\n\n## - x: Input.  \nf = x => x\n",
        "## Module.\n\n## Description.\n## - x: Input.  \n## -> Result.\n\nf = x => x\n",
    ] {
        for newline in ["\n", "\r\n"] {
            for header in ["staircase", "staircase-named", "beside"] {
                let mut source = initial.replace('\n', newline);
                let mut previous = None;
                for _ in 0..3 {
                    source = format_with(&source, options(header)).unwrap();
                    source = format_with(&source, options("entries")).unwrap();
                    if let Some(previous) = &previous {
                        assert_eq!(&source, previous, "{header}: {newline:?}");
                    }
                    previous = Some(source.clone());
                    let module = parse(lex(&source)).unwrap();
                    let blocks = module.logical_documentation_blocks();
                    let parameter = blocks.iter().find(|block| block.parameter.is_some()).unwrap();
                    assert_eq!(&**parameter.text, "Input.  ");
                    if initial.contains("Description.") {
                        assert!(source.contains("## Description.") && source.contains("## -> Result."));
                        assert!(source[..source.find("f =").unwrap()].ends_with(&format!("{newline}{newline}")));
                    } else {
                        assert_eq!(module.doc.as_deref(), Some(""));
                    }
                }
            }
        }
    }
}
