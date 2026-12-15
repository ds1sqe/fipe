//! Entry limits on records, defaults and list elements.

use super::*;

// A record's test that is not proved at its construction enters the
// constructed value at run time (06-limits §Gates), whatever form the
// test takes; it once lowered as a divisor test and panicked.
#[test]
fn an_unproved_record_test_enters_the_constructed_value() {
    for (test, refuted) in [
        ("self.n == 5", "refuted entry against R"),
        ("(u => u.n == 5) self", "Failed"),
    ] {
        let ty = format!("type R {{ n: Integer }} where {test}");
        assert_value(&[&ty, "b = R 5", "b.n"], &int(5));
        assert_value(&[&ty, "b = R (host.good 5)", "b.n"], &int(5));
        assert_failed(&[&ty, "b = R (host.good 4)", "b.n"]);
        assert_failed(&[&ty, "b = R { n: host.good 4 }", "b.n"]);
        assert_diagnostic(&[&ty, "b = R 4", "b.n"], &[refuted]);
        let make = "mk: Integer -> R = x => R x";
        assert_value(&[&ty, make, "(mk 5).n"], &int(5));
        assert_failed(&[&ty, make, "(mk 4).n"]);
    }
}

#[test]
fn a_record_test_applying_a_function_to_self_runs() {
    let phantom = "type P<T>: Default { n: Integer = 5 } where \
                   (u => u.n == 5) self";
    assert_value(&[phantom, "b: P<Bool> = P 5", "b.n"], &int(5));
    assert_failed(&[phantom, "b: P<Bool> = P (host.good 4)", "b.n"]);
    assert_diagnostic(&[phantom, "b: P<Bool> = P 4", "b.n"], &["Failed"]);
    // These tests read only the default, so every value enters.
    for (ty, place) in [
        (
            "type P<T>: Default { n: Integer = 5 } where \
             (u => u.n == 5) self.default",
            "b: P<Bool>",
        ),
        (
            "type P: Default { n: Integer = 5 } where \
             (u => u.n == 5) self.default",
            "b",
        ),
    ] {
        assert_value(&[ty, &format!("{place} = P 5"), "b.n"], &int(5));
        let line = format!("{place} = P (host.good 4)");
        assert_value(&[ty, &line, "b.n"], &int(4));
    }
    let generic = "type P<T: Eq> { n: T, m: T } where (u => u.n == u.m) self";
    assert_value(&[generic, "b = P (host.good 4) 4", "b.n"], &int(4));
    assert_failed(&[generic, "b = P (host.good 4) 3", "b.n"]);
    assert_value(&[generic, "mk = x y => P x y", "(mk 3 3).n"], &int(3));
    assert_failed(&[generic, "mk = x y => P x y", "(mk 3 4).n"]);
}

// A type default is its constructor applied to nothing (03-types
// §Defaults), so it tests as a construction (06-limits §Gates): a
// failing default is refused as `R {}` is, a passing one enters.
#[test]
fn a_derived_default_tests_as_a_construction() {
    let field = |n: u8| {
        format!("type R: Default {{ n: Integer = {n} }} where self.n == 5")
    };
    let lambda = |n: u8| {
        format!(
            "type R: Default {{ n: Integer = {n} }} where \
             (u => u.n == 5) self"
        )
    };
    for ty in [field(5), lambda(5)] {
        assert_value(&[&ty, "b = R.default", "b.n"], &int(5));
        assert_value(&[&ty, "b = R", "b.n"], &int(5));
    }
    for (ty, refuted) in
        [(field(4), "refuted entry against R"), (lambda(4), "Failed")]
    {
        assert_diagnostic(&[&ty, "b = R.default", "b.n"], &[refuted]);
        assert_diagnostic(&[&ty, "b = R {}", "b.n"], &[refuted]);
        assert_diagnostic(&[&ty, "b = R", "b.n"], &[refuted]);
    }
    // Unknown until run time: a field default read from a host value.
    // A default selected inside a function is refuted as braces are.
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    assert_value(&["k = host.good 5", late, "R.default.n"], &int(5));
    assert_failed(&["k = host.good 4", late, "b = R.default", "b.n"]);
    let ty = field(4);
    assert_diagnostic(
        &[&ty, "mk = u => R.default", "(mk ()).n"],
        &["refuted entry against R"],
    );
    assert_value(&[&field(5), "mk = u => R.default", "(mk ()).n"], &int(5));
    let ty = "type R: Default { b: Bool } where self.b";
    assert_failed(&[ty, "x = R.default", "x.b"]);
}

#[test]
fn a_written_default_tests_its_own_construction() {
    let ty = "type R: Default { n: Integer } where self.n == 5";
    for (n, good) in [(5, true), (4, false)] {
        let written = format!("impl R: Default {{ default = R {n} }}");
        let entries = [ty, &written, "b = R.default", "b.n"];
        if good {
            assert_value(&entries, &int(5));
        } else {
            assert_diagnostic(&entries, &["refuted entry against R"]);
        }
    }
}

// A record field left to its type's default constructs that default,
// which tests at its field of the outer value.
#[test]
fn a_nested_field_default_tests_its_own_record() {
    let outer = "type W: Default { m: Integer = 1, r: R }";
    let ty = "type R: Default { n: Integer = 4 } where self.n == 5";
    for line in ["b = W.default", "b = W {}", "b = W 2", "b = W"] {
        assert_diagnostic(
            &[ty, outer, line, "b.r.n"],
            &["refuted entry against R"],
        );
    }
    let array = "type W: Default { xs: [R; 2] }";
    assert_diagnostic(
        &[ty, array, "b = W.default", "b.xs.len"],
        &["refuted entry against R"],
    );
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    for line in ["b = W.default", "b = W {}", "b = W 2"] {
        assert_value(&["k = host.good 5", late, outer, line, "b.r.n"], &int(5));
        assert_failed(&["k = host.good 4", late, outer, line, "b.r.n"]);
    }
}

// A default with no site of its own, selected in a member chain or
// built at run time as an untested record's field, meets its record's
// test: refused when its declared defaults refute it, entered by the
// derived body otherwise.
#[test]
fn a_default_without_a_site_meets_its_test() {
    let bad = "type R: Default { n: Integer = 4 } where self.n == 5";
    let good = "type R: Default { n: Integer = 5 } where self.n == 5";
    let outer = "type W: Default { r: R }";
    let array = "type W: Default { xs: [R; 2] }";
    let mk = "mk = u => W.default";
    for entries in [
        &[bad, "R.default.n"][..],
        &[bad, "x = R.default.n", "x"],
        &[bad, "R.default.n + 1"],
        &[bad, "x = R 5", "x.default.n"],
        &[bad, outer, "b = W.default.r", "b.n"],
        &[bad, outer, "W.default.r.n"],
        &[bad, outer, mk, "(mk ()).r.n"],
        &[bad, outer, mk, "b = (mk ()).r", "b.n"],
        &[bad, array, mk, "(mk ()).xs.len"],
    ] {
        assert_diagnostic(entries, &["refuted entry against R"]);
    }
    assert_value(&[good, "R.default.n"], &int(5));
    assert_value(&[good, "x = R 5", "x.default.n"], &int(5));
    assert_value(&[good, outer, "W.default.r.n"], &int(5));
    assert_value(&[good, outer, mk, "(mk ()).r.n"], &int(5));
    assert_value(&[good, array, mk, "(mk ()).xs.len"], &int(2));
    // Known only at run time: the body tests what it builds.
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    for lines in [
        &["R.default.n"][..],
        &["x = R 5", "x.default.n"],
        &[outer, mk, "(mk ()).r.n"],
    ] {
        for (k, good) in [("k = host.good 5", true), ("k = host.good 4", false)]
        {
            let entries: Vec<&str> =
                [k, late].into_iter().chain(lines.iter().copied()).collect();
            if good {
                assert_value(&entries, &int(5));
            } else {
                assert_failed(&entries);
            }
        }
    }
    let lambda = |n: u8| {
        format!(
            "type R: Default {{ n: Integer = {n} }} where \
             (u => u.n == 5) self"
        )
    };
    assert_value(&[&lambda(5), "R.default.n"], &int(5));
    assert_failed(&[&lambda(4), "R.default.n"]);
    // A test reading its own type's default does not enter itself.
    let own = |n: u8| {
        format!(
            "type R: Default {{ n: Integer = {n} }} where \
             self.default.n == 5"
        )
    };
    assert_value(&[&own(5), "x = R 5", "x.n"], &int(5));
    assert_diagnostic(&[&own(4), "x = R 5", "x.n"], &["Failed"]);
}

// A default selected inside a function is proved or refuted from its
// declared field defaults, as braces there are: a strict session takes
// a passing one, and a failing one is refused before any host call.
#[test]
fn a_deferred_default_is_proved_as_braces_are() {
    let good = "type R: Default { n: Integer = 5 } where self.n == 5";
    let lambda = "type R: Default { n: Integer = 5 } where \
                  (u => u.n == 5) self";
    STRICT.set(true);
    for ty in [good, lambda] {
        for mk in ["mk = u => R.default", "mk = u => R {}"] {
            assert_value(&[ty, mk, "(mk ()).n"], &int(5));
        }
    }
    let late = "type R: Default { n: Integer = k } where self.n == 5";
    assert_diagnostic(
        &["k = host.good 5", late, "mk = u => R.default", "(mk ()).n"],
        &["open entry against R in strict session"],
    );
    STRICT.set(false);
    let bad = "type R: Default { n: Integer = 4 } where self.n == 5";
    for mk in ["mk = u => R.default", "mk = u => R {}"] {
        let entries = [bad, "k = host.good 1", mk, "(mk ()).n + k"];
        let [script, checked_script, session, checked_session] =
            ends_counted(&entries, None);
        for (path, (end, calls)) in [
            ("script", script),
            ("checked script", checked_script),
            ("session", session),
            ("checked session", checked_session),
        ] {
            let End::Diagnostics(text) = &end else {
                panic!("{path}: {mk}: {end:?}")
            };
            assert!(text.contains("refuted entry against R"), "{path}: {text}");
            // A session ran the host call's own earlier entry.
            let expected = usize::from(path.ends_with("session"));
            assert_eq!(calls, expected, "{path}: {mk}");
        }
    }
}

// Each element of a list literal enters the element place (07-checks),
// so an element out of range Faults wherever it stands; once only the
// first element was tested and the rest entered the first's type.
#[test]
fn every_element_of_a_list_literal_enters_its_limit() {
    const K: &str = "k: Integer -> Integer = x => x";
    for place in ["v: Vec<U8>", "v: [U8; 3]"] {
        for items in ["k 300, k 3, k 4", "k 3, k 300, k 4", "k 3, k 4, k 300"] {
            assert_failed(&[K, &format!("{place} = [{items}]"), "v"]);
        }
        let line = format!("{place} = [k 3, k 4, k 5]");
        assert_value(&[K, &line, "v"], &ints(&[3, 4, 5]));
    }
    let nested = "v: Vec<Vec<U8>> = [[k 3], [k 4, k 300]]";
    assert_failed(&[K, nested, "v"]);
    let nested = "v: Vec<Vec<U8>> = [[k 3], [k 4, k 5]]";
    let value = Value::seq(vec![ints(&[3]), ints(&[4, 5])]);
    assert_value(&[K, nested, "v"], &value);
    // The same literal at a call argument, a field and a payload.
    let f = "f: Vec<U8> -> Vec<U8> = v => v";
    assert_failed(&[K, f, "f [k 3, k 300]"]);
    assert_value(&[K, f, "f [k 3, k 4]"], &ints(&[3, 4]));
    let r = "type R { v: Vec<U8> }";
    assert_failed(&[K, r, "(R [k 3, k 300]).v"]);
    assert_value(&[K, r, "(R [k 3, k 4]).v"], &ints(&[3, 4]));
    assert_failed(&[K, "m: Maybe<Vec<U8>> = Just [k 3, k 300]", "m"]);
    // A literal element proved out of range is refuted wherever it stands.
    let line = "v: Vec<U8> = [k 3, 300]";
    assert_diagnostic(&[K, line, "v"], &["refuted entry against U8"]);
    // An element that fails stops the line before a later element's call.
    let line = "v: Vec<U8> = [k 3, k 300, host.good 4]";
    for (end, calls) in ends_counted(&[K, line, "v"], None) {
        assert!(!matches!(end, End::Value(_)), "{end:?}");
        assert_eq!(calls, 0, "{end:?}");
    }
}
