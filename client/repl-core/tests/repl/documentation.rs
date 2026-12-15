//! Signatures and documentation in interactive input, help, types and trees.

use super::*;

#[test]
fn member_schemes_and_type_parameter_defaults_are_visible() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"scale = v k => v * k\n:t scale\n",
    ));
    assert_eq!(
        text,
        "scale: Mul<b> a => a -> b -> a\nknown at compile\nfipe> "
    );
    let text = written(test_feed(
        &mut Repl::new(),
        b"type Op<R = Self, O = Self> where self.op: R -> O\n:ast\n",
    ));
    assert_eq!(text.matches("Default").count(), 2, "{text}");
    let text = written(test_feed(&mut Repl::new(), b"type V: Mul<F64> { x: F64 }\nimpl V: Mul<F64> { mul = k self => Self (self.x * k) }\nv = V 1.0\n:t v * 2.0\n"));
    assert!(
        text.contains("V does not have a ready claim for Literal"),
        "{text}"
    );
    let text = written(test_feed(&mut Repl::new(), b"n = 1\n:t n.nope\n"));
    assert!(
        text.contains("no such field or member on Integer"),
        "{text}"
    );
    let text = written(test_feed(
        &mut Repl::new(),
        b"c = True\n:t if c { 2 } else { \"a\" }\n",
    ));
    assert!(
        text.contains("no meaning reads all literal forms: Whole, Text"),
        "{text}"
    );
}

#[test]
fn docs_are_displayed_above_types_and_under_tree_owners() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"## A value\n")), "....> ");
    assert_eq!(
        written(test_feed(&mut repl, b"\nx = 1\n:t x\n")),
        "A value\nx: Integer\nexact 1\nknown at compile\nfipe> "
    );
    let text = written(test_feed(
        &mut repl,
        b"## A record\ntype P {\n## A field\nx: I64,\n}\n:ast\n",
    ));
    assert!(
        text.contains(
            "Type P\n  Doc \"A record\"\n  Field x\n    Doc \"A field\""
        ),
        "{text}"
    );
    let mut outs = test_feed(&mut repl, b":host\n:t ls\n");
    let mut text = String::new();
    for (index, (path, source)) in HOST.iter().enumerate() {
        let id = file_request(&outs, path);
        outs = test_file(&mut repl, &id, path, Some(source)).unwrap();
        if index + 1 == HOST.len() {
            text = written(outs.clone());
        } else {
            file_request(&outs, HOST[index + 1].0);
        }
    }
    assert!(text.contains("List directory entries.\n- path:"), "{text}");
    assert!(text.contains("- depth: how far down to look"), "{text}");
    assert!(
        text.find("List directory entries.").unwrap()
            < text.find("ls:").unwrap()
    );
}

#[test]
fn interactive_docs_belong_to_the_definition_in_the_tree() {
    let text =
        written(test_feed(&mut Repl::new(), b"## A value\nx = 1\n\n:ast\n"));
    assert!(text.contains("A value"), "{text}");
    assert!(!text.contains("Module doc"), "{text}");
}

#[test]
fn parameter_header_documentation_survives_interactive_help_and_ast() {
    let mut repl = Repl::new();
    let text = written(test_feed(
        &mut repl,
        b"f =\n    x ## First.\n      ## More.\n    => x\n\n:help f\n",
    ));
    assert!(text.contains("- x: First.\nMore."), "{text}");
    assert!(!text.contains("doc has no owner"), "{text}");
    let text = written(test_feed(&mut repl, b"g = x ## Body.\n=> x\n\n:ast\n"));
    assert!(text.contains("ParameterDoc Slot(0) \"Body.\""), "{text}");
}

#[test]
fn ended_value_documentation_preserves_independent_definitions() {
    for newline in ["\n", "\r\n"] {
        for value in ["1", "known", "identity 1"] {
            let source = format!(
                "known = 1\n\nidentity = x => x\n\nx = {value} ## note\n\ny = 2\n:t y\n"
            ).replace('\n', newline);
            let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
            assert!(
                text.contains("expected the end")
                    && text.contains("y: Integer"),
                "{source:?}: {text}"
            );
            assert!(!text.contains("unknown name"), "{source:?}: {text}");
        }
    }
}

#[test]
fn explicit_documented_headers_complete_before_the_next_definition() {
    for newline in ["\n", "\r\n"] {
        for header in [
            "f =\n## - x: Value.\nx => x",
            "f = 1 | ## - x: Value.\nx => x",
            "f = (x => x) | ## - g: Function.\ng ## Applied.\n=> g 1",
        ] {
            let source = format!("{header}\n\ny = 2\n:t y\n:t f\n")
                .replace('\n', newline);
            let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
            assert!(
                text.contains("y: Integer") && text.contains("f:"),
                "{source:?}: {text}"
            );
            assert!(
                !text.contains("expected") && !text.contains("unknown name"),
                "{source:?}: {text}"
            );
        }
    }
}

#[test]
fn ended_wrapped_value_docs_preserve_the_next_definition() {
    for newline in ["\n", "\r\n"] {
        for value in [
            "1 | f",
            "1 | f 1",
            "1 | 1",
            "1 | (f)",
            "1 | f | f",
            "(1 | f)",
            "f (1 | f)",
            "[1]",
            "{ x = 1\nx }",
            "1 + 2",
        ] {
            for prefix in ["", "x = "] {
                let source = format!(
                    "f = x => x\n\n{prefix}{value} ## note\n\ny = 2\n:t y\n"
                )
                .replace('\n', newline);
                let text =
                    written(test_feed(&mut Repl::new(), source.as_bytes()));
                assert!(
                    text.contains("expected the end")
                        && text.contains("y: Integer"),
                    "{source:?}: {text}"
                );
                assert!(!text.contains("unknown name"), "{source:?}: {text}");
            }
        }
    }
}

#[test]
fn leading_documented_headers_evaluate_and_preserve_later_definitions() {
    for newline in ["\n", "\r\n"] {
        for (header, call, result) in [
            ("f =\n## Value.\nx => x", "f 3", "3"),
            ("f = 1 | ## Value.\nx => x", "f", "1"),
            ("f = 1 | (x => x) | ## Value.\nx ## Beside.\n=> x", "f", "1"),
        ] {
            let source = format!("{header}\n\ny = 2\n:t y\n{call}\n\n")
                .replace('\n', newline);
            let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
            assert!(text.contains("y: Integer"), "{source:?}: {text}");
            assert!(
                text.lines().any(|line| line == result),
                "{source:?}: {text}"
            );
            assert!(
                !text.contains("expected") && !text.contains("unknown name"),
                "{source:?}: {text}"
            );
        }
    }
}

#[test]
fn formatter_documentation_outputs_keep_real_feed_help_and_following_input() {
    let source = "sentinel = 0\n## - x: Value.\nf = x => x\n";
    for style in ["entries", "staircase-named", "staircase", "beside"] {
        let mut options = format::Options::default();
        options.set("docs", style).unwrap();
        let formatted = format::format_with(source, options).unwrap();
        for newline in ["\n", "\r\n"] {
            let input =
                format!("{formatted}\nnext = 2\n:t next\nf 3\n\n:help f\n")
                    .replace('\n', newline);
            let text =
                unprompted(test_feed(&mut Repl::new(), input.as_bytes()));
            assert!(
                text.contains("next: Integer") && text.contains("Value."),
                "{style}: {input:?}: {text}"
            );
            assert!(text.lines().any(|line| line == "3"), "{style}: {text}");
            assert!(
                !text.contains("expected") && !text.contains("unknown name"),
                "{style}: {text}"
            );
            if matches!(style, "staircase" | "staircase-named") {
                let mut repl = Repl::new();
                let mut separate = String::new();
                for row in input.split_inclusive('\n') {
                    separate.push_str(&unprompted(test_feed(
                        &mut repl,
                        row.as_bytes(),
                    )));
                }
                assert_eq!(separate, text, "{style}: {input:?}");
            }
        }
    }
}
