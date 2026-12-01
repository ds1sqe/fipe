use super::{DeclaredExpression, ExprId, Typed};

/// A `Typed` whose declared expressions nest `depth` levels deep, and a weak
/// handle to the innermost one, for last-owner teardown tests.
pub(crate) fn deep_typed_chain(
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
