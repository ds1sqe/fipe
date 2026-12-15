//! Purity of container operations that call written element rows.

use super::*;

// A Prelude container's `show`, `eq` and `cmp` enter the element's
// written row, so a limit test through them is as pure as that row.
fn entries(row: &str, test: &str, ty: &str) -> Vec<String> {
    vec![
        "use host".into(),
        format!(
            "type K: {} {{ n: Integer }}",
            row.split(' ').next().unwrap()
        ),
        format!("impl K: {row}"),
        format!("v: Integer -> {ty} = n => [K n]"),
        format!("type Gate: Integer where {test}"),
        "f: Gate -> Integer = n => n".into(),
        "n = host.good 9".into(),
        "f n".into(),
    ]
}

#[test]
fn an_element_row_decides_the_container_purity_on_every_path() {
    for (impure, pure, test, ty) in [
        (
            "Show { show = self => (host.good self.n).show }",
            "Show { show = self => self.n.show }",
            "(len (show (v self))) > 0",
            "Vec<K>",
        ),
        (
            "Show { show = self => (host.good self.n).show }",
            "Show { show = self => self.n.show }",
            "(len (show (v self))) > 0",
            "Deque<K>",
        ),
        (
            "Eq { eq = other self => (host.good self.n) == other.n }",
            "Eq { eq = other self => self.n == other.n }",
            "(v self) == (v self)",
            "Vec<K>",
        ),
        (
            "Ord { cmp = other self => (host.good self.n).cmp other.n }",
            "Ord { cmp = other self => self.n.cmp other.n }",
            "(v self) <= (v self)",
            "Deque<K>",
        ),
    ] {
        let refused = entries(impure, test, ty);
        let refused: Vec<&str> = refused.iter().map(String::as_str).collect();
        assert_diagnostic(&refused, &["a limit test must be pure"]);
        let kept = entries(pure, test, ty);
        let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
        for (end, calls) in ends_counted(&kept, None) {
            assert_eq!((end, calls), (End::Value(int(9)), 1), "{kept:?}");
        }
    }
}

// A member word handed on as a value enters the rows a call would.
#[test]
fn a_member_word_passed_as_a_value_is_judged_on_every_path() {
    let entries = |show: &str, value: &str, test: &str| {
        vec![
            String::from("use host"),
            String::from("type K: Show { n: Integer }"),
            format!("impl K: Show {{ show = self => {show} }}"),
            String::from(value),
            String::from("ap: (K -> String) -> K -> String = g k => g k"),
            format!("type Gate: Integer where {test}"),
            String::from("f: Gate -> Integer = n => n"),
            String::from("n = host.good 9"),
            String::from("f n"),
        ]
    };
    for (value, test) in [
        (
            "v: Integer -> Maybe<K> = n => Just (K n)",
            "(v self | map show) != Nothing",
        ),
        (
            "v: Integer -> Vec<K> = n => [K n]",
            "(len (v self | map show)) > 0",
        ),
        (
            "v: Integer -> Vec<K> = n => [K n]",
            "(len (ap show (K self))) > 0",
        ),
    ] {
        let refused = entries("(host.good self.n).show", value, test);
        let refused: Vec<&str> = refused.iter().map(String::as_str).collect();
        assert_diagnostic(&refused, &["a limit test must be pure"]);
        let kept = entries("self.n.show", value, test);
        let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
        for (end, calls) in ends_counted(&kept, None) {
            assert_eq!((end, calls), (End::Value(int(9)), 1), "{kept:?}");
        }
    }
}
