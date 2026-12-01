use super::*;

#[test]
fn private_prelude_structural_binders_preserve_ordinary_mode() {
    let declarations = Declarations::new();
    let module = &declarations.prelude.module;
    let original = resolve_original_context_catalog(
        module,
        &declarations,
        &Origin::Prelude,
        crate::resolve::sources::SourceContext::raw(&[]),
    );
    assert!(original.is_empty(), "{original:?}");
    let (_, errors) = resolve_original_context_source(
        module,
        &declarations,
        &Origin::Prelude,
        crate::resolve::sources::SourceContext::raw(&[]),
    );
    assert!(
        errors.iter().all(|(_, errors)| errors.is_empty()),
        "{errors:?}"
    );
    assert!(!resolve_declared_catalog(
        module,
        &declarations,
        &Origin::Prelude,
        crate::resolve::sources::SourceContext::raw(&[])
    )
    .is_empty());
}
