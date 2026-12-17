//! Resolution, type errors, hints and rendered source spans.

use super::*;

#[test]
fn a_local_resolves_to_its_site() {
    let text = written(test_feed(&mut Repl::new(), b"x = 1\n:r x\n"));
    assert_eq!(text, "1:1 x: binding at line 1\nfipe> ");
}

#[test]
fn a_diagnostic_underlines_its_span() {
    let text = written(test_feed(&mut Repl::new(), b"nope 1\n\n"));
    assert_eq!(text, "1:1: error[RES003] resolve.unknown-name: unknown name\nnope 1\n^^^^\nfipe> ");
}

#[test]
fn a_duplicate_in_one_entry_names_its_first_site() {
    let text = written(test_feed(&mut Repl::new(), b"type B { C,\n  C }\n\n"));
    assert_eq!(
        text,
        "2:3: error[RES009] resolve.duplicate: already defined: first defined at 1:10\n  C }\n  ^\nfipe> "
    );
}

#[test]
fn an_ambiguity_names_its_class() {
    let text = written(test_feed(&mut Repl::new(), b"[] == []\n\n"));
    let line = text.lines().next().unwrap();
    assert_eq!(
        line,
        "1:4: error[TYP043] type.ambiguous: ambiguous: `Eq` on an unknown type"
    );
}

#[test]
fn a_syntax_error_names_what_it_expected_in_words() {
    let text = written(test_feed(&mut Repl::new(), b"q = (1 ]\n\n"));
    assert!(
        text.starts_with("1:8: error[SYN002] syntax.expected: expected )\n"),
        "{text}"
    );
    assert!(!text.contains("Symbol"), "{text}");
}

#[test]
fn a_mismatch_prints_types_by_display() {
    let text = written(test_feed(&mut Repl::new(), b"n = 1\n\nn + \"a\"\n\n"));
    assert_eq!(
        text,
        "1:5: error[TYP004] type.mismatch: expected Integer, found String\nn + \"a\"\n    ^^^\nfipe> "
    );
}

#[test]
fn a_diagnostic_past_column_65535_underlines_without_a_panic() {
    let line = format!("{}nope\n\n", " ".repeat(70_000));
    let text = written(test_feed(&mut Repl::new(), line.as_bytes()));
    let rows: Vec<&str> = text.lines().collect();
    assert_eq!(
        rows[0],
        "1:70001: error[RES003] resolve.unknown-name: unknown name"
    );
    assert_eq!(rows[2], format!("{}^^^^", " ".repeat(70_000)));
}

#[test]
fn a_lowercase_numeric_type_earns_its_hint() {
    let text = written(test_feed(&mut Repl::new(), b"x: i64 = 1\n\n"));
    assert_eq!(
        text,
        "1:4: error[RES023] resolve.numeric-name: numeric types are uppercase: write `I64`\n\
         x: i64 = 1\n   ^^^\nfipe> "
    );
}

#[test]
fn unknown_impl_has_one_accurate_error() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"impl Unknown { f = self => self }\n\n",
    ));
    assert!(
        text.contains("unknown type") && !text.contains("another module"),
        "{text}"
    );
}

#[test]
fn container_types_warnings_and_conversion_hint_are_visible() {
    let text = written(test_feed(&mut Repl::new(), b"xs = [1, 2, 3]\n:t xs ++ [4, 5]\ng = x (y = 0) => x\n\ng (1, 2)\n\ntotal: Vec<Integer> -> Integer = xs => xs | sum\n\ntotal -xs xs\n\n"));
    assert!(text.contains("[Integer; 5]"), "{text}");
    assert!(
        text.contains("warning[WRN001] warning.ambiguous-call: written as one tuple argument"),
        "{text}"
    );
    assert!(text.contains("to<Vec<Integer>>"), "{text}");
}

#[test]
fn outcome_errors_explain_the_family_and_exit() {
    let text = written(test_feed(
        &mut Repl::new(),
        b"s: String = Just 1\n\nm: Maybe<Integer> = [!1]\n\nf = [:1]\n\n",
    ));
    assert!(
        text.contains("Maybe<Integer> cannot enter a text place; use || or |:"),
        "{text}"
    );
    assert!(text.contains("Nothing has no payload"), "{text}");
    assert!(text.contains("no outcome family is known here"), "{text}");
}

#[test]
fn source_controls_are_visible_and_carets_follow_rendered_columns() {
    let text = written(test_feed(&mut Repl::new(), b"\tmissing\n\n"));
    assert!(text.contains("\\tmissing\n  ^^^^^^^"), "{text}");
    let text = written(test_feed(&mut Repl::new(), b":t 'a\x1bb'\n"));
    assert!(!text.contains('\x1b'), "{text}");
    assert!(text.contains("\\u{1b}"), "{text}");
}

#[test]
fn source_separators_change_caret_padding_and_width_only_on_display() {
    let source = "(\"π\u{2028}abc\", \u{2029}number)\n\n";
    let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
    let before = r#"("π\u{2028}abc", \u{2029}"#;
    let padding = " ".repeat(before.chars().count());
    assert_eq!(
        text,
        format!(
            "1:12: error[RES003] resolve.unknown-name: unknown name\n\
             {before}number)\n{padding}^^^^^^\nfipe> "
        )
    );

    let source = "n: Integer = fault \"π\u{2028}abc\u{2029}é\\tend\"\nn\n\n";
    let text = written(test_feed(&mut Repl::new(), source.as_bytes()));
    let detail = r"π\u{2028}abc\u{2029}é\tend";
    let marked = format!("fault \"{detail}\"");
    assert_eq!(
        text,
        format!(
            "fault at 1:14: error[RUN009] run.message: {detail}\n\
             n: Integer = {marked}\n             {}\nfipe> ",
            "^".repeat(marked.chars().count())
        )
    );
}

#[test]
fn values_and_type_queries_keep_the_separators_in_quoted_text() {
    let source = "\"π\u{2028}a\u{2029}b\"";
    let mut repl = Repl::new();
    let text =
        written(test_feed(&mut repl, format!("{source}\n\n").as_bytes()));
    assert_eq!(text, format!("{source}\nfipe> "));
    let query = written(test_feed(&mut repl, b":t\n"));
    assert!(query.starts_with(&format!("{source}: String\n")), "{query}");
}

#[test]
fn a_conversion_without_candidates_ends_its_message() {
    let text = written(test_feed(&mut Repl::new(), b":t to<F64> 3\n"));
    assert!(
        text.contains("no conversion or member of F64 accepts Integer\n"),
        "{text}"
    );
}

#[test]
fn an_unbound_word_at_a_typed_spot_says_it_is_text() {
    let mut repl = Repl::new();
    let outs = test_feed(&mut repl, b":host\n");
    host(&mut repl, outs);
    let text = written(test_feed(&mut repl, b"use fs\n\nfs.list dir /etc\n\n"));
    assert!(
        text.contains(
            "found String; `dir` is text here: no name `dir` is bound"
        ),
        "{text}"
    );
}

#[test]
fn conversion_candidates_name_the_line_of_a_shadowed_type() {
    let mut repl = Repl::new();
    written(test_feed(
        &mut repl,
        b"type A { n: I64 }\n\na1 = A 1\n\ntype A { n: I64 }\n\n",
    ));
    written(test_feed(&mut repl,
        b"type B: From<A> { m: I64 }\nimpl B: From<A> { from: A -> Self = a => Self a.n }\n\n",
    ));
    let text = written(test_feed(&mut repl, b"a1 | B.from\n\n"));
    assert!(text.contains("candidates: "), "{text}");
    let candidates = text.split("candidates: ").nth(1).unwrap();
    let source = text.split(" accepts ").nth(1).unwrap();
    assert_ne!(
        candidates.split(['\n', ';']).next(),
        source.split(['\n', ';']).next(),
        "{text}"
    );
}
