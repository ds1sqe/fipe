//! Run-time checks on narrowed host values.

use super::*;

// A test is decided in the compile phase only when its value is ready
// then (07-checks §The plan). A host value narrowed to one value by a
// test or a condition is exact but not ready: its test runs when the
// value exists, and the compile phase never reaches the host.
const R: &str = "type R { n: Integer } where self.n == 5";

/// All four paths Fault at a failed entry of `value`, each after the
/// one host call that made it.
#[track_caller]
fn assert_failed_at(entries: &[&str], value: &str) {
    let paths = ["script", "checked script", "session", "checked session"];
    for (path, (end, calls)) in paths.iter().zip(ends_counted(entries, None)) {
        let End::Fault(fault) = &end else {
            panic!("{path}: {entries:?}: {end:?}")
        };
        assert!(
            fault.contains("Failed")
                && fault.contains(&format!("value: \"{value}\"")),
            "{path}: {entries:?}: {fault}"
        );
        assert_eq!(calls, 1, "{path}: {entries:?}");
    }
}

#[test]
fn a_record_of_a_narrowed_host_value_is_tested_when_it_runs() {
    let w = "type W { r: R } where (w => w.r.n == 5) self";
    assert_value(&[R, w, "b = W (R (host.good 5))", "b.r.n"], &int(5));
    assert_value(&[R, w, "r = R (host.good 5)", "b = W r", "b.r.n"], &int(5));
    assert_failed_at(&[R, w, "b = W (R (host.good 4))", "b.r.n"], "R 4");
    // W refutes the 5 R's test narrowed the reply to, at run time.
    let six = "type W { r: R } where (w => w.r.n == 6) self";
    assert_failed_at(&[R, six, "b = W (R (host.good 5))", "b.r.n"], "W (R 5)");
    // A pure value is still decided before anything runs.
    assert_value(&[R, w, "b = W (R 5)", "b.r.n"], &int(5));
    assert_diagnostic(&[R, six, "r = R 5", "b = W r", "b.r.n"], &["Failed"]);
}

#[test]
fn a_host_value_narrowed_by_a_condition_is_tested_when_it_runs() {
    let w = "type W { n: Integer } where (w => w.n == 5) self";
    let entries = [
        w,
        "h = host.good 5",
        "b = if h == 5 { (W h).n } else { 0 }",
        "b",
    ];
    assert_value(&entries, &int(5));
    let annotated = "b: W = if h == 5 { W h } else { W 5 }";
    assert_value(&[w, "h = host.good 5", annotated, "b.n"], &int(5));
    let f = "f: W -> Integer = w => w.n";
    assert_value(
        &[w, f, "h = host.good 5", "if h == 5 { f (W h) } else { 0 }"],
        &int(5),
    );
}

// A deferred default whose field reads a host value: R's test
// narrows it to 5, which leaves W's lambda test for run time.
#[test]
fn a_deferred_default_of_a_host_value_is_tested_when_it_runs() {
    let types = "type R: Default { n: Integer = k } where self.n == 5\n\
                     type W: Default { r: R } where (w => w.r.n == 5) self";
    let entries = |k| {
        [
            format!("k = host.good {k}"),
            types.to_owned(),
            "mk = u => W.default".to_owned(),
            "(mk ()).r.n".to_owned(),
        ]
    };
    let good = entries(5);
    let good: Vec<_> = good.iter().map(String::as_str).collect();
    assert_value(&good, &int(5));
    let bad = entries(4);
    let bad: Vec<_> = bad.iter().map(String::as_str).collect();
    assert_failed_at(&bad, "R 4");
}
