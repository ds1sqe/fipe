use crate::infer::files::check_file;
use crate::{
    decl::Declarations,
    hir::origin::Origin,
    library::{self, Limits, Source},
    resolve::sources::Binding,
    typed::files::{Constructor, DeclaredValue, FileCache},
};

#[test]
fn retained_entries_keep_their_context_and_replacement_rechecks() {
    let prepare = |text| {
        library::prepare_bound(
            &[
                Source {
                    name: "owner",
                    text: "use leaf\npub get = leaf.value",
                    dependencies: &["original"],
                },
                Source {
                    name: "original",
                    text,
                    dependencies: &[],
                },
            ],
            &["owner"],
            &Declarations::new(),
            Limits {
                modules: 2,
                source_bytes: 1024,
            },
            &[Binding {
                owner: "owner",
                local: "leaf",
                target: "original",
            }],
        )
        .unwrap()
    };
    let old = prepare("pub value = 7");
    let cache = FileCache::with_prepared(old.clone());
    let checked =
        check_file("owner", old.declarations(), old.modules(), &cache, &[])
            .unwrap();
    let origin = Origin::File("owner".into());
    cache.record(
        (origin.clone(), 0),
        crate::typed::DeclaredExpression {
            origin: origin.clone(),
            value: crate::ast::ExprId(0),
            resolved: checked.resolved.clone(),
            typed: checked.typed.clone().into(),
        },
    );
    cache
        .values
        .borrow_mut()
        .insert((origin.clone(), "get".into()), DeclaredValue::Failed);
    cache
        .constructors
        .borrow_mut()
        .insert((origin, crate::token::Span::default()), Constructor::Failed);
    cache.end_unit();
    assert!(cache.files.borrow().is_empty());
    assert!(!cache.expressions.borrow().is_empty());
    assert!(!cache.values.borrow().is_empty());
    assert!(!cache.constructors.borrow().is_empty());
    let inherited = cache.inherit();
    let (_, errors) = crate::resolve::resolve_used_sources(
        &old.modules().last().unwrap().1,
        old.declarations(),
        inherited.sources(old.modules()),
        "owner",
    );
    assert!(errors.is_empty(), "{errors:?}");
    let replacement = prepare("pub value = \"new\"");
    let fresh = FileCache::with_prepared(replacement.clone());
    assert!(fresh.expressions.borrow().is_empty());
    assert!(fresh.values.borrow().is_empty());
    assert!(fresh.constructors.borrow().is_empty());
    let rechecked = check_file(
        "owner",
        replacement.declarations(),
        replacement.modules(),
        &fresh,
        &[],
    )
    .unwrap();
    assert!(rechecked.resolve_errors.is_empty());
    assert!(rechecked.type_errors.is_empty());
    assert_ne!(checked.typed.bindings, rechecked.typed.bindings);
}
