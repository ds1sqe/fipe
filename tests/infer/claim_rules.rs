use super::{errors, module, ty};
use fipe::{
    decl::Declarations,
    infer::{infer, Reason},
    resolve::resolve,
};
use std::fmt::Write as _;

#[test]
fn supplied_receiver_matches_the_claim() {
    for source in [
        "pub type Bad\nimpl Bad: Zero { zero: (self: Self) -> Self }",
        "pub type Bad\nimpl Bad: Len { len: Natural }",
    ] {
        assert!(Declarations::new().commands(source).is_err(), "{source}");
    }
}

#[test]
fn opaque_claims_supply_every_member() {
    for claim in ["Eq", "Ord", "Show", "Default"] {
        assert!(
            Declarations::new()
                .commands(&format!("pub type T\nimpl T: {claim} {{}}"))
                .is_err(),
            "{claim}"
        );
    }
}

/// Whether a source fails with a limit error whose message holds `text`.
fn limit_error(source: &str, text: &str) -> bool {
    super::run(source).1.is_err_and(|errors| {
        errors.iter().any(|e| {
            matches!(&e.reason, Reason::Limit { message } if message.contains(text))
        })
    })
}

#[test]
fn member_limits_are_met_only_when_proved() {
    // A member parameter narrower than the claim's is not proved; one
    // wider, or the same, is.
    for annotation in ["Vec<U8>", "Maybe<U8>", "(Integer -> U8)"] {
        let required = annotation.replace("U8", "Integer");
        let source = format!("type C: Add<{required}> {{ x: Integer }}\nimpl C: Add<{required}> {{ add: {annotation} -> Self -> Self = k self => self }}");
        assert!(limit_error(&source, "unproved function entry"), "{source}");
        let source = format!("type C: Add<{annotation}> {{ x: Integer }}\nimpl C: Add<{annotation}> {{ add: {required} -> Self -> Self = k self => self }}");
        let typed = super::run(&source).1;
        assert!(typed.is_ok_and(|t| t.checks.is_empty()), "{source}");
    }
    // `len` is refuted by its body: -1 is not Natural.
    assert!(limit_error(
        "type A: Len { x: F64 }\nimpl A: Len { len = self => -1 }",
        "refuted entry"
    ));
    let typed = super::run(
        "type A: Len { n: Natural }\nimpl A: Len { len = self => self.n }",
    )
    .1
    .unwrap();
    assert_eq!(typed.checks, []);
}

#[test]
fn written_combination_is_met_by_its_parts() {
    assert_eq!(
        ty("type Key: Eq & Show\nkf: Key a => a -> Bool = p => p == p\nkf 1"),
        "Bool"
    );
}

#[test]
fn packing_preserves_outer_literal_variables() {
    let source = "g: Show -> String = s => s.show\nh = n => g (n + 1)";
    assert_eq!(ty(&format!("{source}\nh 2.5")), "String");
    assert!(ty(source).contains("-> String"));
}

fn with_files(
    source: &str,
    files: &[(&str, &str)],
) -> Result<fipe::typed::Typed, Vec<fipe::infer::Error>> {
    let files: Vec<_> = files
        .iter()
        .map(|(name, text)| ((*name).into(), module(text)))
        .collect();
    let parsed = module(source);
    let declarations = Declarations::new();
    let resolved = resolve(&parsed, &declarations, &files).unwrap();
    infer(&parsed, &resolved, &declarations, &files)
}

#[test]
fn and_10_claim_members_share_the_types_visibility() {
    let library = "pub type V: Add & From<Integer> & From<String> { pub x: Integer }\nimpl V: Add { add = o self => self }\nimpl V: From<Integer> { pub from = n => Self n }\nimpl V: From<String> { from = s => Self 0 }\npub v = V 1";
    for expression in ["lib.v + lib.v", "lib.v.add lib.v", "\"a\" | to<lib.V>"]
    {
        let source = format!("use lib\n{expression}");
        assert!(with_files(&source, &[("lib", library)]).is_ok(), "{source}");
    }
}

#[test]
fn cyclic_base_is_rejected() {
    assert_ne!(errors("type A: A"), []);
    assert_ne!(
        errors(
            "type A: B where self.a: Integer\ntype B: A where self.b: Integer"
        ),
        []
    );
    assert_ne!(errors("type A: B\ntype B: A"), []);
}

#[test]
fn extra_claim_arguments_are_rejected() {
    assert_ne!(errors("type E: Eq<E, E> { x: F64 }"), []);
    assert_ne!(errors("type A: Add<A, A, A> { x: F64 }\nimpl A: Add<A, A, A> { add = o self => self }"), []);
}

#[test]
fn prefix_names_a_limit_and_an_occurring_variable() {
    for source in [
        "fi: Integer a => a -> a = p => p",
        "fc: Eq a => b -> b = p => p",
    ] {
        assert_ne!(errors(source), [], "{source}");
    }
}

#[test]
fn listed_member_conflicts_fail_at_the_type() {
    let found = with_files(
        "use za zb\ntype V: za.Zero & zb.Zero { x: F64 }",
        &[
            ("za", "pub type Zero where Self.zero: Self"),
            ("zb", "pub type Zero where Self.zero: Integer"),
        ],
    )
    .unwrap_err();
    assert!(found.iter().any(|e| matches!(&e.reason, Reason::ClaimBlock { problem, .. } if problem.contains("conflict"))), "{found:?}");
}

#[test]
fn supplied_target_must_exist() {
    assert!(Declarations::new()
        .commands("impl Nope: Show { show: (self: Self) -> String }")
        .is_err());
}

#[test]
fn defaults_follow_the_table() {
    for source in [
        "type D: Default { s: String }",
        "type D: Default { p: ParseError }",
    ] {
        assert_ne!(errors(source), [], "{source}");
    }
}

#[test]
fn member_limit_chain_does_not_expand_twice() {
    let mut source = String::from("type C0 where self.m0: Integer\n");
    for i in 1..=24 {
        writeln!(source, "type C{i}: C{} where self.m{i}: Integer", i - 1)
            .unwrap();
    }
    source.push_str("f: C24 a => a -> a = p => p");
    assert!(ty(&source).contains("C24"));
}

#[test]
fn imported_field_keeps_its_type() {
    let parsed = module("use shape\nshape.b.p");
    let files = [
        ("geo", "pub type Pt { pub x: I64 }"),
        (
            "shape",
            "use geo\npub type Box { pub p: geo.Pt }\npub b = Box (geo.Pt 1)",
        ),
    ];
    let typed = with_files("use shape\nshape.b.p", &files).unwrap();
    let fipe::ast::Entry::Line(id) = parsed.entries.last().unwrap() else {
        panic!()
    };
    assert_eq!(typed.expr(*id).unwrap().to_string(), "Pt");
}

#[test]
fn inferred_type_depth_is_bounded() {
    let mut source = String::from("x0 = Just 1\n");
    for i in 1..=100 {
        writeln!(source, "x{i} = Just x{}", i - 1).unwrap();
    }
    assert!(super::run(&source).1.is_err());
}

#[test]
fn implied_literal_is_not_printed_again() {
    assert_eq!(
        ty("k: Number a => a -> a = p => p + 1\nf = k"),
        "Number a => a -> a"
    );
}

#[test]
fn derived_equality_accepts_an_inherited_parameter_bound() {
    let source =
        "type Box<T: Ord>: Eq { values: [T; 1] }\n(Box [1]) == (Box [1])";
    assert_eq!(ty(source), "Bool");
}

#[test]
fn self_as_a_base_is_a_cyclic_base() {
    for source in [
        "type V: Self\ntype R { v: Maybe<V> }\nR Nothing",
        "type V: Self where 0 < self\nf: Maybe<V> -> Integer = x => 1\nf Nothing",
        "type V: Self & Integer\nf: Maybe<V> -> Integer = x => 1\nf Nothing",
        "type V: !Self\nf: Maybe<V> -> Integer = x => 1\nf Nothing",
        "type V<T>: Self\nf: Maybe<V<Integer>> -> Integer = x => 1\nf Nothing",
        "type A: Self\ntype B: A where 0 < self\nx: Maybe<B> = Nothing",
    ] {
        let errors = super::errors(source);
        assert!(
            errors.iter().any(|e| matches!(
                &e.reason,
                Reason::ClaimBlock { problem, .. } if problem == "has a cyclic base"
            )),
            "{source}: {errors:?}"
        );
    }
    // Behind type arguments `Self` is no part of the base.
    super::run("type V: Vec<Self> where 0 < self.len\nx: V = [1, 2]\nx")
        .1
        .unwrap();
}

/// Texts that `fipe check` did not end on. Each ends with a message.
#[test]
fn a_cyclic_base_ends_however_often_it_names_a_type() {
    for source in [
        "type V: V | V\nx: V = 1",
        "type V: V & V where 0 < self.len\nh: V -> V = x => x\n1",
        "type B: B & B where 0 < self.len\nz = B 1",
        "type B: B | B | Self where 0 < 1\ny: Maybe<B> = Nothing",
        "type A: B | B\ntype B: A\nx: A = 1",
        "type A<T>: Integer & A | A<Integer> & Integer\n1",
        "type A<T>: !Self | Integer | Integer where self.get: Self\ntype V: U8\ng: Vec<V> -> Integer = x => 1\ng []",
        "type A: !Self where self.get: Self\ntype V: V\ntype B: A\nx: B = 1",
    ] {
        assert!(cyclic(&super::errors(source)), "{source}");
    }
}

fn cyclic(errors: &[fipe::infer::Error]) -> bool {
    errors.iter().any(|e| {
        matches!(
            &e.reason,
            Reason::ClaimBlock { problem, .. } if problem == "has a cyclic base"
        )
    })
}

#[test]
fn a_member_limit_behind_not_is_refused_in_the_types_own_base() {
    for source in [
        "type B: Maybe<!B> where self.get: Self\nk: B -> Integer = x => x + 1\n1",
        "type B: Vec<!B> where Self.zero: Self\nx: Maybe<B> = Nothing",
        "type B: Maybe<!C> where self.get: Self\ntype C: Maybe<!B> where self.get: Self\n1",
    ] {
        let errors = super::errors(source);
        assert!(
            errors.iter().any(|e| matches!(e.reason, Reason::Limit { .. })),
            "{source}: {errors:?}"
        );
    }
}

#[test]
fn a_cyclic_base_leaves_the_other_messages() {
    let errors = super::errors("type V: V\ny: Integer = True && True");
    assert!(cyclic(&errors), "{errors:?}");
    assert!(
        errors
            .iter()
            .any(|e| matches!(e.reason, Reason::Mismatch { .. })),
        "{errors:?}"
    );
}

#[test]
fn a_used_files_cyclic_base_ends() {
    let errors =
        with_files("use lib\nx: lib.V = 1", &[("lib", "pub type V: V | V")])
            .unwrap_err();
    assert!(!errors.is_empty());
}

#[test]
fn a_host_type_with_a_cyclic_base_is_refused() {
    for source in [
        "pub type V: Self",
        "pub type V: Self where 0 < self",
        "pub type A: Self\npub type B: A",
        "pub type A: B\npub type B: A & Self",
        "pub type V: V | V",
        "pub type A: B | B\npub type B: A",
    ] {
        let mut declarations = Declarations::new();
        let errors = declarations.module("m", source).unwrap_err();
        let messages: Vec<_> =
            errors.iter().map(|e| e.diagnostic(source).1).collect();
        assert!(
            messages.iter().any(|m| m.contains("has a cyclic base")),
            "{source}: {messages:?}"
        );
    }
}

fn too_large(errors: &[fipe::infer::Error]) -> Vec<String> {
    errors
        .iter()
        .filter_map(|e| match &e.reason {
            Reason::ClaimBlock { claim, problem, .. }
                if problem.starts_with("has a base too large") =>
            {
                Some(claim.to_string())
            }
            _ => None,
        })
        .collect()
}

/// A base of `names` names, all written out.
fn flat(name: &str, names: usize) -> String {
    let base = vec!["Integer"; names].join(" & ");
    format!("type {name}: {base} where 0 < self\n")
}

/// One line for each number.
fn lines(count: usize, line: impl Fn(usize) -> String) -> String {
    let lines: Vec<_> = (0..count).map(line).collect();
    lines.join("\n") + "\n"
}

/// A chain of types, each naming the next twice: 12,261 names in all.
fn doubling(name: &str) -> String {
    (0..11).fold(
        format!("type {name}11: Integer where 0 < self\n"),
        |text, i| {
            format!("{text}type {name}{i}: {name}{0} & {name}{0}\n", i + 1)
        },
    )
}

#[test]
fn one_base_has_at_most_16384_names() {
    super::run(&format!("{}1", flat("A", 16_384))).1.unwrap();
    assert_eq!(
        too_large(&super::errors(&format!("{}1", flat("A", 16_385)))),
        ["A"]
    );
    // An argument counts as often as its parameter stands in the base.
    let twice = |names| {
        let base = vec!["Integer"; names].join(" & ");
        format!(
            "type P<T>: T & T\ntype V: {base}\ntype W: P<V> where 0 < self\n1"
        )
    };
    super::run(&twice(8_190)).1.unwrap();
    assert_eq!(too_large(&super::errors(&twice(8_191))), ["W"]);
    // The types above it are not told again.
    let above = format!("{}type B: A & A\ntype C: B & A\n1", flat("A", 16_385));
    assert_eq!(too_large(&super::errors(&above)), ["A"]);
}

#[test]
fn all_bases_have_at_most_262144_names() {
    let chains: String = (0..21).map(|i| doubling(&format!("C{i}V"))).collect();
    let with = |names| format!("{chains}{}1", flat("A", names));
    super::run(&with(262_144 - 21 * 12_261)).1.unwrap();
    let over = with(262_145 - 21 * 12_261);
    assert_eq!(too_large(&super::errors(&over)), ["A"]);
    // One message, however many types are past the limit.
    let more = format!("{}{over}", doubling("B"));
    assert_eq!(too_large(&super::errors(&more)).len(), 1);
}

/// Right programs: no base in them is large.
#[test]
fn many_types_over_one_another_are_accepted() {
    let chain =
        lines(181, |i| format!("type A{i}: A{} where {i} < self", i + 1));
    let source =
        format!("{chain}type A181: Integer where self < 999\nx: A0 = 500");
    super::run(&source).1.unwrap();
    let over = lines(33, |i| format!("type U{i}: B where self < {}", i + 100));
    super::run(&format!("{}{over}x: U3 = 5", flat("B", 500)))
        .1
        .unwrap();
}

/// Each type names the one before twice, so each doubles what is read.
#[test]
fn a_doubling_chain_ends() {
    for form in ["{} & {}", "{} | {}", "{} & !{}", "{} | !{}", "!{} & !{}"] {
        for types in [10, 20, 40] {
            let mut lines: Vec<_> = (0..types)
                .map(|i| {
                    let base = form.replace("{}", &format!("A{}", i + 1));
                    format!("type A{i}: {base}")
                })
                .collect();
            lines.push(format!("type A{types}: Integer where 0 < self"));
            lines.push(String::from("z = A0 1\n1"));
            let source = lines.join("\n");
            let (_, typed) = super::run(&source);
            let refused = typed.err().map_or_else(Vec::new, |e| too_large(&e));
            assert_eq!(!refused.is_empty(), types > 10, "{source}");
        }
    }
}

#[test]
fn a_host_type_with_a_base_too_large_is_refused() {
    let mut declarations = Declarations::new();
    let source = format!("pub {}", flat("A", 16_385));
    let errors = declarations.module("m", &source).unwrap_err();
    assert!(errors
        .iter()
        .any(|e| e.diagnostic(&source).1.contains("has a base too large")));
}

/// A used file's types count in the check that uses it, once.
#[test]
fn a_used_file_counts_toward_the_limits() {
    let chains = |name: &str, count| -> String {
        (0..count)
            .map(|i| doubling(&format!("{name}{i}V")))
            .collect::<String>()
            .replace("type", "pub type")
    };
    let (half, more) = (chains("C", 12), chains("D", 12));
    with_files("use a\n1", &[("a", &half)]).unwrap();
    let source = format!("use a\n{}1", more.replace("pub ", ""));
    let errors = with_files(&source, &[("a", &half)]).unwrap_err();
    assert_eq!(too_large(&errors).len(), 1);
    // Two files that do not know each other: the script names the file.
    let files: [(&str, &str); 2] = [("a", &half), ("b", &more)];
    let errors = with_files("use a\nuse b\n1", &files).unwrap_err();
    let named = too_large(&errors);
    assert!(named[0].starts_with("b.D"), "{named:?}");
    // And of one file that is too large alone.
    let large = format!("pub {}", flat("A", 16_385));
    let errors = with_files("use a\n1", &[("a", &large)]).unwrap_err();
    assert!(too_large(&errors).contains(&"a.A".into()));
}

/// `fipe check` read the base of a field's or a spot's type once for each
/// way to a name.
#[test]
fn a_host_signature_over_a_doubling_chain_ends() {
    let chain = lines(40, |i| format!("pub type V{i}: V{0} & V{0}", i + 1));
    for (types, uses) in [
        (String::from("pub type V0: V0 & V0\n"), "pub f: V0 -> V0"),
        (
            String::from("pub type V0: V0 & V0\n"),
            "pub type R { pub v: V0, pub b: Bool }",
        ),
        (
            format!("{chain}pub type V40: Integer where 0 < self\n"),
            "pub f: V0 -> V0",
        ),
    ] {
        let source = format!("{types}{uses}");
        Declarations::new().module("m", &source).unwrap_err();
    }
}

/// The test of a refused type goes with its base.
#[test]
fn a_refused_type_keeps_no_test() {
    let errors = super::errors("type V: V | V where 0 < self\n1");
    assert!(cyclic(&errors) && errors.len() == 1, "{errors:?}");
}

/// A parameter that an argument takes is no written variable.
#[test]
fn a_base_that_is_a_parameter_has_the_arguments_meaning() {
    super::run("type A<T>: T where True\nx: A<Integer> = 5\nx + 1")
        .1
        .unwrap();
}

/// A base that names no type is a variable; the type is not expanded to it.
#[test]
fn a_host_base_that_names_no_type_ends() {
    let mut declarations = Declarations::new();
    declarations.module("m", "pub type V: T").unwrap();
    let parsed = module("use m.V\ny: Maybe<V> = Nothing\ny");
    let resolved = resolve(&parsed, &declarations, &[]).unwrap();
    infer(&parsed, &resolved, &declarations, &[]).unwrap();
}

/// A base can name a type of a module declared before, and counts with it.
#[test]
fn a_host_base_counts_the_types_it_names_in_other_modules() {
    let mut declarations = Declarations::new();
    declarations
        .module("a", &format!("pub {}", flat("A", 10_000)))
        .unwrap();
    let source = "use a.A\npub type B: A & A where 0 < self";
    let errors = declarations.module("b", source).unwrap_err();
    let messages: Vec<_> =
        errors.iter().map(|e| e.diagnostic(source).1).collect();
    assert!(
        messages.iter().any(|m| m.contains("has a base too large")),
        "{messages:?}"
    );
    let source = "pub type C: C | C";
    let errors = declarations.module("c", source).unwrap_err();
    let messages: Vec<_> =
        errors.iter().map(|e| e.diagnostic(source).1).collect();
    assert!(
        messages
            .iter()
            .any(|m| m.contains("claim c.C has a cyclic base")),
        "{messages:?}"
    );
}

/// Two types of one name are two types.
#[test]
fn a_type_over_another_modules_type_of_one_name_is_no_cycle() {
    let library = "pub type V: Integer where 0 < self\npub type Base: Integer where self < 100\npub type Age: Base where 1 < self";
    for source in [
        "use lib\ntype V: lib.V where self < 10\nx: V = 5",
        "use lib.V as W\ntype V: W where self < 10\nx: V = 5",
        "use lib\ntype Base: lib.Age where 0 < self\nx: Base = 5",
    ] {
        let found = with_files(source, &[("lib", library)]);
        assert!(found.is_ok(), "{source}: {found:?}");
    }
    let files = [
        ("lib2", "pub type P: Integer where 0 < self\npub type Q: Integer where self < 100"),
        ("lib3", "use lib2\npub type Q: lib2.P where self < 50"),
    ];
    let source = "use lib2\nuse lib3\ntype P: lib3.Q where self < 20\nx: P = 5";
    let found = with_files(source, &files);
    assert!(found.is_ok(), "{found:?}");
    // The Prelude's name.
    super::run("type U8: Integer where 0 < self\nx: U8 = 300")
        .1
        .unwrap();
}

#[test]
fn a_used_files_cycle_is_found() {
    let found = with_files(
        "use lib\nx: lib.A = 1",
        &[("lib", "pub type A: B\npub type B: A")],
    )
    .unwrap_err();
    assert!(!found.is_empty());
}

/// Each type of a cycle, and one over it, is told as cyclic.
#[test]
fn every_type_that_reaches_a_cycle_is_told() {
    let errors = super::errors(
        "type A: B where 0 < self\ntype B: A where 0 < self\ntype C: A where 0 < self",
    );
    let cyclic = errors.iter().filter(|e| cyclic(std::slice::from_ref(e)));
    assert_eq!((cyclic.count(), errors.len()), (3, 3), "{errors:?}");
}

#[test]
fn host_modules_of_one_name_are_two_modules() {
    let mut declarations = Declarations::new();
    declarations
        .module("a", "pub type V: Integer where 0 < self")
        .unwrap();
    declarations
        .module("b", "use a\npub type V: a.V where self < 10")
        .unwrap();
    let files = [("a2".into(), module("pub type V: Integer where 1 < self"))];
    let parsed = module(
        "use b\nuse a2\ntype V: b.V where 2 < self\ntype W: a2.V\nx: V = 5",
    );
    let resolved = resolve(&parsed, &declarations, &files).unwrap();
    let errors = infer(&parsed, &resolved, &declarations, &files)
        .err()
        .unwrap_or_default();
    assert!(!cyclic(&errors), "{errors:?}");
}

#[test]
fn a_long_chain_is_refused() {
    for types in [64, 65, 130, 1_000] {
        let mut lines: Vec<_> = (0..types)
            .map(|i| format!("type A{i}: A{} & A{}", i + 1, i + 1))
            .collect();
        lines.push(format!("type A{types}: Integer where 0 < self"));
        lines.push(String::from("1"));
        let errors = super::errors(&lines.join("\n"));
        assert!(!too_large(&errors).is_empty(), "{types}");
    }
}

/// A claim at the end of a doubling chain is read once for each type.
#[test]
fn a_doubling_chain_over_a_claim_ends() {
    let mut lines: Vec<_> = (0..11)
        .map(|i| format!("type A{i}: A{} & A{}", i + 1, i + 1))
        .collect();
    lines.push(String::from("type A11: Eq\nx: A0 = 1"));
    assert!(too_large(&super::errors(&lines.join("\n"))).is_empty());
}
