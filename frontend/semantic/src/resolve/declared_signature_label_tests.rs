use super::*;

#[test]
fn declared_signature_labels_resolve_underlying_types_and_leave_defaults_lazy()
{
    let mut declarations = Declarations::new();
    declarations
        .module("types", "pub type Box { pub n: Integer }")
        .expect("qualified type");
    let text = "pub keep: Eq a => (seed: a) -> (copy: a = seed) -> a = seed copy => copy\npub boxed: (value: types.Box) -> types.Box = value => value\npub unused: (value: Integer = missing) -> Integer = value => value\npub type A { pub n: Integer }\nimpl A { pub own: (self: Self) -> Integer = self => self.n }";
    declarations
        .module("probe", text)
        .expect("declaration grammar");
    let module = &declarations.get_module("probe").expect("probe").module;
    let home = Origin::Host("probe".into());
    let (resolved, groups) =
        resolve_declared_source(module, &declarations, &home);
    assert!(
        groups.iter().all(|(_, errors)| errors.is_empty()),
        "{groups:?}"
    );
    let mut counts = (0, 0, 0);
    let mut prior = None;
    let mut copy = None;
    for (index, node) in module.types.iter().enumerate() {
        match &node.kind {
            TypeKind::Named { name, .. }
                if name.segments.as_slice() == ["a"] =>
            {
                assert_eq!(
                    resolved.ty(TypeId(index)),
                    Some(&Target::Variable("a".into()))
                );
                counts.0 += 1;
            }
            TypeKind::Named { name, .. }
                if name.segments.as_slice() == ["types", "Box"] =>
            {
                assert!(
                    matches!(resolved.ty(TypeId(index)), Some(Target::Type { origin: Origin::Host(owner), name }) if owner == "types" && name == "Box")
                );
                counts.1 += 1;
            }
            TypeKind::Named { name, .. }
                if name.segments.as_slice() == ["Self"] =>
            {
                assert_eq!(resolved.ty(TypeId(index)), Some(&Target::SelfType));
                counts.2 += 1;
            }
            TypeKind::Labeled { name, .. } if last(name) == "seed" => {
                prior = Some(name.span);
            }
            TypeKind::Labeled {
                name,
                default: Some(value),
                ..
            } if last(name) == "copy" => copy = Some(*value),
            _ => (),
        }
    }
    assert!(counts.0 >= 3 && counts.1 == 2 && counts.2 == 1);
    let value = copy.expect("actual copy default");
    assert_eq!(
        resolved.expr(value),
        None,
        "signature walk does not eagerly resolve defaults"
    );
    let prior = prior.expect("earlier seed label");
    let (extra, errors) = resolve_declared_expression(
        module,
        &declarations,
        &home,
        value,
        &[("seed".into(), prior)],
        None,
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(extra.expr(value), Some(&Target::Local { site: prior }));
    let Entry::Line(body) = module.entries[0] else {
        panic!("binding")
    };
    let ExprKind::Bind { value, .. } = module.expressions[body.0].kind else {
        panic!("body")
    };
    let (direct, errors) = resolve_declared_expression(
        module,
        &declarations,
        &home,
        value,
        &[],
        None,
    );
    assert!(errors.is_empty(), "direct owning annotation: {errors:?}");
    assert!(module.types.iter().enumerate().filter(|(_, node)| matches!(&node.kind, TypeKind::Named { name, .. } if name.segments.as_slice() == ["a"])).any(|(index, _)| direct.ty(TypeId(index)) == Some(&Target::Variable("a".into()))));
}

#[test]
fn declared_unknown_labeled_type_stays_in_its_group_and_ordinary_labels_stay_illegal(
) {
    let text =
        "pub good: (n: Integer) -> Integer = n => n\npub bad: (n: Missing) -> Integer = n => 0";
    let module =
        crate::parse::parse(crate::lex::lex(text)).expect("raw declaration");
    let declarations = Declarations::new();
    let (_, groups) = resolve_declared_source(
        &module,
        &declarations,
        &Origin::Host("probe".into()),
    );
    assert_eq!(groups.len(), 2);
    assert!(groups[0].1.is_empty());
    assert_eq!(groups[1].1.len(), 1);
    assert_eq!(groups[1].1[0].reason, Reason::UnknownType);
    assert_eq!(
        crate::token::Source::new(text).slice(groups[1].1[0].span),
        Some("Missing")
    );
    let module = crate::parse::parse(crate::lex::lex(
        "f: (n: Integer) -> Integer = n => n",
    ))
    .expect("ordinary annotation");
    let (_, errors) = resolve_partial(&module, &declarations, &[]);
    assert!(
        errors
            .iter()
            .any(|error| error.reason == Reason::DeclarationForm),
        "ordinary annotations do not acquire declaration labels: {errors:?}"
    );
}
