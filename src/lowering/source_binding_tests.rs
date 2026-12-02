use super::*;
use crate::hir::origin::Origin;

#[test]
fn prelude_identity_follows_namespace_fork_rollback_and_withdraw() {
    let mut index = Index::default();
    let user = index.namespace(&Origin::File(String::from("prelude")));
    assert_eq!(index.tables().prelude_namespace, None);
    index.begin();
    let builtin = index.namespace(&Origin::Prelude);
    assert_ne!(builtin, user);
    assert_eq!(index.tables().prelude_namespace, Some(builtin));
    let mut fork = index.fork();
    index.rollback();
    assert_eq!(index.tables().prelude_namespace, None);
    assert_eq!(fork.tables().prelude_namespace, Some(builtin));
    index.begin();
    assert_eq!(index.namespace(&Origin::Prelude), builtin);
    let journal = index.commit();
    index.begin();
    index.namespace(&Origin::File(String::from("later")));
    index.rollback();
    assert_eq!(index.tables().prelude_namespace, Some(builtin));
    index.withdraw(journal);
    assert_eq!(index.tables().prelude_namespace, None);
    assert_eq!(index.tables().namespaces.len(), 1);
    fork.begin();
    fork.namespace(&Origin::File(String::from("another")));
    fork.rollback();
    assert_eq!(fork.tables().prelude_namespace, Some(builtin));
}

#[test]
fn execution_binders_and_weak_slots_do_not_change_nominal_home() {
    let mut index = Index::default();
    let caller = Origin::Line(3);
    let host = Origin::Host(String::from("host"));
    let other = Origin::Host(String::from("other"));
    let variable = Type::Var(crate::types::Var(2));
    let rigid = Type::Rigid(String::from("a"));
    assert_eq!(
        index.type_in(&host, &caller, &variable),
        index.ty(&caller, &variable)
    );
    assert_eq!(
        index.type_in(&host, &caller, &rigid),
        index.ty(&caller, &rigid)
    );
    assert_ne!(index.ty(&host, &variable), index.ty(&caller, &variable));
    assert_ne!(index.ty(&host, &rigid), index.ty(&caller, &rigid));
    assert_ne!(index.ty(&host, &variable), index.ty(&other, &variable));
    index.session_variables.insert((caller.clone(), 2), 9);
    assert_eq!(
        index.type_in(&host, &caller, &variable),
        hir::Type::Session(9)
    );
    assert!(matches!(
        index.ty(&host, &variable),
        hir::Type::Parameter(_)
    ));
    let nominal = Type::Named {
        name: TypeName {
            origin: Origin::This,
            name: String::from("W"),
        },
        arguments: alloc::vec![variable],
    };
    let hir::Type::Meaning {
        index: meaning,
        arguments,
    } = index.type_in(&host, &caller, &nominal)
    else {
        panic!("nominal")
    };
    assert_eq!(arguments, [hir::Type::Session(9)]);
    assert_eq!(
        index.store.tables().namespaces
            [index.store.tables().meanings[meaning].namespace],
        "host"
    );
}

#[test]
fn replay_owned_default_parameter_slots_are_private_and_fresh() {
    let declarations = crate::decl::Declarations::new();
    let module = Rc::new(
        crate::parse::parse(crate::lex::lex("f = (copy = 7) => copy\nf"))
            .unwrap(),
    );
    let resolved =
        Rc::new(crate::resolve::resolve(&module, &declarations, &[]).unwrap());
    let typed = Rc::new(
        crate::infer::infer(&module, &resolved, &declarations, &[]).unwrap(),
    );
    let source = Source {
        initializes_file: false,
        declarations: &declarations,
        files: &[],
        roots: lines(&module),
        module,
        resolved,
        typed,
        home: Origin::Host(String::from("host")),
        parameters_home: Origin::This,
        type_home: Origin::Host(String::from("host")),
    };
    let mut index = crate::check::host_index();
    let mut contribution =
        Index::contribution(&source, &[], source.roots.clone(), false);
    contribution.replay = true;
    let site = source
        .module
        .patterns
        .iter()
        .find_map(|p| match &p.kind {
            crate::ast::PatternKind::Default { name, .. } => Some(name.span),
            _ => None,
        })
        .unwrap();
    assert!(contribution.owned.contains(&site));
    let first = index.reserve(
        &source,
        &contribution,
        &alloc::collections::BTreeMap::default(),
    );
    index
        .store
        .insert_slot((source.home.clone(), site), first.slots[&site]);
    let second = index.reserve(
        &source,
        &contribution,
        &alloc::collections::BTreeMap::default(),
    );
    assert_ne!(first.slots[&site], second.slots[&site]);
    assert_eq!(
        index.store.slots()[&(source.home.clone(), site)],
        first.slots[&site]
    );
}
