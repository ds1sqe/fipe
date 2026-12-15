//! Record construction, field limits and default values.

use super::*;

#[test]
fn record_parts_lengths_and_division_are_checked() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Range { lo: Integer, hi: Integer } where self.lo <= self.hi",
        "Range 1 2",
        "type Name: String where 0 < self.len, self.len <= 64",
        "who: Name = \"fipe\"",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
        assert_eq!(report.checks, [], "{text}: {:?}", report.checks);
    }
    assert_ne!(line(&mut session, "Range { lo: 2, hi: 1 }").diagnostics, []);
    assert_ne!(line(&mut session, "3 / 0").diagnostics, []);
    assert_eq!(
        line(
            &mut session,
            "type Digit: Integer where 0 <= self, self <= 5"
        )
        .diagnostics,
        []
    );
    let report = line(
        &mut session,
        "div: Integer -> Digit -> Integer = x y => x / y",
    );
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    assert_eq!(report.checks.len(), 1);
}

#[test]
fn reordered_constructor_arguments_and_piped_spots_enter_the_right_place() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(
            &mut session,
            "type Range { lo: Integer, hi: Integer } where self.lo <= self.hi"
        )
        .diagnostics,
        []
    );
    assert_ne!(line(&mut session, "Range -hi=1 -lo=2").diagnostics, []);
    assert_eq!(line(&mut session, "Range -hi=2 -lo=1").diagnostics, []);
    assert_eq!(
        line(&mut session, "take: U8 -> Integer = n => n").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "300 | take").diagnostics, []);
}

#[test]
fn declared_default_values_enter_their_spots() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.commands("pub bad: (n: U8 = 300) -> Integer\npub good: (n: U8 = 3) -> Integer\npub open: (a: Integer) -> (n: U8 = a) -> Integer\n").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    assert_ne!(line(&mut session, "bad").diagnostics, []);
    assert_eq!(line(&mut session, "good").diagnostics, []);
    let open = line(&mut session, "open 3");
    assert_eq!(open.diagnostics, []);
    assert_ne!(open.checks, []);
    session.strict(true);
    assert_ne!(line(&mut session, "open 3").diagnostics, []);
}

#[test]
fn a_defaulted_spot_s_exact_default_settles_a_default_s_divisor() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let declared = line(
        &mut session,
        "type Rd { n: Integer = 0, d: Integer = (10 / n) }",
    );
    assert_eq!(declared.diagnostics, []);
    // Left to its default, `n` is exactly zero: refuted at the site.
    assert_ne!(line(&mut session, "z = Rd").diagnostics, [], "bare");
    assert_ne!(line(&mut session, "Rd { }").diagnostics, [], "record");
    let proved = line(&mut session, "Rd -n 2");
    assert_eq!(proved.diagnostics, []);
    assert_eq!(proved.checks, [], "exact two: nothing runs");
    // A default that is no literal is read with the spots before it.
    let text = "type Ro { m: Integer, n: Integer = (m + 1), \
                d: Integer = (10 / n) }";
    assert_eq!(line(&mut session, text).diagnostics, []);
    assert_eq!(line(&mut session, "Ro 5").checks, []);
    assert_ne!(line(&mut session, "Ro -1").diagnostics, []);
    let open = line(&mut session, "h = k => Ro k");
    assert_eq!(open.diagnostics, []);
    assert_eq!(open.checks.len(), 1, "{:?}", open.checks);
    // A function spot's default the same way.
    let dz = line(&mut session, "dz = (n = 0) (d = (10 / n)) => d");
    assert_eq!(dz.diagnostics, []);
    assert_ne!(line(&mut session, "dz").diagnostics, []);
    assert_eq!(line(&mut session, "dz -n 1").diagnostics, []);
    assert_eq!(line(&mut session, "dz 1").checks, []);
}

#[test]
fn a_field_default_s_open_entry_is_listed_at_each_construction_site() {
    use fipe::typed::{Frequency, Phase};
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    assert_eq!(line(&mut session, "use cli").diagnostics, []);
    let declared = line(&mut session, "type Rc { n: U8 = cli.port }");
    assert_eq!(declared.diagnostics, []);
    assert_eq!(declared.checks, [], "listed per construction, not here");
    // A session binding is init; inside an arm the entry runs per call;
    // a bare constructor and a record form are construction sites too.
    for (text, phase, frequency) in [
        ("a = Rc", Phase::Init, Frequency::Once),
        ("u = Rc { }", Phase::Init, Frequency::Once),
        ("g = k => Rc", Phase::Eval, Frequency::PerCall),
        ("h = x => { r = Rc\n  r }", Phase::Eval, Frequency::PerCall),
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}");
        assert_eq!(report.checks.len(), 2, "{text}: {:?}", report.checks);
        for check in &report.checks {
            assert_eq!(check.phase, phase, "{text}: {check:?}");
            assert_eq!(check.frequency, frequency, "{text}: {check:?}");
        }
    }
    // A function spot's default is listed the same way at its calls.
    let f = line(&mut session, "f: U8 -> U8 = (p = cli.port) => p");
    assert_eq!(f.diagnostics, []);
    let c = line(&mut session, "c = f");
    assert!(
        c.checks.iter().all(|check| check.phase == Phase::Init),
        "{:?}",
        c.checks
    );
    // What the declaration decides, it reports.
    assert_ne!(
        line(&mut session, "type R7 { n: U8 = 300 }").diagnostics,
        []
    );
}

#[test]
fn parameterized_records_enter_each_limited_field() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Pair<A, B> { first: A, second: B }")
            .diagnostics,
        []
    );
    assert_ne!(
        line(&mut session, "p: Pair<U8, U8> = Pair 300 400").diagnostics,
        []
    );
}

#[test]
fn self_construction_enters_declared_tests() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(
            &mut session,
            "type R { lo: Integer, hi: Integer } where self.lo <= self.hi"
        )
        .diagnostics,
        []
    );
    let report = line(&mut session, "impl R { bad = Self 5 0 }");
    assert_ne!(report.diagnostics, []);
}

#[test]
fn piped_constructor_spots_replace_default_facts() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Point { x: I64, y: I64 = 0 }").diagnostics,
        []
    );
    assert_eq!(
        line(&mut session, "z = 1 / (7 | Point 5).y").diagnostics,
        []
    );
}

#[test]
fn record_constructor_patterns_bind_field_types() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type P2 { x: Integer, y: String }",
        "p = r => r | { P2 a => a }",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    let report = line(&mut session, "p");
    let fipe::ast::Entry::Line(id) = report.module.unwrap().entries[0] else {
        panic!()
    };
    assert_eq!(
        report.typed.unwrap().expr(id).unwrap().to_string(),
        "P2 -> Integer"
    );
}

#[test]
fn field_reads_keep_place_limits() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(line(&mut session, "type R { n: Natural }").diagnostics, []);
    let report = line(&mut session, "g: R -> Natural = r => r.n");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks, []);
}

#[test]
fn a_record_field_default_enters_at_each_construction() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let declared = line(
        &mut session,
        "type Rd { n: Integer, d: Integer = (10 / n) }",
    );
    assert_eq!(declared.diagnostics, []);
    assert_eq!(declared.checks, [], "no entry at the declaration");
    assert_ne!(line(&mut session, "Rd 0").diagnostics, [], "exact zero");
    assert_ne!(line(&mut session, "Rd { n: 0 }").diagnostics, []);
    let proved = line(&mut session, "Rd 2");
    assert_eq!(proved.diagnostics, []);
    assert_eq!(proved.checks, [], "exact two: nothing runs");
    let open = line(&mut session, "h = k => Rd k");
    assert_eq!(open.diagnostics, []);
    assert_eq!(open.checks.len(), 1, "{:?}", open.checks);
    assert_eq!(open.checks[0].frequency, fipe::typed::Frequency::PerCall);
    assert_eq!(open.checks[0].name, "nonzero divisor");
    // The default's value is read with the fields before it.
    for text in [
        "type Rt { n: Integer, d: Integer = (10 / n) } where self.d > 1",
        "Rt 2",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}");
        assert_eq!(report.checks, [], "{text}: {:?}", report.checks);
    }
    assert_ne!(line(&mut session, "Rt 10").diagnostics, []);
    // A function spot's default is settled the same way at its calls.
    assert_eq!(
        line(&mut session, "dz = (n = 1) (d = (10 / n)) => d").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "dz 0").diagnostics, []);
    assert_eq!(line(&mut session, "dz 5").checks, []);
    // A division in a type's test stays the test's own fault.
    let test = line(&mut session, "type Q: Integer where 100 / self <= 10");
    assert_eq!(test.diagnostics, []);
    assert_eq!(test.checks, []);
}
