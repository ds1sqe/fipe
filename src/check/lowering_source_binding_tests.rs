use crate::hir::origin::Origin;
use crate::lowering::{Index, Source};
use alloc::{rc::Rc, string::String, vec::Vec};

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

fn lines(module: &crate::ast::Module) -> Vec<crate::ast::ExprId> {
    module
        .entries
        .iter()
        .filter_map(|entry| match entry {
            crate::ast::Entry::Line(id) => Some(*id),
            crate::ast::Entry::Item(_) => None,
        })
        .collect()
}
