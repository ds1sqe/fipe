//! Field defaults on sum constructors.

use super::*;

// A sum constructor's field defaults are typed at the type's entry, as a
// record's are (05-types); once they were never typed, and any default
// that needed a selection panicked at its first use.
const MATCH: &str = "x | { A n => n, B => 0 }";

/// All four paths end with `value` after `calls` host calls.
#[track_caller]
fn assert_counted(entries: &[&str], value: i64, calls: usize) {
    let paths = ["script", "checked script", "session", "checked session"];
    for (path, end) in paths.iter().zip(ends_counted(entries, None)) {
        assert_eq!(end, (End::Value(int(value)), calls), "{path}");
    }
}

#[test]
fn a_default_reading_a_global_runs() {
    let ty = "type S { A(n: Integer = k), B }";
    assert_counted(&["k = 5", ty, "x: S = A", MATCH], 5, 0);
}

#[test]
fn a_default_calling_a_host_runs_once() {
    let ty = "type S { A(n: Integer = (host.good 3)), B }";
    assert_counted(&[ty, "x: S = A", MATCH], 3, 1);
}

#[test]
fn a_derived_default_runs_and_its_refuted_limit_is_reported() {
    let r = "type R: Default { n: Integer = 4 }";
    let ty = "type S { A(r: R = R.default), B }";
    let read = "x | { A r => r.n, B => 0 }";
    assert_counted(&[r, ty, "x: S = A", read], 4, 0);
    let r = "type R: Default { n: Integer = 4 } where self.n == 5";
    let record = ["type T { r: R = R.default }", "(T {}).r.n"];
    let sum = [ty, "x: S = A", read];
    for twin in [&record[..], &sum[..]] {
        let entries = [&[r][..], twin].concat();
        assert_diagnostic(&entries, &["refuted entry against R"]);
    }
}

#[test]
fn a_default_reads_an_earlier_field_of_its_constructor_only() {
    let ty = "type S { A(a: Integer = 1, b: Integer = (a + 1)), B }";
    let read = "x | { A { a, b } => a * 10 + b, B => 0 }";
    assert_counted(&[ty, "x: S = A", read], 12, 0);
    let other = "type S { A(a: Integer = 1), B(b: Integer = a) }";
    assert_diagnostic(&[other, "1"], &["UnknownName"]);
}

#[test]
fn a_generic_sum_types_its_defaults() {
    let ty = "type S<T> { A(n: Integer = k, t: Maybe<T> = Nothing), B }";
    let read = "x | { A { n, t } => n, B => 0 }";
    assert_counted(&["k = 6", ty, "x: S<Bool> = A", read], 6, 0);
}

// The importing script sees the typed defaults declared on the
// file module's sum.
#[test]
fn a_file_module_sum_default_runs_in_a_checked_script() {
    let module = "k = 7\npub type S { A(n: Integer = (host.good k)), B }";
    let report = Executable::check_script(
        "use self.m\nx: m.S = m.A\nx | { m.A n => n, m.B => 0 }",
        "app",
        vec![("app.m".into(), module.into())],
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    CALLS.take();
    let end = checked(
        &mut CheckedMachine::new(offers_for(&header()), Some(FUEL)),
        &report.into_executable().unwrap(),
    );
    assert_eq!((end, CALLS.take()), (End::Value(int(7)), 1));
}

#[test]
fn an_ill_typed_unused_default_is_refused_at_its_declaration() {
    for ty in [
        "type S { A(n: Integer = True), B }",
        "type T { n: Integer = True }",
    ] {
        assert_diagnostic(&[ty, "1"], &["Mismatch", "Bool"]);
    }
}
