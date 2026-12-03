use super::*;
use crate::{decl::Declarations, resolve::resolve_declared_source};

#[test]
fn declared_documentation_keeps_its_namespace_and_own_field_scope() {
    let source = "## Module [`apply`].\n\n## [`Self`] [`Self.hidden`]\npub type Box { hidden: I64 }\n## [`Box`] [`apply`] [`missing`]\npub apply: I64 -> I64\nimpl Box {\n## [`Self.hidden`] [`apply`]\npub get: (self: Self) -> I64,\n}";
    let mut declarations = Declarations::new();
    declarations.module("api", source).unwrap();
    let module = &declarations.get_module("api").unwrap().module;
    let (resolved, groups) = resolve_declared_source(
        module,
        &declarations,
        &Origin::Host("api".into()),
    );
    assert!(
        groups.iter().all(|(_, errors)| errors.is_empty()),
        "{groups:?}"
    );
    assert_eq!(resolved.documentation_links.len(), 8);
    let unresolved: alloc::vec::Vec<_> = resolved
        .documentation_links
        .iter()
        .filter(|link| link.target.is_none())
        .collect();
    assert_eq!(unresolved.len(), 1);
    assert_eq!(
        &source[unresolved[0].name_span.start..unresolved[0].name_span.end],
        "missing"
    );
    for link in &resolved.documentation_links {
        if &source[link.name_span.start..link.name_span.end] == "Self" {
            assert_eq!(
                link.target,
                Some(Target::Type {
                    origin: Origin::Host("api".into()),
                    name: "Box".into()
                })
            );
        }
    }
}
