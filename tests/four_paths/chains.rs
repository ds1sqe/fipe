//! Member chains with constructor heads and default arguments.

use super::*;

// A constructor is a value of its type (03-types §Constructors), so a
// member chain it heads reads the members of that value, as
// `(True).show` does (04-members §The dot).

#[test]
fn a_nullary_constructor_heads_a_member_chain() {
    assert_value(&["True.show"], &Value::text("True"));
    assert_value(&["True.default.show"], &Value::text("False"));
    assert_value(&["warm = True.default", "warm.show"], &Value::text("False"));
    assert_value(&["Equal.show"], &Value::text("Equal"));
    assert_value(&["True.show.len"], &int(4));
    assert_value(&["True.show | len"], &int(4));
    assert_value(&["type C: Show { A, B }", "A.show"], &Value::text("A"));
}

#[test]
fn a_constructor_heads_a_member_chain_inside_code() {
    assert_value(&["f = x => True.show", "f 1"], &Value::text("True"));
    assert_value(
        &["h = b => b.show", "h True.default"],
        &Value::text("False"),
    );
    assert_value(
        &[
            "g: String -> Integer = { s if s == True.show => 1, _ => 2 }",
            "g \"True\"",
        ],
        &int(1),
    );
}

#[test]
fn a_member_chain_head_fills_its_defaults() {
    assert_value(
        &["type S: Show { A(x: Integer = 1), B }", "A.show"],
        &Value::text("A 1"),
    );
    assert_value(
        &[
            "type T { n: Integer }",
            "impl T { make = (k = 2) => T k }",
            "T.make.n",
        ],
        &int(2),
    );
}

#[test]
fn a_constructor_member_before_a_written_default_keeps_its_row() {
    assert_value(
        &[
            "warm = True.default",
            WRITTEN_DEFAULT[0],
            WRITTEN_DEFAULT[1],
            "p = P 8",
            "(p.default).x",
        ],
        &int(42),
    );
}

// The head of a chain, each inner step and the whole chain each fill
// their own defaults, as the parenthesised form does.

/// `dotted` and its parenthesised twin both end with `value` on all four
/// paths.
#[track_caller]
fn assert_twins(entries: &[&str], dotted: &str, twin: &str, value: &Value) {
    for last in [dotted, twin] {
        let mut program = entries.to_vec();
        program.push(last);
        assert_value(&program, value);
    }
}

const PLUS: [&str; 2] = [
    "type S { A(x: Integer = 1), B }",
    "impl S { plus = (k = 10) self => k + (self | { A x => x, B => 0 }) }",
];

const MAKE: [&str; 2] = [
    "type T { n: Integer }",
    "impl T { make = (k = 2) => T k, again = (i = 30) self => T (self.n + i), \
     get = (j = 500) self => self.n + j }",
];

#[test]
fn a_defaulted_head_keeps_its_defaults_beside_the_next_member() {
    assert_twins(&PLUS, "A.plus", "(A).plus", &int(11));
    assert_twins(&MAKE, "T.make.get", "(T.make).get", &int(502));
    assert_twins(
        &[
            PLUS[0],
            "impl S { lab = (k = \"hello\") self => self | { A x => x, B => 0 } }",
        ],
        "A.lab + 1",
        "(A).lab + 1",
        &int(2),
    );
}

#[test]
fn every_defaulted_step_of_a_chain_keeps_its_defaults() {
    assert_twins(&MAKE, "T.make.again.get", "((T.make).again).get", &int(532));
    assert_twins(&MAKE, "T.make.again.n", "((T.make).again).n", &int(32));
}

#[test]
fn a_head_that_fills_two_spots_keeps_both() {
    assert_twins(
        &[
            "type S { A(x: Integer = 1, y: Integer = 20), B }",
            "impl S { plus = (k = 300) (m = 4000) self => \
             k + m + (self | { A { x, y } => x + y, B => 0 }) }",
        ],
        "A.plus",
        "(A).plus",
        &int(4321),
    );
    assert_twins(
        &[
            "type T { n: Integer }",
            "impl T { make = (a = 1) (b = 20) => T (a + b), \
             get = (j = 300) (i = 4000) self => self.n + j + i }",
        ],
        "T.make.get",
        "(T.make).get",
        &int(4321),
    );
}

// The head's binding leaves the chain's site: a call's arguments go to
// the whole chain, not to the head.
#[test]
fn a_defaulted_head_in_a_call_leaves_the_call_its_arguments() {
    assert_twins(&PLUS, "A.plus 100", "(A).plus 100", &int(101));
    assert_twins(&MAKE, "T.make.get 100", "(T.make).get 100", &int(102));
}

#[test]
fn a_defaulted_head_calls_the_host_once() {
    for (make, get) in [("(host.good 2)", "5"), ("2", "(host.good 5)")] {
        let entries = [
            "use host",
            "type T { n: Integer }",
            &format!(
                "impl T {{ make = (k = {make}) => T k, \
                 get = (j = {get}) self => self.n + j }}"
            ),
        ];
        for last in ["T.make.get", "(T.make).get"] {
            let mut program = entries.to_vec();
            program.push(last);
            for (path, (end, calls)) in
                ["script", "checked script", "session", "checked session"]
                    .iter()
                    .zip(ends_counted(&program, None))
            {
                assert_eq!(
                    (end, calls),
                    (End::Value(int(7)), 1),
                    "{path}: {program:?}"
                );
            }
        }
    }
}

#[test]
fn a_defaulted_head_that_reaches_an_unbound_member_is_refused() {
    for (make, get) in [("(host.sentinel 2)", "5"), ("2", "(host.sentinel 5)")]
    {
        let entries = [
            "use host",
            "type T { n: Integer }",
            &format!(
                "impl T {{ make = (k = {make}) => T k, \
                 get = (j = {get}) self => self.n + j }}"
            ),
        ];
        for last in ["T.make.get", "(T.make).get"] {
            let mut program = entries.to_vec();
            program.push(last);
            for (path, (end, calls)) in ["checked script", "checked session"]
                .iter()
                .zip(unbound_ends(&program))
            {
                assert!(
                    matches!(&end, End::Refused(text) if text.starts_with("MissingMember")),
                    "{path}: {program:?}: {end:?}"
                );
                assert_eq!(calls, 0, "{path}: {program:?}");
            }
        }
    }
}
