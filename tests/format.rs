//! Shared syntax formatting preserves the original token content.
use fipe::format as existing;

fn kinds(text: &str) -> Vec<fipe::token::Kind> {
    let lexed = fipe::lex::lex(text);
    assert!(lexed.errors.is_empty(), "{text:?}: {:?}", lexed.errors);
    lexed.tokens.into_iter().map(|token| token.kind).collect()
}

#[test]
fn ordinary_lf_and_crlf_sources_keep_their_tokens() {
    for source in [
        "x  =  1\ns = re'one\ntwo'\n",
        "x  =  1\r\ns = re'one\r\ntwo'\r\n",
    ] {
        fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        let formatted = existing::format(source).unwrap();
        assert_eq!(kinds(source), kinds(&formatted));
        assert_eq!(existing::format(&formatted).unwrap(), formatted);
    }
}

#[test]
fn mixed_newline_raw_quote_preserves_original_literal_content() {
    let source = "x = 1\r\ns = re'one\ntwo'\r\n";
    fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    assert!(
        existing::format(source).is_err(),
        "content-changing normalization must be refused"
    );
}

#[test]
fn syntax_only_formatting_preserves_touching_docs_and_comment_alignment() {
    for source in [
        "unknown  =   missing\n",
        "## doc  \nx  =  1  # comment  \n",
        "x = f(1)\ny = x.name\n",
    ] {
        let formatted = existing::format(source).unwrap();
        assert_eq!(kinds(source), kinds(&formatted));
        assert_eq!(existing::format(&formatted).unwrap(), formatted);
    }
    assert_eq!(
        existing::format("x = 1  # note  \n").unwrap(),
        "x = 1  # note\n"
    );
    assert!(existing::format("x = = 1\n").is_err());
}

fn styled(source: &str, choices: &[(&str, &str)]) -> String {
    let mut options = existing::Options::default();
    for key in ["docs", "signature", "fields", "body", "pipes"] {
        options.set(key, "preserve").unwrap();
    }
    for (key, value) in choices {
        options.set(key, value).unwrap();
    }
    let output = existing::format_with(source, options)
        .unwrap_or_else(|error| panic!("{error}: {source}"));
    assert_eq!(
        existing::format_with(&output, options).unwrap(),
        output,
        "second pass: {source}"
    );
    output
}

#[test]
fn optional_signature_columns_follow_actual_parameters() {
    let source = "pub add: I64 -> I64 -> U64 = x y => x + y\n";
    assert_eq!(
        styled(source, &[("signature", "aligned")]),
        "pub add: I64 -> I64 -> U64 =\n         x      y => x + y\n"
    );
    assert_eq!(
        styled(source, &[("signature", "aligned-arrow")]),
        "pub add: I64 -> I64 -> U64 =\n         x      y         => x + y\n"
    );
    let arrow = styled(source, &[("signature", "aligned-arrow")]);
    assert_eq!(
        arrow.lines().nth(1).unwrap().find("=>").unwrap() + 1,
        arrow.lines().next().unwrap().find('=').unwrap()
    );
    let curried = "f: I64 -> I64 -> I64 = x => (y => x + y)\n";
    assert_eq!(
        styled(curried, &[("signature", "aligned")]),
        "f: I64 -> I64 -> I64 =\n   x => (y => x + y)\n"
    );
}

#[test]
fn optional_fields_align_declarations_and_instances() {
    let source = "type Config { name: String, retry_count: I64 }\nconfig = Config { name: \"x\", retry_count: 3 }\n";
    assert_eq!(styled(source, &[("fields", "value-start")]), "type Config {\n    name:        String,\n    retry_count: I64\n}\nconfig = Config {\n    name:        \"x\",\n    retry_count: 3\n}\n");
    assert_eq!(styled(source, &[("fields", "name-end")]), "type Config {\n           name: String,\n    retry_count: I64\n}\nconfig = Config {\n           name: \"x\",\n    retry_count: 3\n}\n");
    assert_eq!(styled(source, &[("fields", "value-end")]), "type Config {\n    name:        String,\n    retry_count:    I64\n}\nconfig = Config {\n    name:        \"x\",\n    retry_count:   3\n}\n");
}

#[test]
fn optional_body_shapes_preserve_braces_and_scope() {
    let source = "absolute = x => if x < 0 { 0 - x } else { x }\n";
    let expanded = "absolute = x =>\n    if x < 0 {\n        0 - x\n    } else {\n        x\n    }\n";
    assert_eq!(styled(source, &[("body", "expanded")]), expanded);
    assert_eq!(styled(expanded, &[("body", "compact")]), source);
    let local = "f = x => {\n    y = x + 1\n    y\n}\n";
    assert_eq!(styled(local, &[("body", "compact")]), local);
}

#[test]
fn optional_pipe_shapes_align_under_the_actual_input() {
    let source = "result = xs | map f | fold 0 add\n";
    let aligned = "result = xs\n         | map f\n         | fold 0 add\n";
    let indented =
        "result = xs\n             | map f\n             | fold 0 add\n";
    assert_eq!(styled(source, &[("pipes", "aligned")]), aligned);
    assert_eq!(styled(source, &[("pipes", "indented")]), indented);
    assert_eq!(styled(aligned, &[("pipes", "inline")]), source);
}

#[test]
fn optional_layouts_preserve_comments_literals_and_protected_forms() {
    for source in [
        "type Config {\n    ## Name.  \n    name: String,\n\n    # separate\n    count: Integer\n}\n",
        "f: I64 -> I64 = (long_name = 1) => long_name\n",
        "type Pair { pub first: (Integer -> Integer), other: Integer }\n",
        "x = Config { name, count: 3 }\n",
        "f = x => {\n    # leave this text\n    s = 'one\ntwo'\n    x\n}\n",
    ] {
        styled(source, &[("signature", "aligned"), ("fields", "value-end"), ("body", "expanded"), ("pipes", "indented")]);
    }
}

#[test]
fn all_layout_options_compose_and_reach_a_fixed_point() {
    let source = "type Config { name: String, count: I64 }\npub make: String -> I64 -> Config = name count => {\nvalues = [count] | map (x => x + 1) | take 1\nConfig { name: name, count: count }\n}\n";
    for signature in ["preserve", "aligned", "aligned-arrow"] {
        for fields in ["preserve", "value-start", "name-end", "value-end"] {
            for body in ["preserve", "compact", "expanded"] {
                for pipes in ["preserve", "inline", "aligned", "indented"] {
                    styled(
                        source,
                        &[
                            ("signature", signature),
                            ("fields", fields),
                            ("body", body),
                            ("pipes", pipes),
                        ],
                    );
                }
            }
        }
    }
}

#[test]
fn optional_pipe_layouts_cover_every_pipe_operator() {
    let source = "f = xs => (xs | a |: b |! c || d && e)\n";
    for style in ["inline", "aligned", "indented"] {
        styled(source, &[("pipes", style), ("body", "expanded")]);
    }
}

#[test]
fn grouped_function_types_and_public_fields_participate_in_alignment() {
    let fields =
        "type Pair { pub first: (Integer -> Integer), other: Integer }\n";
    assert_eq!(styled(fields, &[("fields", "value-start")]), "type Pair {\n    pub first: (Integer -> Integer),\n    other:     Integer\n}\n");
    let signature = "apply: (I64 -> I64) -> I64 -> I64 = f x => f x\n";
    let output = styled(signature, &[("signature", "aligned")]);
    let heads = output.lines().nth(1).unwrap();
    assert_eq!(heads.find('f'), signature.find('('));
    assert_eq!(
        heads.find('x').unwrap(),
        signature.find(") -> I64").unwrap() + 5
    );
}

#[test]
fn optional_layouts_preserve_the_real_examples_and_prelude() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let examples = std::fs::read_dir(root.join("Documentation/examples"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "fipe")
        })
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            (path, text)
        });
    for (path, source) in examples.chain(core::iter::once((
        "prelude".into(),
        fipe::decl::prelude_source().into(),
    ))) {
        for (body, pipes) in [("expanded", "indented"), ("compact", "inline")] {
            let mut options = existing::Options::default();
            for (key, value) in [
                ("signature", "aligned-arrow"),
                ("fields", "value-end"),
                ("body", body),
                ("pipes", pipes),
            ] {
                options.set(key, value).unwrap();
            }
            let output = existing::format_with(&source, options)
                .unwrap_or_else(|error| {
                    panic!("{} ({body}/{pipes}): {error}", path.display())
                });
            assert_eq!(
                existing::format_with(&output, options).unwrap(),
                output,
                "{} ({body}/{pipes})",
                path.display()
            );
        }
    }
}

#[test]
fn method_signatures_use_the_same_explicit_parameter_alignment() {
    let source = "type Box { value: I64 }\nimpl Box {\n    pub add: I64 -> Self -> I64 = x self => x + self.value\n}\n";
    assert_eq!(styled(source, &[("signature", "aligned")]), "type Box { value: I64 }\nimpl Box {\n    pub add: I64 -> Self -> I64 =\n             x      self => x + self.value\n}\n");
}

#[test]
fn narrow_widths_preserve_safe_header_and_pipe_layouts() {
    let signature = "f: I64 -> I64 = x => x\n";
    assert_eq!(
        styled(signature, &[("signature", "aligned"), ("width", "1")]),
        styled(signature, &[])
    );
    let pipes = "out = xs\n    | map f\n    | fold 0 add\n";
    assert_eq!(
        styled(pipes, &[("pipes", "inline"), ("width", "1")]),
        styled(pipes, &[])
    );
    assert_eq!(
        styled(
            "type C { a: I64, longer: String }\n",
            &[("fields", "value-end"), ("width", "1")]
        ),
        "type C {\n    a: I64,\n    longer: String\n}\n"
    );
}

#[test]
fn explicit_layouts_keep_crlf_and_reject_invalid_options() {
    let output =
        styled("f: I64 -> I64 = x => x\r\n", &[("signature", "aligned")]);
    assert_eq!(output, "f: I64 -> I64 =\r\n   x => x\r\n");
    let mut options = existing::Options::default();
    for (key, value) in [
        ("width", "0"),
        ("width", "-1"),
        ("width", "NaN"),
        ("body", "wide"),
        ("unknown", "value"),
    ] {
        let before = options;
        assert!(options.set(key, value).is_err());
        assert_eq!(options, before);
    }
    assert!(existing::format_with(
        "x = 1",
        existing::Options {
            width: 0,
            ..options
        }
    )
    .is_err());
}

#[test]
fn shebang_stays_first_while_module_docs_ignore_leading_comments() {
    let source = "#!/path/to/fipe-runner\n# License.\n\n## Module.\n\n## Definition.\nf: I64 -> I64 = x => x\n";
    for choices in
        [vec![], vec![("signature", "aligned"), ("body", "expanded")]]
    {
        let output = styled(source, &choices);
        assert!(output.starts_with("#!/path/to/fipe-runner\n"));
        let module = fipe::parse::parse(fipe::lex::lex(&output)).unwrap();
        assert_eq!(module.doc.as_deref(), Some("Module."));
        assert_eq!(
            module.documentation_at(output.find("f:").unwrap()),
            Some("Definition.")
        );
    }
}

#[test]
fn field_alignment_preserves_physical_blank_groups() {
    let source = "type C {\n    a: I64,\n  \n    much_longer: String\n}\nc = C {\n    a: 1,\n  \n    much_longer: \"x\"\n}\n";
    let expected = source.replace("\n  \n", "\n\n");
    for newline in ["\n", "\r\n"] {
        let source = source.replace('\n', newline);
        for style in ["value-start", "name-end", "value-end"] {
            let output = styled(&source, &[("fields", style)]);
            assert_eq!(output, expected.replace('\n', newline), "{style}");
            assert_eq!(kinds(&source), kinds(&output));
            fipe::parse::parse(fipe::lex::lex(&output)).unwrap();
        }
    }
}
