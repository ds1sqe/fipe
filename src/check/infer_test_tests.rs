use crate::hir::origin::Origin;

const HEADER: &str = "pub type Tagged<T>: Integer where self < 10\npub type M<T> { pub token: T }\nimpl M { op: Tagged<T> -> (self: Self) -> Integer }\n";
const MAIN: &str = "use methods\nget = m => m.op\nf = get (methods.M 7)\nf 3\n";

#[test]
fn invalid_declared_row_input_test_is_a_check_error() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("methods", &HEADER.replace("self < 10", "self + True"))
        .unwrap();
    let module = crate::parse::parse(crate::lex::lex(MAIN)).unwrap();
    let errors = crate::check::check(
        &module,
        &declarations,
        &[],
        crate::check::Options::default(),
    )
    .unwrap_err();
    assert!(errors.iter().any(|error| matches!(error,
        crate::check::Error::Type(crate::typed::diagnostic::Error { reason: crate::typed::diagnostic::Reason::DeclarationValue { name, origin, .. }, .. })
        if name == "Tagged" && *origin == Origin::Host("methods".into()))));
}
