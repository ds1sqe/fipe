extern crate std;
use super::*;
use crate::{
    ast::ExprId,
    typed::{DeclaredExpression, Typed},
};

fn deep_typed_chain(
    depth: usize,
) -> (alloc::rc::Rc<Typed>, alloc::rc::Weak<Typed>) {
    use alloc::rc::Rc;
    let module = Rc::new(crate::parse::parse(crate::lex::lex("1")).unwrap());
    let resolved = Rc::new(
        crate::resolve::resolve(
            &module,
            &crate::decl::Declarations::new(),
            &[],
        )
        .unwrap(),
    );
    let mut child = Rc::new(Typed::default());
    let innermost = Rc::downgrade(&child);
    for _ in 0..depth {
        let mut typed = Typed::default();
        typed.declared.push(DeclaredExpression {
            origin: crate::resolve::Origin::This,
            value: ExprId(0),
            resolved: Rc::clone(&resolved),
            typed: child.into(),
        });
        child = Rc::new(typed);
    }
    (child, innermost)
}

#[test]
fn deeply_nested_captured_sources_drop_with_constant_stack() {
    std::thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(|| {
            let (typed, innermost) = deep_typed_chain(20_000);
            let mut store = Store::default();
            store.captured_sources.push(typed);
            drop(store);
            assert!(innermost.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
