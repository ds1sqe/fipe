//! Session row precedence after earlier uses, failures and withdrawals.

use super::*;

#[test]
fn session_row_precedence_show_holder_warm() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        &Value::text("H written"),
    );
}

#[test]
fn session_row_precedence_default_own_warm() {
    assert_value(
        &[
            "type P: Default { x: Integer = 0 }",
            "p = P 8",
            "warm = p.default",
            "impl P: Default { default = P 42 }",
            "type H: Default { p: P }",
            "h = H (P 8)",
            "(h.default).p.x",
        ],
        &int(42),
    );
}

#[test]
fn session_row_precedence_default_warm() {
    assert_value(
        &[
            "type W: Default { n: Integer = 1 }",
            "w = (W 2).default",
            "type P: Default { x: Integer = 0 }",
            "impl P: Default { default = P 42 }",
            "type H: Default { p: P }",
            "h = H (P 8)",
            "(h.default).p.x",
        ],
        &int(42),
    );
}

#[test]
fn session_row_precedence_show_array() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "ps: [P; 2] = [P 8, P 9]",
            "ps.show",
        ],
        &Value::text("[written, written]"),
    );
}

#[test]
fn session_row_precedence_show_deep() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "type Outer: Show { h: H }",
            "o = Outer (H (P 8))",
            "o.show",
        ],
        &Value::text("Outer (H written)"),
    );
}

#[test]
fn session_row_precedence_show_generic_holder() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H<T: Show>: Show { p: T }",
            "h: H<P> = H (P 8)",
            "h.show",
        ],
        &Value::text("H written"),
    );
}

#[test]
fn session_row_precedence_show_late_impl() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "p = P 8",
            "old = p.show",
            "gap = 1",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        &Value::text("H written"),
    );
}

#[test]
fn session_row_precedence_show_other_type() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "type Q: Show { x: Integer }",
            "impl Q: Show { show = self => \"Q written\" }",
            "type H: Show { p: P, q: Q }",
            "h = H (P 8) (Q 9)",
            "h.show",
        ],
        &Value::text("H (P 8) (Q written)"),
    );
}

#[test]
fn session_row_precedence_show_tuple() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "ps = (P 8, P 9)",
            "ps.show",
        ],
        &Value::text("(written, written)"),
    );
}

#[test]
fn session_row_precedence_show_vec() {
    assert_value(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "ps = [P 8, P 9]",
            "ps.show",
        ],
        &Value::text("[written, written]"),
    );
}

#[test]
fn session_row_precedence_eq_holder_preexisting() {
    for end in ends(&[
        "warm = (1, 2) == (1, 2)",
        "type P: Eq { x: Integer }",
        "impl P: Eq { eq = self other => True }",
        "type H: Eq { p: P }",
        "a = H (P 8)",
        "b = H (P 9)",
        "a == b",
    ]) {
        // Bool/Ordering meaning indices differ between the four paths.
        assert!(
            matches!(&end, End::Value(Value::Record(value))
                if value.constructor == 0 && value.fields.is_empty()),
            "{end:?}"
        );
    }
}

#[test]
fn session_row_precedence_cmp_holder_warm_simple() {
    for end in ends(&[
        "warm = (1).cmp 2",
        "type P: Ord { x: Integer }",
        "impl P: Ord { cmp = self other => Equal }",
        "type H: Ord { p: P }",
        "a = H (P 8)",
        "b = H (P 9)",
        "a.cmp b",
    ]) {
        // Bool/Ordering meaning indices differ between the four paths.
        assert!(
            matches!(&end, End::Value(Value::Record(value))
                if value.constructor == 1 && value.fields.is_empty()),
            "{end:?}"
        );
    }
}

#[test]
fn session_row_precedence_after_a_failed_line() {
    for end in ends_interrupted(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        Some((
            2,
            Interruption::Rejected("impl P: Show { show = self => 1 }"),
        )),
    ) {
        assert_eq!(end, End::Value(Value::text("H written")));
    }
}

#[test]
fn session_row_precedence_after_a_withdrawn_line() {
    for end in ends_interrupted(
        &[
            "warm = show 1",
            "type P: Show { x: Integer }",
            "impl P: Show { show = self => \"written\" }",
            "type H: Show { p: P }",
            "h = H (P 8)",
            "h.show",
        ],
        Some((2, Interruption::Withdrawn("impl P: Show { show = self => \"withdrawn\" }\n(P 8).show\nfault \"rollback\""))),
    ) {
        assert_eq!(end, End::Value(Value::text("H written")));
    }
}
