use crate::decl::Declarations;
use fipe_base::error::{dcl, lex, syn};

#[test]
fn declaration_causes_select_their_entries() {
    let mut declarations = Declarations::new();
    declarations.module("a", "pub b: Integer").unwrap();
    for (name, source, expected) in [
        ("A", "", &dcl::MODULE_NAME),
        ("a.b", "", &dcl::MODULE_CONFLICT),
        ("m", "f: (x: Integer) -> (x: Integer) -> ()", &dcl::SPOTS),
        ("m", "type V\nimpl V: Zero {}", &dcl::CLAIM_BLOCK),
        (
            "m",
            "##\n\n## - missing: x\nf: (x: U64) -> String",
            &dcl::UNKNOWN_DOC_SPOT,
        ),
        ("m", "x:", &syn::EXPECTED),
        ("m", "x = \"", &lex::UNTERMINATED_QUOTE),
        ("m", "1", &dcl::NOT_DECLARATION),
        ("m", "type resource T {}", &dcl::RESOURCE_FORM),
        ("m", "x = 1\nx = 2", &dcl::DUPLICATE),
        (
            "m",
            "type A { C }\ntype B { C }",
            &dcl::CONSTRUCTOR_COLLISION,
        ),
        ("m", "x = 10ms", &dcl::NOT_YET_CHECKED),
    ] {
        let errors = declarations.module(name, source).unwrap_err();
        assert_eq!(errors[0].reason.entry(), expected, "{errors:?}");
        assert_eq!(errors[0].reason.kind(), expected.kind);
    }
}
