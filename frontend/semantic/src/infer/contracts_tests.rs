use super::*;
use crate::typed::files::FileCache;

#[test]
fn contract_query_shares_only_immutable_lookups() {
    let module = crate::parse::parse(crate::lex::lex("1 + 2")).unwrap();
    let declarations = crate::decl::Declarations::new();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).unwrap();
    let cache = FileCache::new();
    let query =
        Infer::new(&module, &resolved, &declarations, &[], None, &[], &cache);
    let detached_cache = cache.documentation_fork();
    let mut detached = query.contract_query(&detached_cache);
    assert!(Rc::ptr_eq(&query.indexes, &detached.indexes));
    assert!(Rc::ptr_eq(&query.expression_ids, &detached.expression_ids));
    assert!(Rc::ptr_eq(&query.operators, &detached.operators));
    detached.state.subst.fresh();
    detached.state.env.push(Type::Unit);
    detached.state.types[0] = Some(Type::Unit);
    assert_eq!(query.state.subst.count(), 0);
    assert!(query.state.env.is_empty());
    assert!(query.state.types.iter().all(Option::is_none));
    let another = query.contract_query(&detached_cache);
    assert_eq!(another.state.subst.count(), 0);
    assert!(another.state.env.is_empty());
    assert!(another.state.types.iter().all(Option::is_none));
}
