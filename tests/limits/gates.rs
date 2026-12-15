//! Gate proofs, complements and the facts that pass a limit.

use super::*;

#[test]
fn user_tests_and_gates_check_the_meaning_and_entry() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(
            &mut session,
            "type Small: Integer where 0 <= self, self < 10"
        )
        .diagnostics,
        []
    );
    assert_eq!(line(&mut session, "a: Small = 3").diagnostics, []);
    assert_ne!(line(&mut session, "b: Small = 20").diagnostics, []);
    assert_eq!(line(&mut session, "Small 3").diagnostics, []);
    assert_ne!(line(&mut session, "Small 20").diagnostics, []);
    assert_ne!(line(&mut session, "20 | Small").diagnostics, []);
    assert_ne!(line(&mut session, "300 | to<U8>").diagnostics, []);
    assert_eq!(line(&mut session, "300 | try<U8>").diagnostics, []);
    assert_eq!(line(&mut session, "U8 2.0").diagnostics, []);
    assert_ne!(line(&mut session, "U8 2.5").diagnostics, []);
}

#[test]
fn a_test_is_typed_against_the_bindings_of_its_unit_above_it() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let report = line(
        &mut session,
        "pos: Integer -> String = x => \"s\"\n\
         type P: Integer where pos self",
    );
    assert_ne!(report.diagnostics, [], "a test is a Bool");
    let report = line(
        &mut session,
        "pos: Integer -> Bool = x => x > 0\n\
         type P: Integer where pos self\n\
         p: P = 3",
    );
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
}

#[test]
fn intersections_unions_and_negations_use_one_meaning() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Small: Integer where self < 10",
        "type Positive: Integer where 0 < self",
        "a: Small & Positive = 3",
        "b: Small | Positive = 20",
        "c: !Small = 20",
        "type Large: Integer & !Small",
        "type Handy: Small | Positive",
        "h: Handy = 20",
        "d: Large = 20",
    ] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
        assert_eq!(report.checks, [], "{text}: {:?}", report.checks);
    }
    assert_ne!(
        line(&mut session, "e: Small & Positive = 20").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "f: !Small = 3").diagnostics, []);
}

#[test]
fn gates_cover_with_their_declared_complement_and_keep_passed_names() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["is_prime = n => n > 1", "type Prime: Integer where is_prime self", "type NonPrime: Integer & !Prime", "kind = n => n | { Prime p => \"prime\", NonPrime q => \"other\" }", "classify = n => n | { Prime p => \"prime\", U8 b => \"small\", _ => \"big\" }"] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
    // The named test ran at compile time and proved the entry.
    let report = line(&mut session, "p: Prime = 7");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks, []);
    assert_eq!(report.settled.len(), 1);
    assert_eq!(report.settled[0].check.name, "Prime");
    assert_ne!(
        line(&mut session, "type Loop: Integer where (Loop self) == self")
            .diagnostics,
        []
    );
    assert_ne!(
        line(
            &mut session,
            "type Loop: Integer where (to<Loop> self) == self"
        )
        .diagnostics,
        []
    );
    assert_ne!(
        line(&mut session, "type Odd where self % 2 == 1").diagnostics,
        []
    );
}

#[test]
fn union_proof_requires_the_values_meaning() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    let report = line(&mut session, "id: U8 | String = 300");
    assert_ne!(report.diagnostics, []);
}

#[test]
fn function_arguments_with_limits_are_proved_at_the_variable() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in ["f: U8 -> U8 = n => n", "apply = g x => g x"] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    // At `apply`'s variable `f`'s parameter U8 meets 300: refuted.
    let report = line(&mut session, "y = apply f 300");
    assert!(
        format!("{:?}", report.diagnostics).contains("refuted entry"),
        "{:?}",
        report.diagnostics
    );
    let report = line(&mut session, "y = apply f 3");
    assert_eq!(report.diagnostics, []);
    assert_eq!(report.checks, []);
}

#[test]
fn signed_type_cycles_are_check_errors() {
    for text in [
        "type S: !S",
        "type S: Integer | !S",
        "type A: !B\ntype B: !A",
    ] {
        let mut session =
            fipe::session::Session::new(fipe::decl::Declarations::new());
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn complementary_gates_cannot_have_extra_limits() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Small: Integer where self < 10",
        "type Other: U8 & !Small",
        "type Large: Integer & !Small where self > 100",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, []);
    }
    for text in [
        "kind = n => n | { Small p => 1, Other q => 2 }",
        "kind = n => n | { Small p => 1, Large q => 2 }",
    ] {
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn gate_coverage_reads_nested_and_multiple_patterns() {
    for text in [
        "k = Small p y => 1",
        "k = (Small p, y) => 1",
        "k = m => m | { Just (Small p) => 1, Nothing => 0 }",
    ] {
        let mut session =
            fipe::session::Session::new(fipe::decl::Declarations::new());
        assert_eq!(
            line(&mut session, "type Small: Integer where self < 10")
                .diagnostics,
            []
        );
        assert_ne!(line(&mut session, text).diagnostics, [], "{text}");
    }
}

#[test]
fn fact_names_contain_only_passed_tests() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations.module("cli", "pub port: Integer").unwrap();
    let mut session = fipe::session::Session::new(declarations);
    assert_eq!(line(&mut session, "use cli").diagnostics, []);
    assert_eq!(
        line(&mut session, "x: Init & Integer = cli.port").diagnostics,
        []
    );
    let report = line(&mut session, "x");
    let fipe::ast::Entry::Line(id) = report.module.unwrap().entries[0] else {
        panic!()
    };
    assert_eq!(report.typed.unwrap().known(id).unwrap().names, []);
}

#[test]
fn gate_bindings_test_before_narrowing() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    assert_eq!(
        line(&mut session, "type Small: Integer where self <= 9").diagnostics,
        []
    );
    assert_ne!(line(&mut session, "Small z = 50").diagnostics, []);
}

#[test]
fn a_limited_type_over_a_packed_base_narrows_it() {
    let mut session =
        fipe::session::Session::new(fipe::decl::Declarations::new());
    for text in [
        "type Shape where self.area: F64",
        "type C: Shape { r: F64 }",
        "impl C: Shape { area = self => self.r }",
        "type Named: Shape where 0.0 < self.area",
        "type Pos: Integer where self > 0",
        "type PosS: Pos | String",
        "type Key: Eq & Show",
        "type Key2: Key where True",
    ] {
        assert_eq!(line(&mut session, text).diagnostics, [], "{text}");
    }
    // The value packs as the base and the type's test is entered: the
    // compile phase dispatches `area` on the packed value and proves it.
    let report = line(&mut session, "nn: Named = C 1.0");
    assert_eq!(report.diagnostics, [], "{:?}", report.diagnostics);
    assert!(
        report
            .settled
            .iter()
            .any(|settled| settled.check.name == "Named"),
        "{:?}",
        report.settled
    );
    assert_ne!(line(&mut session, "zero: Named = C 0.0").diagnostics, []);
    let packed = line(&mut session, "s: Shape = C 1.0");
    assert_eq!(packed.diagnostics, []);
    let again = line(&mut session, "n2: Named = s");
    assert_eq!(again.diagnostics, [], "{:?}", again.diagnostics);
    assert_ne!(line(&mut session, "bad: Named = 1").diagnostics, []);
    // A literal at a named `A | B` takes its default meaning.
    for text in ["pp: PosS = 5", "r: PosS = \"a\"", "k: Key2 = 5"] {
        let report = line(&mut session, text);
        assert_eq!(report.diagnostics, [], "{text}: {:?}", report.diagnostics);
    }
}
