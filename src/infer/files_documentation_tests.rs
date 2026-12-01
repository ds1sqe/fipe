use crate::typed::files::FileCache;
use crate::{decl::Declarations, resolve};
use alloc::{format, string::String};

fn evidence(cache: &FileCache) -> String {
    format!(
        "{:?}",
        (
            &*cache.expressions.borrow(),
            &*cache.files.borrow(),
            &*cache.values.borrow(),
            &*cache.constructors.borrow(),
            &*cache.constructor_uses.borrow(),
            &*cache.constructor_scopes.borrow(),
            &*cache.used.borrow(),
        )
    )
}

#[test]
fn successful_and_failed_doc_queries_leave_every_cache_tracker_unchanged() {
    let mut declarations = Declarations::new();
    declarations.module("probe", "pub echo: I64 -> I64\npub type B { pub n: I64 }\npub type A { pub seed: I64 }\nimpl A { pub step: (self: Self) -> (n: I64 = (echo 7)) -> B = self n => B n }\npub value: A").unwrap();
    let source = "## Module.\n\nuse probe\nx = probe.value\n## [`x.step.n`] [`x.step.missing`]\nend = x";
    let module = crate::parse::parse(crate::lex::lex(source)).unwrap();
    let (resolved, errors) =
        resolve::resolve_partial(&module, &declarations, &[]);
    assert!(errors.is_empty());
    let cache = FileCache::new();
    // Keep an active constructor dependency collector to detect accidental writes.
    cache.constructor_scopes.borrow_mut().push((
        (crate::resolve::Origin::This, crate::token::Span::default()),
        alloc::collections::BTreeSet::default(),
    ));
    let (mut typed, errors) = super::super::run(
        &module,
        &resolved,
        &declarations,
        &[],
        None,
        (&[], &cache),
        usize::MAX,
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        typed.documentation[0].issues.is_empty(),
        "{:?}",
        typed.documentation
    );
    assert!(!typed.documentation[1].issues.is_empty());
    let with = evidence(&cache);
    let plain =
        crate::parse::parse(crate::lex::lex(&source.replace("[`", "(`")))
            .unwrap();
    let (resolved, errors) =
        resolve::resolve_partial(&plain, &declarations, &[]);
    assert!(errors.is_empty());
    let cache = FileCache::new();
    cache.constructor_scopes.borrow_mut().push((
        (crate::resolve::Origin::This, crate::token::Span::default()),
        alloc::collections::BTreeSet::default(),
    ));
    let (without, errors) = super::super::run(
        &plain,
        &resolved,
        &declarations,
        &[],
        None,
        (&[], &cache),
        usize::MAX,
    );
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(with, evidence(&cache));
    typed.documentation.clear();
    assert_eq!(typed, without);
}
