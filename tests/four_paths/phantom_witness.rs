//! Witnesses for phantom parameters in records and limited types.

use super::*;

// A type parameter no field uses and nothing fixes settles to `Unit`
// on the line that leaves it free, so a construction's test has a
// witness on every path; in a session that line fixes it for the lines
// after. A limited type's constructor takes fresh parameters, as a
// record's does.
const RECORD: &str = "type P<T> { n: Integer } where self.n == 5";
const LIMITED: &str = "type Q<T>: Integer where self > 0";

#[track_caller]
fn assert_once(entries: &[&str], value: i64) {
    for (end, calls) in ends_counted(entries, None) {
        assert_eq!((end, calls), (End::Value(int(value)), 1), "{entries:?}");
    }
}

#[test]
fn an_unfixed_phantom_parameter_settles_to_unit() {
    assert_once(&[RECORD, "(P (host.good 5)).n"], 5);
    assert_once(&[RECORD, "f = u => (P (host.good 5)).n", "f 1"], 5);
    assert_once(&[LIMITED, "b = Q (host.good 5)", "b"], 5);
    assert_once(&[LIMITED, "Q (host.good 5)"], 5);
    assert_failed(&[RECORD, "(P (host.good 4)).n"]);
}

#[test]
fn a_fixed_or_generalized_phantom_parameter_is_unchanged() {
    assert_once(&[RECORD, "b: P<Bool> = P (host.good 5)", "b.n"], 5);
    assert_once(&[LIMITED, "b: Q<Bool> = Q (host.good 5)", "b"], 5);
    let generic = "mk = x => P x";
    assert_once(
        &[RECORD, generic, "c: P<Bool> = mk (host.good 5)", "c.n"],
        5,
    );
    assert_once(&[RECORD, generic, "(mk (host.good 5)).n"], 5);
    assert_value(&[RECORD, "b = P 5", "c: P<Bool> = b", "c.n"], &int(5));
}

#[test]
fn a_session_settles_on_the_line_that_leaves_it() {
    let entries = [
        RECORD,
        "(b, c) = (P (host.good 5), 1)",
        "d: P<Bool> = b",
        "d.n",
    ];
    let [script, checked_script, session, checked_session] =
        ends_counted(&entries, None);
    assert_eq!(script, (End::Value(int(5)), 1));
    assert_eq!(checked_script, (End::Value(int(5)), 1));
    for (end, _) in [session, checked_session] {
        assert!(
            matches!(&end, End::Diagnostics(text)
                if text.contains("Mismatch") && text.contains("[Unit]")),
            "{end:?}"
        );
    }
}

const HOLDER: &str = "type R<U> { p: P<U> }";

/// Every path refuses `entries` with one check error, located at
/// the binding's name `name`, before any host call.
#[track_caller]
fn assert_generic_value(entries: &[&str], name: &str) {
    let script = entries.join("\n");
    for (index, (end, calls)) in ends_counted(entries, None).iter().enumerate()
    {
        let End::Diagnostics(text) = end else {
            panic!("{entries:?}: {end:?}")
        };
        assert!(
            text.contains(&format!("GenericValue {{ name: {name:?} }}"))
                && text.matches("Error {").count() == 1,
            "{entries:?}: {text}"
        );
        assert_eq!(*calls, 0, "{entries:?}");
        // A session locates it in its own line; a script in the
        // whole text.
        let number = |key: &str| -> usize {
            let at = text.find(key).unwrap() + key.len();
            let digits: String = text[at..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().unwrap()
        };
        let span = number("start: ")..number("end: ");
        if index < 2 {
            assert_eq!(&script[span], name, "{entries:?}: {text}");
        } else {
            assert_eq!(span.len(), name.len(), "{entries:?}: {text}");
        }
    }
}

#[test]
fn a_generic_value_that_runs_a_test_is_a_check_error() {
    assert_generic_value(&[RECORD, "b = P (host.good 5)", "b.n"], "b");
    assert_generic_value(&[RECORD, "b: P<a> = P (host.good 5)", "b.n"], "b");
    assert_generic_value(
        &[RECORD, "g = x => x", "b = g (P (host.good 5))", "b.n"],
        "b",
    );
    assert_generic_value(
        &[RECORD, "f = u => {\n  b = P (host.good u)\n  b.n\n}\nf 5"],
        "b",
    );
    assert_generic_value(
        &[RECORD, HOLDER, "b = R (P (host.good 5))", "b.p.n"],
        "b",
    );
}

#[test]
fn a_fixed_or_proved_generic_value_still_runs() {
    assert_value(&[RECORD, "b = P 5", "b.n"], &int(5));
    assert_value(&[RECORD, "b = P 5", "c: P<Bool> = b", "c.n"], &int(5));
    assert_once(&[RECORD, "b: P<Bool> = P (host.good 5)", "b.n"], 5);
    assert_once(&[RECORD, "(P (host.good 5)).n"], 5);
    assert_once(&[RECORD, "mk = x => P x", "(mk (host.good 5)).n"], 5);
    assert_once(
        &[RECORD, "mk = (x => P x)", "b = mk", "(b (host.good 5)).n"],
        5,
    );
    assert_once(
        &[RECORD, "r = {\n  c: P<Bool> = P (host.good 5)\n  c.n\n}\nr"],
        5,
    );
    assert_once(&[LIMITED, "b = Q (host.good 5)", "b"], 5);
}

#[test]
fn a_parameter_held_only_by_phantom_fields_settles_to_unit() {
    assert_once(&[RECORD, HOLDER, "(R (P (host.good 5))).p.n"], 5);
    assert_once(
        &[
            RECORD,
            "type S<U> { f: Integer -> P<U> }",
            "((S (x => P (host.good x))).f 5).n",
        ],
        5,
    );
    assert_once(
        &[
            RECORD,
            "type L<U> { p: P<U> } where self.p.n == 5",
            "(L (P (host.good 5))).p.n",
        ],
        5,
    );
    assert_once(
        &[RECORD, HOLDER, "b: R<Bool> = R (P (host.good 5))", "b.p.n"],
        5,
    );
    assert_value(
        &[RECORD, HOLDER, "b = R (P 5)", "c: R<Bool> = b", "c.p.n"],
        &int(5),
    );
}

#[test]
fn a_recursive_holder_settles_its_phantom_parameter() {
    let list = "type L<U> { Cons(p: P<U>, rest: L<U>), Nil }";
    assert_once(
        &[RECORD, list, "f = l => 1", "f (Cons (P (host.good 5)) Nil)"],
        1,
    );
    // One entry, so a session declares both types at once.
    let mutual = "type A<U> { b: B<U> }\n\
                      type B<U> { Wrap(a: A<U>), Leaf(p: P<U>) }";
    assert_once(
        &[
            RECORD,
            mutual,
            "f = l => 1",
            "f (A (Leaf (P (host.good 5))))",
        ],
        1,
    );
    assert_once(
        &[
            RECORD,
            mutual,
            "(A (Leaf (P (host.good 5)))).b | { Leaf p => p.n, Wrap _ => 0 }",
        ],
        5,
    );
    // A session settles a phantom parameter on the line that leaves
    // it, so a later line cannot fix it; a used one stays open.
    let leave = ["(b, c) = (Nil, 1)", "d: L<Bool> = b", "c"];
    let [script, checked_script, session, checked_session] =
        ends_counted(&[&[RECORD, list][..], &leave].concat(), None);
    assert_eq!(script, (End::Value(int(1)), 0));
    assert_eq!(checked_script, (End::Value(int(1)), 0));
    for (end, _) in [session, checked_session] {
        assert!(
            matches!(&end, End::Diagnostics(text)
                if text.contains("Mismatch") && text.contains("[Unit]")),
            "{end:?}"
        );
    }
    let used = "type L<U> { Cons(v: U, rest: L<U>), Nil }";
    for end in ends_counted(&[&[used][..], &leave].concat(), None) {
        assert_eq!(end, (End::Value(int(1)), 0));
    }
}

#[test]
fn a_test_inside_a_nested_lambda_waits_for_its_call() {
    assert_once(
        &[
            RECORD,
            "g = x => x",
            "mk = g (x => P x)",
            "(mk (host.good 5)).n",
        ],
        5,
    );
    assert_generic_value(&[RECORD, "b = P (host.good 5)", "b.n"], "b");
    // A lambda the value calls runs its test while the value is
    // built.
    assert_generic_value(&[RECORD, "b = (x => P x) (host.good 5)", "b.n"], "b");
    let curried = "mk = (x => (y => P x)) (host.good 5)";
    assert_once(&[RECORD, curried, "(mk 1).n"], 5);
    let applied = "mk = (f => f) (x => P x)";
    assert_once(&[RECORD, applied, "(mk (host.good 5)).n"], 5);
    // A local function value is not given its call's meanings, so
    // the same shapes bound in a block keep the check.
    let local =
        |lines: &[&str]| format!("r = {{\n  {}\n}}", lines.join("\n  "));
    for (outer, inner) in [
        ("", [applied, "(mk (host.good 5)).n"].as_slice()),
        (
            "",
            &["g = x => x", "mk = g (x => P x)", "(mk (host.good 5)).n"],
        ),
        ("g = x => x", &["mk = g (x => P x)", "(mk (host.good 5)).n"]),
        ("", &[curried, "(mk 1).n"]),
        (
            "g = x => x",
            &["mk = g (x => P x)", "c: P<Bool> = mk (host.good 5)", "c.n"],
        ),
    ] {
        let block = local(inner);
        let program: Vec<&str> = [RECORD, outer, &block, "r"]
            .into_iter()
            .filter(|line| !line.is_empty())
            .collect();
        assert_generic_value(&program, "mk");
    }
    assert_once(
        &[
            RECORD,
            &local(&["mk = x => P x", "(mk (host.good 5)).n"]),
            "r",
        ],
        5,
    );
}

#[test]
fn a_refuted_phantom_assumption_is_computed_again() {
    // The first pass assumes `S` phantom in both parameters, which
    // reads `U` as phantom; the swap in `S<V, U>` refutes that.
    let swapped = "type S<U, V> { Mk(v: V, s: S<V, U>), End }";
    let leave = ["(b, c) = (End, 1)", "d: S<Bool, Integer> = b", "c"];
    for end in ends_counted(&[&[swapped][..], &leave].concat(), None) {
        assert_eq!(end, (End::Value(int(1)), 0));
    }
    // `B` settles while reading `A`'s refuted assumption, so it is
    // computed again with `A`.
    let mutual = "type A<U> { Mk(v: U, b: B<U>), AEnd }\n\
                      type B<U> { Wrap(a: A<U>), BEnd }";
    let leave = ["(a, b, c) = (AEnd, BEnd, 1)", "d: B<Bool> = b", "c"];
    for end in ends_counted(&[&[mutual][..], &leave].concat(), None) {
        assert_eq!(end, (End::Value(int(1)), 0));
    }
}
