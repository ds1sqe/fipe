//! Dispatch to written and derived defaults and to written equality
//! inside derived equality.

use super::*;

#[test]
fn a_written_default_is_reached_through_a_value_in_a_session() {
    let ty = "type T: Default { n: Integer }";
    let default = "impl T: Default { default = T 7 }";
    assert_value(&[ty, default, "((T 1).default).n"], &int(7));
    assert_value(&[ty, &format!("{default}\n((T 1).default).n")], &int(7));
}

#[test]
fn dispatched_defaults_require_a_receiver_slot() {
    for entries in [
        vec!["mk = v => v.default", "mk True"],
        vec!["mk = .default", "mk True"],
        vec!["[True] | map .default"],
        vec![
            "type P: Default { x: Integer = 0 }",
            "mk = v => v.default",
            "mk (P 1)",
        ],
        vec![
            "type P: Default { x: Integer }",
            "impl P: Default { default = P 2 }",
            "mk = .default",
            "mk (P 1)",
        ],
    ] {
        assert_diagnostic(&entries, &["MissingMember", "default"]);
    }
}

#[test]
fn session_dispatch_reaches_the_default_of_an_earlier_global() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "p = P 8",
            "(p.default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_stores_a_written_default_for_a_later_entry() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "p = P 8",
            "q = p.default",
            "q.x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_a_default_inside_a_derived_default() {
    assert_value(
        &[
            "type T: Default { n: Integer }",
            "impl T: Default { default = T 7 }",
            "type H: Default { t: T }",
            "v = H (T 1)",
            "(v.default).t.n",
        ],
        &int(7),
    );
}

#[test]
fn session_dispatch_reaches_the_default_of_an_earlier_field() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "type H { p: P }",
            "h = H (P 8)",
            "(h.p.default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_the_default_of_an_earlier_array_element() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "ps: [P; 1] = [P 8]",
            "[p] = ps",
            "(p.default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_defaults_from_a_previously_used_map() {
    assert_value(
        &[
            "warm = [1] | map (x => x)",
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "ps = [P 8]",
            "ps | map (p => (p.default).x)",
        ],
        &ints(&[42]),
    );
}

#[test]
fn session_dispatch_reaches_the_default_of_a_captured_value() {
    assert_value(
        &[
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "make: P -> (() -> P) = p => (u => p)",
            "g = make (P 8)",
            "((g ()).default).x",
        ],
        &int(42),
    );
}

#[test]
fn session_dispatch_reaches_written_equality_inside_derived_equality() {
    for end in ends(&[
        "warm = 1 == 2",
        "type P: Eq { x: Integer }",
        "impl P: Eq { eq = self other => True }",
        "type H: Eq { p: P }",
        "a = H (P 8)",
        "b = H (P 9)",
        "a == b",
    ]) {
        // Bool's meaning index differs across paths; True is its first case.
        assert!(
            matches!(&end, End::Value(Value::Record(value))
                if value.constructor == 0 && value.fields.is_empty()),
            "{end:?}"
        );
    }
}
