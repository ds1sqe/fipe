use super::*;

fn source() -> (&'static str, Declarations) {
    let text = "pub keep: Eq a => a -> a = x => x\npub bad: Missing -> Integer = x => 0\npub entry: (n: Integer = 7) -> Integer";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", text)
        .expect("declaration source");
    (text, declarations)
}

#[test]
fn declared_binding_annotation_direct_expression_resolves_exact_owner() {
    let (text, declarations) = source();
    let module = &declarations.get_module("probe").expect("probe").module;
    let bindings: Vec<_> = module
        .entries
        .iter()
        .filter_map(|entry| {
            let Entry::Line(id) = entry else { return None };
            let ExprKind::Bind { value, .. } = module.expressions[id.0].kind
            else {
                return None;
            };
            Some(value)
        })
        .collect();
    assert_eq!(bindings.len(), 2);
    let (resolved, errors) = resolve_declared_expression(
        module,
        &declarations,
        &Origin::Host("probe".into()),
        bindings[0],
        &[],
        None,
    );
    assert!(errors.is_empty(), "{errors:?}");
    let eq = module.types.iter().position(|ty| matches!(&ty.kind, TypeKind::Named { name, .. } if name.segments.as_slice() == ["Eq"])).expect("Eq type node");
    assert_eq!(
        resolved.ty(TypeId(eq)),
        Some(&Target::Type {
            origin: Origin::Prelude,
            name: "Eq".into()
        })
    );
    let (_, errors) = resolve_declared_expression(
        module,
        &declarations,
        &Origin::Host("probe".into()),
        bindings[1],
        &[],
        None,
    );
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].reason, Reason::UnknownType);
    assert_eq!(
        crate::token::Source::new(text).slice(errors[0].span),
        Some("Missing")
    );
}

#[test]
fn declared_binding_annotation_non_binding_default_does_not_resolve_unrelated_annotations(
) {
    let (_, declarations) = source();
    let module = &declarations.get_module("probe").expect("probe").module;
    let value = module
        .types
        .iter()
        .find_map(|ty| {
            let TypeKind::Labeled { default, .. } = ty.kind else {
                return None;
            };
            default
        })
        .expect("actual signature default");
    assert!(!module.entries.iter().any(|entry| matches!(entry, Entry::Line(id) if matches!(module.expressions[id.0].kind, ExprKind::Bind { value: body, .. } if body == value))));
    let (_, errors) = resolve_declared_expression(
        module,
        &declarations,
        &Origin::Host("probe".into()),
        value,
        &[],
        None,
    );
    assert!(
        errors.is_empty(),
        "unrelated Missing annotation is not reached: {errors:?}"
    );
}

#[test]
fn declared_binding_default_does_not_see_its_own_parameter() {
    let text = "n = 7\npub keep: Integer -> Integer = (n = n) => n";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", text)
        .expect("declaration source");
    let module = &declarations.get_module("probe").expect("probe").module;
    let value = module
        .patterns
        .iter()
        .find_map(|pattern| {
            let crate::ast::PatternKind::Default { value, .. } = pattern.kind
            else {
                return None;
            };
            Some(value)
        })
        .expect("head default");
    let earlier = declared_pattern_scope(module, value).expect("head scope");
    let home = Origin::Host("probe".into());
    let (resolved, errors) = resolve_declared_expression(
        module,
        &declarations,
        &home,
        value,
        &earlier,
        None,
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(
        resolved.expr(value),
        Some(&Target::Value {
            origin: home,
            name: "n".into()
        })
    );
}
