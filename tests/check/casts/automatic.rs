//! Automatic packed claims and their conversion arguments.

use super::*;

fn automatic_packed_claim_check_generic_key(marked: bool) {
    let resource = "pub type Key: Eq\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool }\npub type resource Rd<T>\npub integer: Rd<Integer>\npub text: Rd<String>\npub choose: () -> Bool\nimpl Rd<a>: Key { eq: Self -> (self: Self) -> Bool }";
    let source = "use csv\nsame: Eq a => a -> a -> Bool = lhs rhs => lhs == rhs\nx: csv.Key = csv.integer\ny: csv.Key = csv.text\nsame x y";
    let header = if marked {
        resource.to_string()
    } else {
        resource.replacen("resource ", "", 1)
    };
    let mut declarations = Declarations::new();
    declarations.module("csv", &header).unwrap();
    let module = parse(lex(source)).unwrap();
    let checked = checker::check(
        &module,
        &declarations,
        &[],
        checker::Options::default(),
    );
    assert!(checked.is_ok(), "{header}: {checked:?}");
}

#[test]
fn automatic_packed_claim_keeps_generic_resource_key_unambiguous() {
    automatic_packed_claim_check_generic_key(true);
}

#[test]
fn automatic_packed_claim_keeps_generic_opaque_key_unambiguous() {
    automatic_packed_claim_check_generic_key(false);
}

#[test]
fn automatic_packed_claim_preserves_inherited_and_receiver_only_members() {
    for (header, source) in [
        ("pub type Key: Eq\npub value: Key", "use csv\nsame: Eq a => a -> a -> Bool = x y => x == y\nsame csv.value csv.value"),
        ("pub type Base: Eq\npub type Key: Base\nimpl Key: Eq { eq: Self -> (self: Self) -> Bool }\npub value: Key", "use csv\nsame: Eq a => a -> a -> Bool = x y => x == y\nsame csv.value csv.value"),
        ("pub type Key: Show\nimpl Key: Show { show: (self: Self) -> String }\npub value: Key", "use csv\nrender: Show a => a -> String = x => show x\nrender csv.value"),
    ] {
        let mut declarations = Declarations::new();
        declarations.module("csv", header).unwrap();
        let module = parse(lex(source)).unwrap();
        let checked = checker::check(&module, &declarations, &[], checker::Options::default());
        assert!(checked.is_ok(), "{header}\n{source}: {checked:?}");
    }
}

#[test]
fn automatic_packed_claim_preserves_distinct_conversion_arguments() {
    let prefix = "type P: From<Integer> & From<String> { n: Integer }\nimpl P: From<Integer> { from: Integer -> Self = n => Self n }\nimpl P: From<String> { from: String -> Self = s => Self 0 }\n";
    let source = format!("{prefix}(1 | to<P>, \"x\" | to<P>)");
    let module = parse(lex(&source)).unwrap();
    assert!(checker::check(
        &module,
        &Declarations::new(),
        &[],
        checker::Options::default()
    )
    .is_ok());
    for call in ["P.from True", "bad = x => P.from x"] {
        let source = format!("{prefix}{call}");
        let module = parse(lex(&source)).unwrap();
        let errors = checker::check(
            &module,
            &Declarations::new(),
            &[],
            checker::Options::default(),
        )
        .unwrap_err();
        assert!(errors.iter().any(|error| matches!(error, checker::Error::Type(error) if matches!(&error.reason, fipe::infer::Reason::Conversion { .. }))), "{source}: {errors:?}");
    }
}
