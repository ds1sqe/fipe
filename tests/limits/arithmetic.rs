//! Exact numeric facts, interval arithmetic and division checks.

use super::*;

#[test]
fn exact_magnitude_arithmetic_crosses_limb_boundaries() {
    let max = Magnitude::from(u64::MAX);
    let one = Magnitude::from(1);
    let next = max.add(&one);
    assert_eq!(next.to_string(), "18446744073709551616");
    assert_eq!(next.checked_sub(&one), Some(max.clone()));
    assert_eq!(one.checked_sub(&next), None);
    let square = max.multiply(&max);
    assert_eq!(
        square.to_string(),
        "340282366920938463426481119284349108225"
    );
    assert_eq!(square.div_rem(&max), Some((max, Magnitude::default())));
    assert_eq!(
        next.div_rem(&Magnitude::from(3)),
        Some((Magnitude::from(6_148_914_691_236_517_205), one))
    );
    assert!(next.div_rem(&Magnitude::default()).is_none());
}

#[test]
fn integer_entries_use_facts_and_keep_limits_out_of_variables() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["a: U8 = 200", "b: U8 = 100", "c: U8 = (a + b) / 2"] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
        assert_eq!(report.typed.unwrap().checks, [], "{text}");
    }
    assert_ne!(line(&mut session, "d: U8 = a + b").diagnostics, []);
    let report = line(&mut session, "sum2: U8 -> U8 -> U8 = x y => x + y");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    let checks = report.typed.unwrap().checks;
    assert_eq!(checks.len(), 1, "{checks:?}");
    assert_eq!(
        checks[0].known.range.as_ref().unwrap().hi.to_string(),
        "510"
    );
    assert_eq!(line(&mut session, "d = x => x + x").diagnostics, []);
    let report = line(&mut session, "w: U8 = d a");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    assert_ne!(report.typed.unwrap().checks, []);
}

#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn interval_arithmetic_contains_all_small_integer_results() {
    use fipe::{
        ast::BinaryOp as B,
        typed::known::{End, Integer, Range},
    };
    let end = |n: i64| {
        End::Finite(Integer::new(n < 0, Magnitude::from(n.unsigned_abs())))
    };
    for lo in -3..=3 {
        for hi in lo..=3 {
            for divisor_lo in -3..=3 {
                for divisor_hi in divisor_lo..=3 {
                    let a = Range {
                        lo: end(lo),
                        hi: end(hi),
                    };
                    let b = Range {
                        lo: end(divisor_lo),
                        hi: end(divisor_hi),
                    };
                    for op in [
                        B::Add,
                        B::Subtract,
                        B::Multiply,
                        B::Divide,
                        B::Remainder,
                    ] {
                        let range = a.arithmetic(op, &b);
                        for x in lo..=hi {
                            for y in divisor_lo..=divisor_hi {
                                let value = match op {
                                    B::Add => x + y,
                                    B::Subtract => x - y,
                                    B::Multiply => x * y,
                                    B::Divide if y != 0 => x / y,
                                    B::Remainder if y != 0 => x % y,
                                    _ => continue,
                                };
                                assert!(range.lo <= end(value) && end(value) <= range.hi, "{a:?} {op:?} {b:?}: {range:?} excludes {value}");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn division_faults_fail_limit_tests() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Q: Integer where 10 / self < 5").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "z: Q = 0").diagnostics, []);
}

#[test]
fn float_limits_do_not_create_integer_ranges() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type A: F64 where self < 5",
        "type B: F64 where self <= 4",
        "a: A = 4.5",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    let report = line(&mut session, "b: B = a");
    assert!(report.diagnostics.len() + report.checks.len() > 0);
}

#[test]
fn empty_ranges_stay_empty_and_prove_entries() {
    use fipe::{
        ast::BinaryOp as B,
        typed::known::{End, Range},
    };
    let empty = Range {
        lo: End::Finite(10.into()),
        hi: End::Finite(5.into()),
    };
    let scaled = empty.arithmetic(B::Multiply, &Range::exact(1_000_000.into()));
    assert!(scaled.lo > scaled.hi);
    assert_eq!(empty.compare(B::Less, &Range::exact(0.into())), Some(true));
}

#[test]
fn limited_float_literals_keep_exact_values() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type PF: F64 where self > 0.5").diagnostics,
        []
    );
    let report = line(&mut session, "a: PF = 4.5");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks, []);
    assert_eq!(report.settled[0].value, "4.5");
    assert_ne!(line(&mut session, "b: PF = 0.25").diagnostics, []);
}

#[test]
fn generic_integer_division_has_a_zero_check() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    for text in ["use cli", "dv = a b => a / b"] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    let report = line(&mut session, "q: Integer = dv 10 cli.port");
    assert_eq!(report.diagnostics, []);
    assert_ne!(session.checks(None), []);
}

#[test]
fn a_fraction_literal_reaching_an_integer_meaning_meets_its_gate() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let report = line(&mut session, "n: U8 = 2.0");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    assert_eq!(report.typed.unwrap().checks, []);
    for text in ["h: U8 = 300.0", "u = to<U8> 300.0", "U8 (300.0)"] {
        let report = line(&mut session, text);
        let shown = format!("{:?}", report.diagnostics);
        assert!(shown.contains("refuted"), "{text}: {shown}");
    }
    // `try` answers with a `Result`; nothing is refuted at compile time.
    let report = line(&mut session, "v = try<U8> (300.0)");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    for text in ["w = to<U8> 2.5", "k: U8 = (2.5)"] {
        let report = line(&mut session, text);
        let shown = format!("{:?}", report.diagnostics);
        assert!(shown.contains("NotExact"), "{text}: {shown}");
    }
    let report = line(&mut session, "t = to<U8> 2.0e2");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    assert_eq!(report.typed.unwrap().checks, []);
}

#[test]
fn a_literal_divisor_is_exact_in_a_generic_function() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "dv8 = n => n / 8",
        "dir = (width = 80) (cols = (width / 8)) => cols",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
        assert_eq!(report.checks, [], "{text}: {:?}", report.checks);
    }
    let open = line(&mut session, "dv = n d => n / d");
    assert_eq!(open.diagnostics, []);
    assert_eq!(open.checks.len(), 1, "{:?}", open.checks);
    assert!(open.checks[0].when_integer);
}
