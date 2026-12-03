use super::*;

#[test]
fn declared_binding_annotations_resolve_class_variable_and_qualified_nominal_identity(
) {
    let mut declarations = Declarations::new();
    declarations
        .module("types", "pub type Box { pub n: Integer }")
        .expect("types header");
    let text = "pub keep: Eq a => a -> a = x => x\npub typed: types.Box -> types.Box = x => x";
    declarations.module("probe", text).expect("probe header");
    let module = &declarations.get_module("probe").expect("probe").module;
    let (resolved, groups) = resolve_declared_source(
        module,
        &declarations,
        &Origin::Host("probe".into()),
    );
    assert!(
        groups.iter().all(|(_, errors)| errors.is_empty()),
        "{groups:?}"
    );
    let mut eq = 0;
    let mut boxes = 0;
    let mut variables = 0;
    for (index, ty) in module.types.iter().enumerate() {
        let crate::ast::TypeKind::Named { name, .. } = &ty.kind else {
            continue;
        };
        match name.segments.as_slice() {
            [name] if name == "Eq" => {
                assert_eq!(
                    resolved.ty(TypeId(index)),
                    Some(&Target::Type {
                        origin: Origin::Prelude,
                        name: "Eq".into()
                    })
                );
                eq += 1;
            }
            [name] if name == "a" => {
                assert_eq!(
                    resolved.ty(TypeId(index)),
                    Some(&Target::Variable("a".into()))
                );
                variables += 1;
            }
            [owner, name] if owner == "types" && name == "Box" => {
                assert_eq!(
                    resolved.ty(TypeId(index)),
                    Some(&Target::Type {
                        origin: Origin::Host("types".into()),
                        name: "Box".into()
                    })
                );
                boxes += 1;
            }
            _ => (),
        }
    }
    assert_eq!((eq, boxes, variables), (1, 2, 2));
}

#[test]
fn declared_binding_annotations_keep_missing_type_error_in_its_own_group() {
    let text = "pub good: Integer -> Integer = x => x\npub bad: Missing -> Integer = x => 0";
    let module = crate::parse::parse(crate::lex::lex(text))
        .expect("raw declared source");
    let declarations = Declarations::new();
    let (_, groups) = resolve_declared_source(
        &module,
        &declarations,
        &Origin::Host("probe".into()),
    );
    assert_eq!(groups.len(), 2);
    assert!(groups[0].1.is_empty());
    assert_eq!(groups[1].1.len(), 1);
    let error = &groups[1].1[0];
    assert_eq!(error.reason, Reason::UnknownType);
    assert_eq!(
        crate::token::Source::new(text).slice(error.span),
        Some("Missing")
    );
    assert!(
        groups[1].0.start <= error.span.start
            && error.span.end <= groups[1].0.end
    );
}
