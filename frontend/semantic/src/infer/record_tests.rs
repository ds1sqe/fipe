use crate::{
    resolve::Origin,
    typed::{Access, Bound, DeclaredExpression, DefaultValue, Selected, Typed},
    types::{Subst, Type},
};
use alloc::{rc::Rc, vec};

#[test]
fn intermediate_access_preserves_pending_identity_then_replaces_final_snapshot()
{
    let module = crate::parse::parse(crate::lex::lex("7")).expect("module");
    let resolved = Rc::new(
        crate::resolve::resolve(
            &module,
            &crate::decl::Declarations::new(),
            &[],
        )
        .expect("resolved"),
    );
    let crate::ast::Entry::Line(value) = module.entries[0] else {
        panic!("expression")
    };
    let provisional = Rc::new(Typed::default());
    let child = DeclaredExpression {
        origin: Origin::This,
        value,
        resolved: Rc::clone(&resolved),
        typed: Rc::clone(&provisional).into(),
    };
    let access = Access {
        head: Type::Unit,
        callee: Type::Unit,
        result: Type::Unit,
        selected: Selected::Field {
            head: Type::Unit,
            index: 0,
        },
        meanings: vec![],
        bound: Some(Bound {
            defaults: vec![(
                0,
                DefaultValue::Expression(alloc::boxed::Box::new(child.clone())),
            )],
            ..Bound::default()
        }),
    };
    let pending = [Rc::clone(&provisional)];
    let access = access.applied_preserving(&Subst::default(), &pending);
    let DefaultValue::Expression(kept) =
        &access.bound.as_ref().expect("bound").defaults[0].1
    else {
        panic!("expression default")
    };
    assert!(Rc::ptr_eq(&kept.typed, &provisional));
    let mut outer = Typed::default();
    outer.accesses.insert((0, 1), vec![access]);
    let outer = DeclaredExpression {
        origin: Origin::This,
        value,
        resolved,
        typed: Rc::new(outer).into(),
    };
    let outer =
        super::apply_recorded_preserving(&outer, &Subst::default(), &pending);
    let DefaultValue::Expression(kept) = &outer.typed.accesses[&(0, 1)][0]
        .bound
        .as_ref()
        .expect("bound")
        .defaults[0]
        .1
    else {
        panic!("nested expression")
    };
    assert!(Rc::ptr_eq(&kept.typed, &provisional));
    let mut finished = child;
    finished.typed = Rc::new(Typed {
        main: Some(Type::Tuple(vec![Type::Unit])),
        ..Typed::default()
    })
    .into();
    let outer =
        super::replace_recorded(&outer, &[(provisional, finished.clone())]);
    let DefaultValue::Expression(replaced) = &outer.typed.accesses[&(0, 1)][0]
        .bound
        .as_ref()
        .expect("bound")
        .defaults[0]
        .1
    else {
        panic!("completed expression")
    };
    assert!(Rc::ptr_eq(&replaced.typed, &finished.typed));
    assert_eq!(replaced.typed.main, Some(Type::Tuple(vec![Type::Unit])));
}
