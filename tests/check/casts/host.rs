//! Checking host constructors, members and their default bindings.

use super::*;

#[test]
fn resource_host_written_constructor_full_check() {
    // This dependent regression must pass after the separately owned02.09 fix.
    // Inference-only success is not a substitute for public full-check success.
    for header in ["pub type Table", "pub type resource Table"] {
        let mut host = Declarations::new();
        host.commands(&format!("{header}\npub get: Table\npub type Wrap {{ pub value: Table }}\nimpl Wrap {{ () => Self {{ value: get }} }}")).unwrap();
        let source = "f = _ => Wrap ()";
        let module = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
        fipe::check::check(
            &module,
            &host,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap();
    }
}

#[test]
fn host_written_members_keep_binding_reentry_in_one_source() {
    let header="pub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: Integer -> Integer = n => helper n }\npub helper: Integer -> Integer = n => A.f n";
    let mut host = fipe::decl::Declarations::new();
    host.module("probe", header).unwrap();
    let module =
        fipe::parse::parse(fipe::lex::lex("use probe\nprobe.A 0")).unwrap();
    let unit = fipe::check::check(
        &module,
        &host,
        &[],
        fipe::check::Options::default(),
    )
    .unwrap();
    let tables = unit.tables();
    for label in ["f", "helper", "Self"] {
        assert!(
            tables.definitions.iter().any(|d| d.label == label),
            "{label}"
        );
    }
}

#[test]
fn host_written_members_keep_cross_owner_groups_and_default_scope() {
    for header in [
        "pub type A { pub n: Integer }\npub type B { pub n: Integer }\nimpl A { n => Self { n: n }, f: Integer -> Integer = n => B.g n }\nimpl B { g: Integer -> Integer = n => A.f n }",
        "pub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: Integer -> Integer = n => entry n }\npub entry: (seed: Integer) -> (n: Integer = (A.f seed)) -> Integer",
        "pub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: Integer -> Integer = n => entry n }\npub entry: (seed: Integer) -> (n: Integer = seed) -> Integer",
    ] {
        eprintln!("HOST_CASE {header}");
        let mut host=fipe::decl::Declarations::new();host.module("probe",header).unwrap();
        let module=fipe::parse::parse(fipe::lex::lex("use probe\nprobe.A 0")).unwrap();
        fipe::check::check(&module,&host,&[],fipe::check::Options::default()).unwrap_or_else(|errors|panic!("{header}: {errors:?}"));
    }
}

#[test]
fn host_written_defaults_keep_prior_root_and_repeated_instances_separate() {
    for (header,main) in [
        ("pub type A { pub n: Integer }\nimpl A { n => Self { n: n }, factory: Self = Self { n: 2 }, f: () -> Integer = _ => { prior = A.factory.n\nentry 7 } }\npub entry: (seed: Integer) -> (n: Integer = seed) -> Integer", "use probe\nprobe.A.f ()"),
        ("pub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: () -> (Integer * String) = _ => { first: Integer = entry 7\nsecond: String = entry \"word\"\n(first, second) } }\npub entry: (seed: a) -> (n: a = seed) -> a", "use probe\nprobe.A.f ()"),
    ] {
        let mut host=fipe::decl::Declarations::new();host.module("probe",header).unwrap();
        let module=fipe::parse::parse(fipe::lex::lex(main)).unwrap();
        fipe::check::check(&module,&host,&[],fipe::check::Options::default()).unwrap_or_else(|errors|panic!("{header}: {errors:?}"));
    }
}

#[test]
fn host_written_binding_annotations_preserve_qualified_constraints_and_lazy_errors(
) {
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .module("types", "pub type Box { pub n: Integer }")
        .expect("types header");
    declarations.module("probe", "pub good: Integer -> Integer = x => x\npub take: Eq a => a -> a = x => x\npub typed: types.Box -> types.Box = x => x\npub bad: Missing -> Integer = x => 0\npub type A { pub n: Integer }\nimpl A { good_case: Integer -> Integer = n => good n, take_case: Integer -> Integer = n => take n, typed_case: types.Box -> types.Box = x => typed x }\npub type B { pub n: Integer }\nimpl B { bad_case: Integer -> Integer = n => bad n }").expect("declaration header");
    for (source, label) in [
        ("use probe\nprobe.good 7", "good"),
        ("use probe\nprobe.take 7", "take"),
        (
            "use probe\nkeep: types.Box -> types.Box = probe.typed",
            "typed",
        ),
        ("use probe\nprobe.A.good_case 7", "good_case"),
        ("use probe\nprobe.A.take_case 7", "take_case"),
        (
            "use probe\nkeep: types.Box -> types.Box = probe.A.typed_case",
            "typed_case",
        ),
    ] {
        let module = fipe::parse::parse(fipe::lex::lex(source)).expect("main");
        let unit = fipe::check::check(
            &module,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        assert!(
            unit.tables()
                .definitions
                .iter()
                .any(|definition| definition.label == label),
            "checked body {label}"
        );
    }
    let module = fipe::parse::parse(fipe::lex::lex("use probe\nprobe.bad 7"))
        .expect("bad main");
    let errors = fipe::check::check(
        &module,
        &declarations,
        &[],
        fipe::check::Options::default(),
    )
    .expect_err("reached bad annotation");
    assert!(errors.iter().any(|error| matches!(error, fipe::check::Error::Type(error) if matches!(&error.reason, fipe::infer::Reason::DeclarationValue { name, .. } if name == "bad"))), "{errors:?}");
    let module =
        fipe::parse::parse(fipe::lex::lex("use probe\nprobe.B.bad_case 7"))
            .expect("bad group main");
    let errors = fipe::check::check(
        &module,
        &declarations,
        &[],
        fipe::check::Options::default(),
    )
    .expect_err("reached bad annotation through group");
    assert!(errors.iter().any(|error| matches!(error, fipe::check::Error::Type(error) if matches!(&error.reason, fipe::infer::Reason::DeclarationValue { .. }))), "{errors:?}");
}

#[test]
fn host_written_default_owners_accept_callable_recursion_and_member_backedges()
{
    for body in ["helper n", "n", "A.f n"] {
        let header = format!("pub type A {{ pub n: Integer }}\nimpl A {{ f: Integer -> Integer = n => helper n }}\npub helper: Integer -> Integer = n => {body}");
        let mut declarations = fipe::decl::Declarations::new();
        declarations
            .module("probe", &header)
            .expect("recursive source header");
        let module =
            fipe::parse::parse(fipe::lex::lex("use probe\nprobe.A.f 7"))
                .expect("main");
        let unit = fipe::check::check(
            &module,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("callable source {body}: {errors:?}"));
        for label in ["f", "helper"] {
            assert!(unit
                .tables()
                .definitions
                .iter()
                .any(|definition| definition.label == label));
        }
    }
}

#[test]
fn host_written_default_owners_reject_non_callable_binding_cycles() {
    let mut declarations = fipe::decl::Declarations::new();
    declarations
        .module("probe", "pub type A { pub n: Integer }\nimpl A { f: Integer -> Integer = n => bad }\npub bad: Integer = bad")
        .expect("non-callable cycle header");
    for (source, owner) in [
        ("use probe\nprobe.bad", "bad"),
        ("use probe\nprobe.A.f 7", "A"),
    ] {
        let module = fipe::parse::parse(fipe::lex::lex(source)).expect("main");
        let errors = fipe::check::check(
            &module,
            &declarations,
            &[],
            fipe::check::Options::default(),
        )
        .expect_err("eager non-callable binding cycle remains refused");
        assert!(errors.iter().any(|error| matches!(error, fipe::check::Error::Type(error) if matches!(&error.reason, fipe::infer::Reason::DeclarationValue { name, .. } if name == owner))), "{source}: {errors:?}");
    }
}
