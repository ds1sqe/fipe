use super::*;
use crate::typed::lowering::Derived;
use crate::{ast::ExprId, decl::Declarations, resolve::Origin, token::Span};
use alloc::rc::Rc;

fn selection() -> crate::typed::Selected {
    crate::typed::Selected::Derived {
        ty: Type::Unit,
        kind: Derived::Default,
    }
}

#[test]
fn lexical_capsule_selection_keep_preserves_other_facts_for_outer_restore() {
    let module = crate::parse::parse(crate::lex::lex("1")).expect("module");
    let declarations = Declarations::new();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).expect("resolved");
    let cache = super::super::files::FileCache::new();
    let mut infer =
        Infer::new(&module, &resolved, &declarations, &[], None, &[], &cache);
    let outer = infer.snapshot();
    let selected_trial = infer.snapshot();
    let before = infer.lexical_context();
    infer.state.journal(Undo::Capsule(before));
    infer.state.selected.insert((0, 1), selection());
    infer
        .state
        .meaning_arguments
        .insert((0, 1), alloc::vec![Type::Unit]);
    infer.state.types[0] = Some(Type::Unit);
    infer.keep_except(selected_trial, Field::Selection);
    assert!(infer.state.selected.is_empty());
    assert!(infer.state.meaning_arguments.is_empty());
    assert_eq!(infer.state.types[0], Some(Type::Unit));
    infer.restore(outer);
    assert_eq!(infer.state.types[0], None);
}

#[test]
fn lexical_capsule_default_listing_keeps_new_token_and_embedded_instance() {
    let module = crate::parse::parse(crate::lex::lex("1")).expect("module");
    let declarations = Declarations::new();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).expect("resolved");
    let cache = super::super::files::FileCache::new();
    let mut infer =
        Infer::new(&module, &resolved, &declarations, &[], None, &[], &cache);
    let outer = infer.snapshot();
    let listing = infer.snapshot();
    let token = Rc::new(super::super::DefaultOwner {
        key: (Origin::This, Span { start: 0, end: 1 }),
    });
    let mut context = (*infer.lexical_context()).clone();
    context.owner = Some(Rc::clone(&token));
    let context = Rc::new(context);
    let instance = crate::typed::DeclaredExpression {
        origin: Origin::This,
        value: ExprId(0),
        resolved: Rc::new(resolved.clone()),
        typed: Rc::new(crate::typed::Typed::default()).into(),
    };
    infer.journal_list(|state| &mut state.pending_defaults);
    infer
        .state
        .pending_defaults
        .push(super::super::PendingDefault {
            context: Rc::clone(&context),
            earlier: Vec::new(),
            instance: instance.clone(),
            uses: Vec::new(),
            invocation: 0..0,
            roots: BTreeMap::new(),
        });
    infer.state.journal(Undo::Capsule(context));
    infer.state.pending_defaults[0].context = {
        let mut changed = (*infer.state.pending_defaults[0].context).clone();
        changed
            .facts
            .default_instances
            .insert((0, 1, 0), instance.clone());
        changed.facts.types[0] = Some(Type::Unit);
        Rc::new(changed)
    };
    infer.keep_except(listing, Field::DefaultInstances);
    assert_eq!(infer.state.pending_defaults.len(), 1);
    assert!(infer.state.pending_defaults[0]
        .context
        .facts
        .default_instances
        .is_empty());
    assert_eq!(
        infer.state.pending_defaults[0].context.facts.types[0],
        Some(Type::Unit)
    );
    assert!(Rc::ptr_eq(
        &instance.typed,
        &infer.state.pending_defaults[0].instance.typed
    ));
    infer.restore(outer);
    assert!(infer.state.pending_defaults.is_empty());
}
