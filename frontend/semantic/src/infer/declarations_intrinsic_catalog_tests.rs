use super::*;
use crate::hir::origin::Origin;

#[test]
fn private_context_includes_original_prelude_public_declarations_exclude_it() {
    let declarations = Declarations::new();
    let public = check(&declarations, &[], Limits::default()).unwrap();
    assert!(public
        .members()
        .iter()
        .all(|source| source.member.origin != Origin::Prelude));
    let context = check_context_bounded(
        &declarations,
        SourceContext::raw(&[]),
        Limits::default(),
        Rc::new(crate::meter::RunMeter::new(
            crate::meter::RunLimits::default(),
        )),
    )
    .unwrap();
    let cloned = context.clone();
    assert!(Rc::ptr_eq(&context.members, &cloned.members));
    assert!(Rc::ptr_eq(&context.projections, &cloned.projections));
    assert!(Rc::ptr_eq(&context.checked, &cloned.checked));
    assert!(context
        .members()
        .iter()
        .any(|source| source.member.origin == Origin::Prelude
            && source.member.name == "map"));
    assert!(context
        .members()
        .iter()
        .any(|source| source.member.origin == Origin::Prelude
            && source.member.owner.is_some()));
}
