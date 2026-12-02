use crate::{check, decl::Declarations, hir::Ingress, lex::lex, parse::parse};

fn classify(source: &str, extra: &str) -> Ingress {
    let mut declarations = Declarations::new();
    declarations.module("api", extra).unwrap();
    let checked = check::check(
        &parse(lex(source)).unwrap(),
        &declarations,
        &[],
        check::Options::default(),
    )
    .unwrap();
    checked.assessment.expect("resource header").ingress
}

#[test]
fn value_ingress_needs_its_original_contract() {
    let header = "pub type resource Table\npub get: () -> Eq\npub number: () -> Integer\npub generic: () -> a\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }";
    for (source, mode) in [
        ("1 + 2", Ingress::Ordinary),
        ("use api\napi.number ()", Ingress::Ordinary),
        ("use api\nx = api.get ()\n7", Ingress::Unknown),
        ("f = x => x\nf", Ingress::Unknown),
        ("use api\nx: Integer = api.generic ()\nx", Ingress::Unknown),
        (
            "f: (Integer -> Integer) -> Integer = cb => cb 0\nf",
            Ingress::Unknown,
        ),
    ] {
        assert_eq!(classify(source, header), mode, "{source}");
    }
}
fn classify_time(source: &str, extra: &str) -> Ingress {
    let mut declarations = Declarations::new();
    for &(name, text) in crate::library::time::DECLARATIONS {
        declarations.module(name, text).unwrap();
    }
    declarations.module("api", extra).unwrap();
    let checked = check::check(
        &parse(lex(source)).unwrap(),
        &declarations,
        &[],
        check::Options::default(),
    )
    .unwrap();
    checked.assessment.expect("resource header").ingress
}

#[test]
fn closed_resource_positions_are_carried_and_open_ones_stay_unknown() {
    let header = "use time_types.[Instant, Error]\npub type Box<T> { pub value: T }\npub boxed: () -> Box<Result<Instant, Error>>\npub later: () -> ((() -> Instant) * Integer)\npub generic: () -> a\npub callback: (Instant -> Integer) -> Integer\npub number: () -> Integer";
    for (source, mode) in [
        ("1 + 2", Ingress::Ordinary),
        ("use api\napi.number ()", Ingress::Ordinary),
        (
            "use time_effects\ntime_effects.monotonic_now ()",
            Ingress::Carried,
        ),
        (
            "f: time_types.Instant -> Integer = _ => 1\n1",
            Ingress::Carried,
        ),
        ("use api\napi.boxed ()", Ingress::Carried),
        ("f = x => x\nf", Ingress::Unknown),
        ("use api\napi.later ()", Ingress::Unknown),
        (
            "use api\nx: time_types.Instant = api.generic ()\n7",
            Ingress::Unknown,
        ),
        ("use api\napi.callback (_ => 1)", Ingress::Unknown),
    ] {
        assert_eq!(classify_time(source, header), mode, "{source}");
    }
    // A resource with an impl row can be packed (the P4 hole).
    let packed = "pub type resource Table\npub get: () -> Eq\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }";
    let source = "use api\nx = api.get ()\n7";
    assert_eq!(classify_time(source, packed), Ingress::Unknown);
}

#[test]
fn owned_function_and_resource_results_need_full_pricing() {
    let header = "pub type resource Rd<T>\npub type Envelope<T> { value: T }\npub result: () -> ((() -> Integer) * ())\npub wrapped: Envelope<Rd<Integer>>\npub callback: (Integer -> Integer) -> Integer";
    // Carried is priced in full like Unknown.
    for (source, mode) in [
        ("use api\napi.result ()", Ingress::Unknown),
        ("use api\napi.wrapped", Ingress::Carried),
        ("use api\napi.callback (x => x + 1)", Ingress::Unknown),
    ] {
        assert_eq!(classify(source, header), mode, "{source}");
    }
}
