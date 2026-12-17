use super::*;

#[test]
fn settings_keep_their_entries_and_earlier_messages() {
    for (key, value, expected) in [
        ("extra", "preserve", &cli::FORMAT_SETTING),
        ("body", "wide", &cli::FORMAT_BODY),
        ("docs", "", &cli::FORMAT_DOCS),
        ("fields", "expanded", &cli::FORMAT_FIELDS),
        ("pipes", "shared", &cli::FORMAT_PIPES),
        ("signature", "beside", &cli::FORMAT_SIGNATURE),
        ("width", "0", &cli::FORMAT_WIDTH),
        ("width", "4097", &cli::FORMAT_WIDTH),
        ("width", "3.2", &cli::FORMAT_WIDTH),
    ] {
        let mut options = Options::default();
        let (entry, reason) = options.set_with_entry(key, value).unwrap_err();
        assert_eq!(entry, expected);
        assert_eq!(options.set(key, value), Err(reason));
        assert_eq!(options, Options::default());
    }
    for width in [1, 4096] {
        let mut options = Options::default();
        options.set_with_entry("width", &width.to_string()).unwrap();
        assert_eq!(options.width, width);
        assert_eq!(
            format_with_diagnostics("x", options, false).unwrap(),
            "x\n"
        );
    }
}

#[test]
fn width_comes_before_source_errors() {
    for width in [0, 4097] {
        let options = Options {
            width,
            ..Options::default()
        };
        for declarations in [false, true] {
            let errors = format_with_diagnostics("x: =", options, declarations)
                .unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].0, &cli::FORMAT_WIDTH);
            assert_eq!(errors[0].1, None);
        }
        assert_eq!(format_with("x: =", options), Err(options::WIDTH.1));
    }
}

#[test]
fn original_parser_order_and_positions_survive_layout_choices() {
    for text in [
        "\u{feff}#!/usr/bin/env -S fipe run\r\n# Snow 雪\r\n\"left",
        "## café 🌱\r\n    x: =\r\n\ty: =\r\n",
        "\"\\k\"\n\"\\q\"\n",
        "x = 1 == 2 == 3\ny = z = 4\n",
    ] {
        let original = parse(lex(text)).unwrap_err();
        for declarations in [false, true] {
            for style in ["staircase-named", "preserve", "entries"] {
                let mut options = Options::default();
                options.set("docs", style).unwrap();
                let errors =
                    format_with_diagnostics(text, options, declarations)
                        .unwrap_err();
                assert_eq!(errors.len(), original.len());
                for ((entry, span, message), error) in
                    errors.iter().zip(&original)
                {
                    assert_eq!(*entry, error.reason.entry());
                    assert_eq!(*span, Some(error.span));
                    assert_eq!(*message, error.reason.to_string());
                }
            }
        }
    }
    assert_eq!(format("x: ="), Err("the file has syntax errors"));
    assert_eq!(
        format("## Heading\nx: ="),
        Err("the selected documentation layout cannot preserve this syntax")
    );
}

#[test]
fn changed_tokens_and_reading_are_layout_decisions_without_a_source_span() {
    let text = "x = 1\r\ns = re'one\ntwo'\r\n";
    parse(lex(text)).unwrap();
    for (docs, expected, earlier) in [
        (
            "preserve",
            &cli::FORMAT_MEANING,
            "formatting would change what the file reads as",
        ),
        (
            "entries",
            &cli::FORMAT_TOKENS,
            "formatting would change original token content",
        ),
    ] {
        let mut options = Options::default();
        options.set("docs", docs).unwrap();
        assert_eq!(format_with(text, options), Err(earlier));
        assert_eq!(format_declarations_with(text, options), Err(earlier));
        for declarations in [false, true] {
            let errors = format_with_diagnostics(text, options, declarations)
                .unwrap_err();
            assert_eq!(errors.len(), 1);
            assert_eq!(errors[0].0, expected);
            assert_eq!(errors[0].1, None);
        }
    }
}

#[test]
fn tools_keep_the_selected_role_for_parameter_names() {
    let text =
        "pub f: I64 -> I64 =\n## - impl_arg: Input.\nimpl_arg => impl_arg\n";
    let mut options = Options::default();
    options.set("docs", "entries").unwrap();
    let script = format_with(text, options).unwrap();
    let declaration = format_declarations_with(text, options).unwrap();
    assert_ne!(script, declaration);
    assert_eq!(format_with_diagnostics(text, options, false), Ok(script));
    assert_eq!(
        format_with_diagnostics(text, options, true),
        Ok(declaration)
    );
}
