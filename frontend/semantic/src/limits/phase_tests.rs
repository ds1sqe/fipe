#[test]
fn intermediate_and_outer_member_defaults_are_not_pure() {
    let mut declarations = crate::decl::Declarations::new();
    declarations.module("probe", "pub echo: Integer -> Integer\npub type B { pub n: Integer }\npub type A { pub seed: Integer }\nimpl A { pub step: (self: Self) -> (n: Integer = (echo 7)) -> B = self n => B n }").expect("Host source");
    for source in [
        "use probe\n(probe.A 0).step.n",
        "use probe\n(probe.A 0).step",
    ] {
        let module =
            crate::parse::parse(crate::lex::lex(source)).expect("module");
        let resolved = crate::resolve::resolve(&module, &declarations, &[])
            .expect("resolved");
        let (typed, errors) =
            crate::infer::infer_partial(&module, &resolved, &declarations, &[]);
        assert!(errors.is_empty(), "{errors:?}");
        let crate::ast::Entry::Line(value) =
            module.entries.last().expect("last expression")
        else {
            panic!("expression")
        };
        assert!(
            !typed.known(*value).expect("checked value").pure,
            "an effectful omitted default must not be compile-pure"
        );
    }
}
