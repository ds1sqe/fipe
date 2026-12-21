//! Entry boundaries, continuation and input chunking.

use super::*;

fn test_flush<H>(repl: &mut Repl<H>) -> Vec<Out> {
    let outs = repl.flush();
    drain(repl, outs)
}

#[test]
fn a_partial_line_waits_for_its_end_or_a_flush() {
    let mut repl = Repl::new();
    assert_eq!(test_feed(&mut repl, b"nope"), []);
    assert_eq!(
        written(test_flush(&mut repl)),
        "1:1: error[RES003] resolve.unknown-name: unknown name\nnope\n^^^^\n"
    );
    assert_eq!(test_flush(&mut repl), []);
}

#[test]
fn a_vertical_pipeline_is_one_entry() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":host\n");
    host(&mut repl, outs);
    let text = written(test_feed(&mut repl,
        b"ls -l /var/log\n    | filter (e => e.size > 1)\n    | map .name\n:t\n",
    ));
    // The line runs and asks the host, which the REPL does not wire yet;
    // its run Faults, so the line is withdrawn.
    assert_eq!(
        text,
        "fault at 1:7: error[RUN008] run.host: host: no host for commands.read\nls -l /var/log\n      \
         ^^^^^^^^\nerror[REP007] repl.no-accepted-line: no accepted line\nfipe> "
    );
    let text = written(test_feed(&mut repl,
        b"names = _ => ls -l /var/log\n    | filter (e => e.size > 1)\n    | map .name\n:t\n",
    ));
    assert!(text.starts_with("names: a -> Vec<String>\n"), "{text}");
}

#[test]
fn an_entry_is_held_until_a_blank_line_or_a_command() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"y = (1 +\n")), "....> ");
    assert_eq!(written(test_feed(&mut repl, b"2\n")), "....> ");
    assert_eq!(written(test_feed(&mut repl, b")\n")), "....> ");
    assert_eq!(
        written(test_feed(&mut repl, b":t\n")),
        "y: Integer\nexact 3\nknown at compile\nfipe> "
    );
    // A command's own bracket is closed first; then it runs at once.
    assert_eq!(written(test_feed(&mut repl, b":t (1 +\n")), "....> ");
    assert_eq!(
        written(test_feed(&mut repl, b"  2)\n")),
        "(1 + 2): Integer\nexact 3\nknown at compile\nfipe> "
    );
    assert_eq!(
        written(test_feed(&mut repl, b"type K: Integer &\n")),
        "....> "
    );
    assert_eq!(written(test_feed(&mut repl, b"  Natural\n")), "....> ");
    assert_eq!(written(test_feed(&mut repl, b"\n")), "fipe> ");
    assert!(written(test_feed(&mut repl, b":t K\n")).starts_with("K: "));
}

#[test]
fn a_command_after_any_leading_blank_ends_the_entry() {
    let alone = written(test_feed(&mut Repl::new(), b":t 42\n"));
    let after_entry = written(test_feed(&mut Repl::new(), b"x = 1\n:t 42\n"));
    assert!(after_entry.contains("42: Integer"), "{after_entry}");
    for lead in [" ", "\t", "\u{a0}", "\u{3000}", " \t\u{a0}\u{3000}"] {
        let input = format!("x = 1\n{lead}:t 42\n");
        let text = written(test_feed(&mut Repl::new(), input.as_bytes()));
        assert_eq!(text, after_entry, "{lead:?}");
        let input = format!("{lead}:t 42\n");
        let text = written(test_feed(&mut Repl::new(), input.as_bytes()));
        assert_eq!(text, alone, "{lead:?}");
    }
}

#[test]
fn a_line_with_a_leading_blank_and_no_command_continues_the_entry() {
    for lead in [" ", "\t", "\u{a0}", "\u{3000}"] {
        let input = format!("z = 1\n{lead}+ 2\n:t\n");
        let text = written(test_feed(&mut Repl::new(), input.as_bytes()));
        assert!(
            text.ends_with("z: Integer\nexact 3\nknown at compile\nfipe> "),
            "{lead:?}: {text}"
        );
        // The second line is part of the entry, so a fault names line 2.
        let input = format!("z = 1\n{lead}x\n\n");
        let text = written(test_feed(&mut Repl::new(), input.as_bytes()));
        assert!(text.contains("2:2: error[RES003]"), "{lead:?}: {text}");
    }
}

#[test]
fn a_leading_operator_continues_a_line_given_with_it() {
    let text = written(test_feed(&mut Repl::new(), b"z = 1\n  + 2\n:t\n"));
    assert_eq!(text, "z: Integer\nexact 3\nknown at compile\nfipe> ");
}

#[test]
fn a_blank_line_inside_a_bracket_stays_in_the_entry() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"w = (1\n")), "....> ");
    assert_eq!(written(test_feed(&mut repl, b"\n")), "....> ");
    let text = written(test_feed(&mut repl, b"]\n\n"));
    assert!(
        text.starts_with("3:1: error[SYN002] syntax.expected: expected "),
        "{text}"
    );
    assert!(text.contains("\n]\n^\n"), "{text}");
    assert!(text.ends_with("fipe> "), "{text}");
    // End of input submits an entry whatever it has open.
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"w = (1\n")), "....> ");
    let text = written(test_flush(&mut repl));
    assert!(text.contains("expected )"), "{text}");
}

#[test]
fn closing_tokens_survive_a_lexical_error() {
    for (line, diagnostic) in [
        (
            "\"\\q\")",
            "2:1: error[LEX002] lex.bad-escape: invalid escape\n\"\\q\")\n^^^^\n",
        ),
        (
            "\"\\xFF\")",
            "2:1: error[LEX003] lex.invalid-utf8: string is not valid UTF-8\n\"\\xFF\")\n^^^^^^\n",
        ),
        (
            "1) \x1b",
            "2:4: error[LEX004] lex.stray: unexpected character '\\u{1b}'\n1) \\u{1b}\n   ^^^^^^\n",
        ),
    ] {
        for (first, end) in [("(", "\n"), (":t (", "")] {
            let mut repl = Repl::new();
            assert_eq!(
                written(test_feed(&mut repl, format!("{first}\n").as_bytes())),
                "....> "
            );
            let input = format!("{line}\n{end}");
            assert_eq!(
                written(test_feed(&mut repl, input.as_bytes())),
                format!("{diagnostic}fipe> ")
            );
            assert_eq!(written(test_feed(&mut repl, b"42\n\n")), "42\nfipe> ");
            let outs = repl.feed(b":q\n");
            exit_gate(&mut repl, &outs);
        }
    }
}

#[test]
fn a_line_with_an_error_can_leave_a_bracket_open() {
    for (first, line) in [
        ("(", "\"\\q\") + ("),
        ("([", "\"\\q\"]) + ("),
        ("(", "\"\\q\" + \")\" # )"),
    ] {
        let mut repl = Repl::new();
        let input = format!(":t {first}\n{line}\n\n");
        assert_eq!(written(test_feed(&mut repl, input.as_bytes())), "....> ");
        assert_eq!(
            written(test_feed(&mut repl, b"1)\n42\n\n")),
            format!("2:1: error[LEX002] lex.bad-escape: invalid escape\n{line}\n^^^^\n42\nfipe> ")
        );
    }
}

#[test]
fn a_first_line_with_a_lexical_error_still_finishes() {
    for input in ["(\"\\q\"\n\n", ":t (\"\\q\"\n"] {
        assert_eq!(
            written(test_feed(&mut Repl::new(), input.as_bytes())),
            "1:2: error[LEX002] lex.bad-escape: invalid escape\n(\"\\q\"\n ^^^^\nfipe> "
        );
    }
}

#[test]
fn an_extra_closing_bracket_leaves_the_next_command_separate() {
    for close in [')', ']', '}'] {
        let mut repl = Repl::new();
        let input = format!("{close}\n:t 42\n");
        assert_eq!(
            written(test_feed(&mut repl, input.as_bytes())),
            format!(
                "1:1: error[SYN002] syntax.expected: expected an expression\n{close}\n^\n\
                 42: Integer\nexact 42\nknown at compile\nfipe> "
            )
        );
        let outs = repl.feed(b":q\n");
        exit_gate(&mut repl, &outs);
    }
}

#[test]
fn a_closer_before_an_opener_leaves_the_command_separate() {
    for (close, open, expected) in [
        (")", "(", ")"),
        ("))", "((", ")"),
        ("))", "(", ")"),
        ("]", "[", "an expression"),
        ("}", "{", "}"),
    ] {
        let mut repl = Repl::new();
        let input = format!("{close}\n{open}\n");
        assert_eq!(written(test_feed(&mut repl, input.as_bytes())), "....> ");
        let column = open.len() + 1;
        let space = " ".repeat(open.len());
        assert_eq!(
            written(test_feed(&mut repl, b":t 42\n")),
            format!(
                "1:1: error[SYN002] syntax.expected: expected an expression\n{close}\n^\n\
                 2:{column}: error[SYN002] syntax.expected: expected {expected}\n{open}\n{space}^\n\
                 42: Integer\nexact 42\nknown at compile\nfipe> "
            )
        );
        let outs = repl.feed(b":q\n");
        exit_gate(&mut repl, &outs);
    }
}

#[test]
fn a_blank_line_after_a_closer_and_an_opener_keeps_its_position() {
    for (close, open, expected) in [
        (")", "(", ")"),
        ("))", "(", ")"),
        ("]", "[", "an expression"),
        ("}", "{", "}"),
    ] {
        let mut repl = Repl::new();
        let input = format!("{close}\n{open}\n\n42\n\n");
        assert_eq!(
            written(test_feed(&mut repl, input.as_bytes())),
            format!(
                "1:1: error[SYN002] syntax.expected: expected an expression\n{close}\n^\n\
                 3:1: error[SYN002] syntax.expected: expected {expected}\n\n^\n42\nfipe> "
            )
        );
    }
}

#[test]
fn a_later_closer_still_allows_a_command() {
    for (open, second) in [
        ("(", ""),
        (
            "((",
            "3:3: error[SYN002] syntax.expected: expected )\n1)\n  ^\n",
        ),
    ] {
        let mut repl = Repl::new();
        let input = format!(")\n{open}\n1)\n:t 42\n");
        assert_eq!(
            written(test_feed(&mut repl, input.as_bytes())),
            format!(
                "1:1: error[SYN002] syntax.expected: expected an expression\n)\n^\n\
                 {second}42: Integer\nexact 42\nknown at compile\nfipe> "
            )
        );
    }
}

#[test]
fn a_lexical_error_can_only_close_earlier_open_brackets() {
    for (first, line, next) in
        [("(", "\"\\q\"))", "("), (")", "\"\\q\")", "((")]
    {
        let mut repl = Repl::new();
        let input = format!("{first}\n{line}\n{next}\n\n");
        assert_eq!(written(test_feed(&mut repl, input.as_bytes())), "....> ");
        assert_eq!(
            written(test_feed(&mut repl, b"1)\n:t 42\n")),
            format!("2:1: error[LEX002] lex.bad-escape: invalid escape\n{line}\n^^^^\n\
                     42: Integer\nexact 42\nknown at compile\nfipe> ")
        );
    }
}

#[test]
fn a_split_character_before_a_close_and_a_final_line_without_lf() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b":t (\n")), "....> ");
    assert_eq!(repl.feed(b"1 \xc2"), []);
    assert_eq!(repl.feed(b"\x85)"), []);
    assert_eq!(
        written(test_feed(&mut repl, b"\n42")),
        "2:3: error[LEX004] lex.stray: unexpected character '\\u{85}'\n1 \\u{85})\n  ^^^^^^\n"
    );
    assert_eq!(written(test_flush(&mut repl)), "42\n");
    assert_eq!(test_flush(&mut repl), []);
}

#[test]
fn type_arguments_do_not_continue() {
    let text = written(test_feed(&mut Repl::new(), b"r = read<I64>\n:t\n"));
    assert!(text.starts_with("r: "), "{text}");
}

#[test]
fn end_of_input_at_a_prompt_ends_its_line() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, &[])), "fipe> ");
    assert_eq!(written(test_flush(&mut repl)), "\n");
}

#[test]
fn a_pipeline_typed_line_by_line_is_one_entry() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":host\n");
    host(&mut repl, outs);
    // Inside a function, so the line stands although the REPL wires no
    // host for `ls`.
    for line in [
        "f = _ => ls -l /var/log\n",
        "    | filter (e => e.size > 1_000_000)\n",
        "    | sort -by .size -desc\n",
        "    | take 10\n",
        "    | map .name\n",
    ] {
        assert_eq!(
            written(test_feed(&mut repl, line.as_bytes())),
            "....> ",
            "{line}"
        );
    }
    let text = written(test_feed(&mut repl, b":t\n"));
    assert!(text.starts_with("f: a -> Vec<String>\n"), "{text}");
    assert_eq!(
        test_feed(&mut repl, b"x = 1\n"),
        [Out::Write(b"....> ".to_vec())]
    );
    let text = written(test_feed(&mut repl, b":r ls\n"));
    assert_eq!(text.matches("ls: value").count(), 1, "{text}");
}

#[test]
fn entries_are_independent_of_read_boundaries() {
    let input = "x = 1\n+ \"a\"\n:t x\n";
    let whole = unprompted(test_feed(&mut Repl::new(), input.as_bytes()));
    let mut repl = Repl::new();
    let mut lines = String::new();
    for line in input.split_inclusive('\n') {
        lines += &unprompted(test_feed(&mut repl, line.as_bytes()));
    }
    assert_eq!(whole, lines);
    assert!(
        whole.starts_with(
            "1:5: error[TYP013] type.no-common-meaning: no meaning reads all literal forms: Whole, Text\n"
        ),
        "{whole}"
    );
    assert!(whole.ends_with("unknown name\nx\n^\n"), "{whole}");
}

#[test]
fn a_complete_query_finishes_before_a_later_leading_operator() {
    let text = written(test_feed(&mut Repl::new(), b":t 1\n  + 2\n\n"));
    assert!(text.starts_with("1: Integer\n"), "{text}");
    assert!(text.contains("expected an expression"), "{text}");
}

#[test]
fn a_command_or_a_blank_line_ends_the_entry_a_comment_does_not() {
    for (input, at) in [
        (
            "x = 1\n:t\n+ 2\n\n",
            "1:1: error[SYN002] syntax.expected: expected ",
        ),
        (
            "x = 1\n\n\n+ 2\n\n",
            "1:1: error[SYN002] syntax.expected: expected ",
        ),
        // A comment line is the entry's text, blank to the grammar.
        (
            "x = 1\n# note\n+ 2\n\n",
            "3:1: error[SYN002] syntax.expected: expected ",
        ),
    ] {
        let text = written(test_feed(&mut Repl::new(), input.as_bytes()));
        assert!(text.contains(at), "{input:?}: {text}");
        assert!(text.contains("\n+ 2\n^"), "{input:?}: {text}");
    }
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":load k\n");
    let id = file_request(&outs, "k.fipe");
    written(test_file(&mut repl, &id, "k.fipe", Some("pub k = 1\n")).unwrap());
    let text = written(test_feed(&mut repl, b"+ 2\n\n"));
    assert!(
        text.starts_with("1:1: error[SYN002] syntax.expected: expected "),
        "{text}"
    );
}

#[test]
fn a_leading_assign_continues_the_line_before() {
    // `  = 2` joins `x = 1` rather than standing alone, where it would
    // be rejected at 1:3.
    let text = written(test_feed(&mut Repl::new(), b"x = 1\n  = 2\n:t x\n"));
    assert!(!text.starts_with("1:"), "{text}");
    assert!(text.ends_with("fipe> "), "{text}");
    // A signature and its `= value` line are one entry: either the pair
    // is accepted, or it is rejected at its second line, never the
    // signature alone.
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"f: I64 -> I64\n")), "....> ");
    let text = written(test_feed(&mut repl, b"  = x => x + 1\n:t f\n"));
    assert!(!text.contains("declaration form"), "{text}");
    assert!(
        text.starts_with("2:3: ") || text.starts_with("f: I64 -> I64\n"),
        "{text}"
    );
    // An empty line submits it alone.
    let text = written(test_feed(&mut Repl::new(), b"pub f: I64\n\n"));
    assert!(text.contains("declaration form"), "{text}");
}

#[test]
fn a_where_line_continues_an_accepted_type_item() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"type P { x: I64 }\nwhere 0 <= self.x\n:ast\n:t P 1\n",
    ));
    assert_eq!(
        text,
        "Type P\n  Field x\n    Type I64\n  Where\n    Binary <=\n      Int 0\n      Name self.x\n\
         P 1: P\nnames P\nparts x: 1\nknown at compile\nfipe> "
    );
}

#[test]
fn quotes_continue_across_physical_input_lines() {
    let mut repl = Repl::new();
    assert_eq!(
        written(test_feed(&mut repl, b"banner = 'first\n")),
        "....> "
    );
    assert_eq!(written(test_feed(&mut repl, b"\n# text\n:q\n")), "....> ");
    let text = written(test_feed(&mut repl, b"last'\n:ast\n"));
    assert!(
        text.contains("Str \"first\\n\\n# text\\n:q\\nlast\""),
        "{text}"
    );
    assert_eq!(
        written(test_feed(&mut repl, b"msg = \"the file \\\n")),
        "....> "
    );
    let text = written(test_feed(&mut repl, b"   was not found\"\n:ast\n"));
    assert!(text.contains("Str \"the file was not found\""), "{text}");
    let text =
        written(test_feed(&mut repl, b"x = \"unterminated\n\ny = 2\n:t y\n"));
    assert!(text.contains("unterminated quote"), "{text}");
    assert!(text.contains("y: Integer"), "{text}");
}

#[test]
fn documented_heads_continue() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"## Doubles.\nf: I64 -> I64\n  = x => x * 2\n:t f\n",
    ));
    assert!(text.contains("Doubles.\nf: I64 -> I64"), "{text}");
    for source in [
        "## Positive.\ntype Pos: I64\nwhere self > 0\n:ast\n",
        "## Positive.\ntype Pos: I64 where\nself > 0\n:ast\n",
    ] {
        let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
        assert!(text.contains("Binary >"), "{text}");
        assert!(
            !text.contains("expected") && !text.contains("group an"),
            "{text}"
        );
    }
}

#[test]
fn bad_raw_quote_keeps_its_closing_line() {
    for bad in ['\u{200b}', '\r'] {
        let source = format!("x = 'a{bad}c\nb'\n\ny = 2\n:t y\n");
        let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
        assert!(
            text.contains("unexpected character")
                && text.contains("y: Integer"),
            "{text}"
        );
    }
}

#[test]
fn inline_doc_does_not_hold_next_line() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"x = 1 ## note\n\ny = 2\n:t y\n",
    ));
    assert!(
        text.contains("expected the end") && text.contains("y: Integer"),
        "{text}"
    );
    let text = written(test_feed(
        &mut Repl::new(),
        b"x = [## d\n\ny = 1\n]\n:ast\n",
    ));
    assert!(text.contains("Doc \"d\""), "{text}");
}

#[test]
fn raw_quote_scans_new_lines_only() {
    let mut repl = Repl::new();
    // The first line checks the declarations once, outside this measurement.
    test_feed(&mut repl, b"warm = 1\n\n");
    let start = std::time::Instant::now();
    test_feed(&mut repl, b"x = '\n");
    for _ in 0..2_000 {
        test_feed(&mut repl, b"0123456789012345678901234567890123456789\n");
    }
    let text = written(test_feed(&mut repl, b"'\n:t x\n"));
    assert!(text.contains("x: String"), "{text}");
    assert!(start.elapsed() < std::time::Duration::from_secs(2));
}

#[test]
fn trailing_join_continues() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"f = a b => a\ng = f 1 \\\n  2\n:t g\n",
    ));
    assert!(text.contains("g: Integer"), "{text}");
}

#[test]
fn the_lines_before_a_blank_line_are_one_unit() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"x = 1\ny = x\n")), "....> ");
    let text = written(test_feed(&mut repl, b"\n:ast\n:t y\n"));
    assert!(text.contains("Bind\n  Name x\n"), "{text}");
    assert!(text.contains("Bind\n  Name y\n"), "{text}");
    assert!(text.contains("y: Integer"), "{text}");
    let mut repl = Repl::new();
    test_feed(&mut repl, b"x = 1\n");
    assert_eq!(written(test_flush(&mut repl)), "\n");
    assert!(written(test_feed(&mut repl, b":t x\n")).contains("x: Integer"));
}

#[test]
fn one_unit_checks_mutual_claims() {
    let source = b"type A: From<B> {}\ntype B: From<A> {}\nimpl A: From<B> { from: B -> Self = b => Self {} }\nimpl B: From<A> { from: A -> Self = a => Self {} }\n\na = A {}\nb = a | to<B>\n:t b\n";
    assert_eq!(
        written(test_feed(&mut Repl::new(), source)),
        "b: B\nknown at compile\nfipe> "
    );
}

#[test]
fn leading_division_continues() {
    let text = written(test_feed(&mut Repl::new(), b"8\n/ 2\n:t\n"));
    assert!(text.contains("8 / 2: Integer"), "{text}");
}

#[test]
fn queries_are_independent_of_read_boundaries() {
    for source in [":t 1\n+ 2\n", ":r 1\n+ 2\n"] {
        let together = written(test_feed(&mut Repl::new(), source.as_bytes()));
        let mut repl = Repl::new();
        let mut separate = String::new();
        for line in source.split_inclusive('\n') {
            separate.push_str(&written(test_feed(&mut repl, line.as_bytes())));
        }
        assert_eq!(
            together.replace("fipe> ", ""),
            separate.replace("fipe> ", "")
        );
    }
}

#[test]
fn opaque_head_waits_for_where() {
    let mut repl = Repl::new();
    assert_eq!(written(test_feed(&mut repl, b"type Shape\n")), "....> ");
    let text = written(test_feed(
        &mut repl,
        b"where self.area: F64\nx: Shape -> F64 = s => s.area\n:t x\n",
    ));
    assert_eq!(text, "x: Shape -> F64\nknown at compile\nfipe> ");
}

#[test]
fn signature_does_not_swallow_next_binding() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"sig: Integer -> Integer\n\ny = 1\n:t y\nz =\n5\n:t z\n",
    ));
    assert!(
        text.contains("y: Integer") && text.contains("z: Integer"),
        "{text}"
    );
}

#[test]
fn holding_type_continues_with_where() {
    let text = written(test_feed(&mut Repl::new(), b"type I8b: Integer & Bits<8>\nwhere -128 <= self, self <= 127\nx: I8b = 1\n:t x\n"));
    assert!(!text.contains("does not fit"), "{text}");
    assert!(text.contains("x: I8b"), "{text}");
}
