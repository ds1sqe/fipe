//! Reads of unset globals and list functions with written Items claims.

use super::*;

// 01.2 gate f: a global read before the line that stores it ran to its
// end, and a written `Items` claim at a prelude list function, end in a
// diagnostic or a Fault on every path, never a crash.
const UNSET: &str =
    "has no value: the line that stores it did not run to its end";
const WRITTEN: &str = "a written `Items` value reached a prelude list function";
const BAG: [&str; 2] = [
    "type Bag<T>: Items<T> { value: T }",
    "impl Bag<T>: Items<T> { fold = seed f self => f seed self.value }",
];

/// Every path Faults with `message` at `span` of the program's text,
/// each checked path at its ordinary twin's fuel.
#[track_caller]
fn assert_fault(entries: &[&str], message: &str, span: Option<&str>) {
    let located = span.map(|read| {
        let text = entries.join("\n");
        let start = text.rfind(read).unwrap();
        let end = start + read.len();
        format!("span: Span {{ start: {start}, end: {end} }}")
    });
    super::gate_g::assert_ends(entries, None, 0, |end| {
        matches!(end, End::Fault(fault) if fault.contains(message)
            && located.as_ref().is_none_or(|at| fault.contains(at)))
    });
}

#[test]
fn an_impl_member_reading_a_value_bound_below_its_use_faults() {
    // Use, then the value binding, then the impl naming it: the
    // read is checked, but runs before `k` is stored.
    for program in [
        "type P {}\ny = P.id 1\nk = \"s\"\nimpl P { id = x => k }\ny",
        "type P {}\ny = P.n\nk = 1\nimpl P { n = k }\ny",
    ] {
        assert_fault(&[program], &format!("`k` {UNSET}"), Some("k"));
    }
}

#[test]
fn a_session_line_after_one_that_ended_early_faults_reading_its_name() {
    let entries = ["m: Maybe<Integer> = Nothing", "Just x = m", "x"];
    let ends = super::gate_g::ends(&entries, None);
    // A script ends at the failed binding with its failure value.
    for (end, _, _) in &ends[..2] {
        assert!(matches!(end, End::Value(_)), "{end:?}");
    }
    for (end, _, _) in &ends[2..] {
        assert!(
            matches!(end, End::Fault(fault)
                if fault.contains(&format!("`x` {UNSET}"))),
            "{end:?}"
        );
    }
    assert_eq!(ends[0].2, ends[1].2);
    assert_eq!(ends[2].2, ends[3].2);
}

/// Each prelude list function over `xs`, the meaning it gives, and
/// a `Bag` it can walk.
const WORDS: [(&str, &str, &str, &str); 18] = [
    ("fold 0 (n x => n + x)", "Integer", "Integer", "2"),
    ("filter (x => True)", "Integer", "Vec<Integer>", "2"),
    ("first", "Integer", "Maybe<Integer>", "2"),
    ("head", "Integer", "Integer", "2"),
    ("take 1", "Integer", "Vec<Integer>", "2"),
    ("drop 1", "Integer", "Vec<Integer>", "2"),
    ("last", "Integer", "Maybe<Integer>", "2"),
    ("nth 0", "Integer", "Maybe<Integer>", "2"),
    ("reverse", "Integer", "Vec<Integer>", "2"),
    ("enumerate", "Integer", "Vec<Natural * Integer>", "2"),
    ("sum", "Integer", "Integer", "2"),
    ("count", "Integer", "Vec<Count<Integer>>", "2"),
    ("sort", "Integer", "Vec<Integer>", "2"),
    ("sort -by (x => 0 - x)", "Integer", "Vec<Integer>", "2"),
    ("zip [1]", "Integer", "Vec<Integer * Integer>", "2"),
    ("flatten", "Vec<Integer>", "Vec<Integer>", "([1] | take 1)"),
    (
        "collect",
        "Result<Integer, String>",
        "Result<Vec<Integer>, String>",
        "(Ok 1)",
    ),
    ("join \",\"", "String", "String", "\"a\""),
];

#[test]
fn a_prelude_list_function_over_a_written_items_claim_is_refused() {
    for (call, _, _, element) in WORDS {
        let word = call.split(' ').next().unwrap();
        let line = format!("(Bag {element}) | {call}");
        assert_diagnostic(
            &[BAG[0], BAG[1], &line],
            &[
                "prelude list functions run over arrays, Vec and Deque",
                &format!(
                    "`Bag`'s written `Items` claim is not walked by `{word}`"
                ),
            ],
        );
    }
    // `zip` over a written claim on its other side.
    assert_diagnostic(
        &[BAG[0], BAG[1], "[1] | zip (Bag 2)"],
        &["not walked by `zip`"],
    );
}

#[test]
fn a_written_items_claim_through_a_generic_function_faults() {
    for (call, element, result, value) in WORDS {
        let walk = format!(
            "walk: Items<{element}> c => c -> {result} = xs => xs | {call}"
        );
        assert_fault(
            &[BAG[0], BAG[1], &walk, &format!("walk (Bag {value})")],
            WRITTEN,
            None,
        );
    }
}

#[test]
fn the_items_member_and_sequences_still_walk() {
    assert_value(&[BAG[0], BAG[1], "(Bag 2).fold 0 (n x => n + x)"], &int(2));
    for over in ["[1, 2]", "v", "d"] {
        assert_value(
            &[
                "v: Vec<Integer> = [1, 2]",
                "d: Deque<Integer> = [1, 2]",
                &format!("({over} | fold 0 (a b => a + b)) + ({over} | take 1 | sum)"),
            ],
            &int(4),
        );
    }
}
