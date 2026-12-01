use super::*;
use crate::typed::lowering::Derived;
use alloc::{boxed::Box, rc::Rc, vec};

#[test]
fn retained_default_edges_keep_receiving_sites_and_distinct_roots() {
    let module = crate::parse::parse(crate::lex::lex("1\n2")).unwrap();
    let declarations = crate::decl::Declarations::new();
    let resolved =
        Rc::new(crate::resolve::resolve(&module, &declarations, &[]).unwrap());
    let shared = Rc::new(Typed::default());
    let first = DeclaredExpression {
        origin: Origin::This,
        value: crate::ast::ExprId(0),
        resolved: Rc::clone(&resolved),
        typed: Rc::clone(&shared).into(),
    };
    let second = DeclaredExpression {
        value: crate::ast::ExprId(1),
        ..first.clone()
    };
    let expression =
        |value: DeclaredExpression| DefaultValue::Expression(Box::new(value));
    let mut typed = Typed::default();
    typed.default_instances.insert((1, 2, 0), first.clone());
    typed.derived_defaults.insert(
        (3, 4),
        DefaultValue::Record {
            ty: Type::Unit,
            fields: vec![(
                Span { start: 0, end: 1 },
                Type::Unit,
                DefaultValue::Array {
                    ty: Type::Unit,
                    element: Box::new(expression(first.clone())),
                },
            )],
        },
    );
    typed.bound.insert(
        (5, 6),
        crate::typed::Bound {
            defaults: vec![(0, expression(first))],
            ..crate::typed::Bound::default()
        },
    );
    typed.accesses.insert(
        (7, 8),
        vec![crate::typed::Access {
            head: Type::Unit,
            callee: Type::Unit,
            result: Type::Unit,
            selected: Selected::Derived {
                ty: Type::Unit,
                kind: Derived::Default,
            },
            meanings: vec![],
            bound: Some(crate::typed::Bound {
                defaults: vec![(0, expression(second))],
                ..crate::typed::Bound::default()
            }),
        }],
    );
    let mut sites: Vec<_> = default_edges(&typed)
        .iter()
        .map(|(site, _)| *site)
        .collect();
    sites.sort_unstable();
    assert_eq!(sites, [(1, 2), (3, 4), (5, 6), (7, 8)]);
    // Listing restores only the lookup; embedded executable plans remain.
    typed.default_instances.clear();
    let edges = default_edges(&typed);
    assert_eq!(edges.len(), 3);
    let caches: alloc::collections::BTreeSet<_> = edges
        .iter()
        .map(|(_, instance)| Rc::as_ptr(&instance.typed) as usize)
        .collect();
    let roots: alloc::collections::BTreeSet<_> = edges
        .iter()
        .map(|(_, instance)| default_root_key(instance, &Origin::This))
        .collect();
    assert_eq!(caches.len(), 1);
    assert_eq!(roots.len(), 2);
}
