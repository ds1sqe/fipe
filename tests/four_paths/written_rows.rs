//! Written implementations of the prelude concat and len operations.

use super::*;

// A program's `Concat` or `Len` row is what the Prelude's `concat` and
// `len` enter for its value, called, piped or handed on as a value: the
// row's answer on every path, each checked path at its ordinary fuel.
const CONCAT: &str = "type K: Concat { n: Integer }";
const LEN: &str = "type K: Len { n: Integer }";

#[test]
fn a_written_concat_row_answers_the_prelude_word() {
    for row in [
        "impl K: Concat { concat = other self => K (self.n + other.n) }",
        "impl K: Concat { concat = other self => \
             K ((host.good self.n) + other.n) }",
    ] {
        let calls = usize::from(row.contains("host"));
        for (tail, value, calls) in [
            (&["(concat (K 1) (K 2)).n"][..], int(3), calls),
            (&["(K 1 | concat (K 2)).n"], int(3), calls),
            (
                &[
                    "ap: (K -> K -> K) -> K = g => g (K 1) (K 2)",
                    "(ap concat).n",
                ],
                int(3),
                calls,
            ),
            // Text and sequences still join without a member.
            (&["\"a\" | concat \"b\""], Value::text("ab"), 0),
            (&["[1] | concat [2]"], ints(&[1, 2]), 0),
        ] {
            let mut entries = vec!["use host", CONCAT, row];
            entries.extend(tail);
            gate_g::assert_ends(&entries, None, calls, |end| {
                *end == End::Value(value.clone())
            });
        }
    }
}

#[test]
fn a_written_len_row_answers_the_prelude_word() {
    let row = "impl K: Len { len = self => 7 }";
    for (tail, value) in [
        (&["Just (K 1) | map len"][..], None),
        (&["[K 1] | map len"], Some(ints(&[7]))),
        (&["len (K 1)"], Some(int(7))),
        (
            &["ap: (K -> Integer) -> Integer = g => g (K 1)", "ap len"],
            Some(int(7)),
        ),
    ] {
        let mut entries = vec!["use host", LEN, row];
        entries.extend(tail);
        gate_g::assert_ends(&entries, None, 0, |end| {
            value.as_ref().map_or_else(
                // `Just 7`: the session's meaning index differs.
                || {
                    matches!(end, End::Value(Value::Record(record))
                        if record.constructor == 0
                            && record.fields == [int(7)])
                },
                |value| end == &End::Value(value.clone()),
            )
        });
    }
}

#[test]
fn an_impure_concat_row_is_refused_in_a_limit_test() {
    let entries = |concat: &str, test: &str| {
        vec![
            String::from("use host"),
            String::from(CONCAT),
            format!("impl K: Concat {{ concat = other self => {concat} }}"),
            String::from("cc: (K -> K -> K) -> Integer -> Integer = g n => (g (K n) (K 1)).n"),
            format!("type Gate: Integer where {test}"),
            String::from("f: Gate -> Integer = n => n"),
            String::from("n = host.good 9"),
            String::from("f n"),
        ]
    };
    for test in [
        "(cc concat self) > 0",
        "(concat (K self) (K 1)).n > 0",
        "(K self | concat (K 1)).n > 0",
    ] {
        let refused = entries("K ((host.good self.n) + other.n)", test);
        let refused: Vec<&str> = refused.iter().map(String::as_str).collect();
        assert_diagnostic(&refused, &["a limit test must be pure"]);
        let kept = entries("K (self.n + other.n)", test);
        let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
        for (end, calls) in ends_counted(&kept, None) {
            assert_eq!((end, calls), (End::Value(int(9)), 1), "{kept:?}");
        }
    }
}
