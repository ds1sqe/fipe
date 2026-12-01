use super::*;
use crate::typed::lowering::Derived;
use crate::{decl::Declarations, resolve::Origin, token::Span};
use alloc::rc::Rc;

fn with_pending_default(
    action: impl FnOnce(&mut Infer<'_>, super::super::LexicalOwner),
) {
    let module = crate::parse::parse(crate::lex::lex("1")).expect("module");
    let declarations = Declarations::new();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).expect("resolved");
    let cache = super::super::files::FileCache::new();
    let mut infer =
        Infer::new(&module, &resolved, &declarations, &[], None, &[], &cache);
    let key = (Origin::This, Span { start: 0, end: 1 });
    let owner = Some(Rc::new(super::super::DefaultOwner { key }));
    let mut context = (*infer.lexical_context()).clone();
    context.owner = owner.clone();
    let instance = crate::typed::DeclaredExpression {
        origin: Origin::This,
        value: crate::ast::ExprId(0),
        resolved: Rc::new(resolved.clone()),
        typed: Rc::new(crate::typed::Typed::default()).into(),
    };
    infer
        .state
        .pending_defaults
        .push(super::super::PendingDefault {
            context: Rc::new(context),
            earlier: Vec::new(),
            instance,
            uses: Vec::new(),
            invocation: 0..0,
            roots: BTreeMap::new(),
        });
    action(&mut infer, owner);
}

#[test]
fn rollback_after_nested_switch_restores_the_live_default_facts() {
    with_pending_default(|infer, owner| {
        infer.with_lexical_owner(&owner, |live| {
            live.set_type(0, Type::Unit);
            assert_eq!(
                live.state.pending_defaults[0].context.facts.types[0],
                None
            );
            let outer = live.snapshot();
            live.with_lexical_owner(&None, |unit| {
                unit.with_lexical_owner(&owner, |nested| {
                    assert_eq!(nested.state.types[0], Some(Type::Unit));
                    nested.set_type(0, Type::Rigid("T".into()));
                });
            });
            assert_eq!(live.state.types[0], Some(Type::Rigid("T".into())));
            live.restore(outer);
            assert_eq!(live.state.types[0], Some(Type::Unit));
        });
    });
}

#[test]
fn inactive_default_owner_reinstates_its_signature_guard_across_unit_work() {
    with_pending_default(|infer, owner| {
        let key = &owner.as_ref().unwrap().key;
        infer.with_lexical_owner(&owner, |inner| {
            assert_eq!(inner.state.defaults, alloc::vec![key.clone()]);
            inner.with_lexical_owner(&None, |unit| {
                assert_eq!(unit.state.defaults, alloc::vec![key.clone()]);
                unit.with_lexical_owner(&owner, |nested| {
                    assert_eq!(nested.state.defaults, alloc::vec![key.clone()]);
                });
            });
        });
        assert!(infer.state.defaults.is_empty());
    });
}

#[test]
fn member_contract_trial_restore_and_selection_keep_preserve_source_ownership()
{
    let module = crate::parse::parse(crate::lex::lex("1")).unwrap();
    let declarations = Declarations::new();
    let resolved =
        crate::resolve::resolve(&module, &declarations, &[]).unwrap();
    let cache = super::super::files::FileCache::new();
    let mut infer =
        Infer::new(&module, &resolved, &declarations, &[], None, &[], &cache);
    let site = Span { start: 0, end: 1 };
    let read = crate::typed::MemberContractRead {
        span: site,
        step: 0,
    };
    let mut owed = super::super::Owed::new(
        crate::types::Obligation::Member {
            head: Type::Unit,
            name: alloc::string::String::from("op"),
            ty: Type::Unit,
            dot: site,
        },
        site,
    );
    owed.contract_reads.push(read.clone());
    infer.push_owed(owed);
    let key = crate::typed::MemberContractUse {
        origin: Origin::This,
        binding: site,
        at: site,
        obligation: 0,
    };
    let contract = crate::typed::MemberContract {
        selected: crate::typed::Selected::Derived {
            ty: Type::Unit,
            kind: Derived::Default,
        },
        home: Origin::This,
        meanings: Vec::new(),
        receiver: Type::Unit,
        callable: Type::function(Type::Unit, Type::Unit),
        reads: alloc::vec![read.clone()],
    };
    let binding = super::super::ContractBindingUse {
        origin: Origin::This,
        site,
        at: site,
    };
    let refinement = (key.clone(), site, site, 0, 0);
    let trial = infer.snapshot();
    infer.journal_list(|s| &mut s.obligations);
    infer.state.obligations[0].contract_reads.push(
        crate::typed::MemberContractRead {
            span: site,
            step: 1,
        },
    );
    infer.insert(
        |s| &mut s.member_contract_reads,
        (0, 1),
        alloc::vec![alloc::vec![read.clone()]],
    );
    infer.set_member_contract(key.clone(), contract.clone());
    infer.set_contract_stage((0, 1), Some(binding.clone()));
    infer.set_contract_refinement(refinement.clone(), Type::Unit);
    let facts = super::super::LexicalFacts::capture(&infer.state);
    infer.state.member_contract_reads.clear();
    infer.state.member_contracts.clear();
    infer.state.contract_stages.clear();
    infer.state.contract_refinements.clear();
    facts.install(&mut infer.state);
    assert_eq!(infer.state.member_contracts[&key], contract);
    assert_eq!(
        infer.state.member_contract_reads[&(0, 1)],
        alloc::vec![alloc::vec![read.clone()]]
    );
    assert_eq!(infer.state.contract_stages[&(0, 1)], binding);
    assert_eq!(infer.state.contract_refinements[&refinement], Type::Unit);
    infer.restore(trial);
    assert_eq!(
        infer.state.obligations[0].contract_reads,
        alloc::vec![read.clone()]
    );
    assert!(infer.state.member_contract_reads.is_empty());
    assert!(infer.state.member_contracts.is_empty());
    assert!(infer.state.contract_stages.is_empty());
    assert!(infer.state.contract_refinements.is_empty());

    selection_keeps_contract_source_reads(
        &mut infer, key, contract, binding, refinement, read,
    );
}
fn selection_keeps_contract_source_reads(
    infer: &mut Infer<'_>,
    key: crate::typed::MemberContractUse,
    contract: crate::typed::MemberContract,
    binding: super::super::ContractBindingUse,
    refinement: (crate::typed::MemberContractUse, Span, Span, usize, usize),
    read: crate::typed::MemberContractRead,
) {
    let outer = infer.snapshot();
    let selected = infer.snapshot();
    infer.insert(
        |s| &mut s.member_contract_reads,
        (0, 1),
        alloc::vec![alloc::vec![read]],
    );
    infer.set_member_contract(key, contract);
    infer.set_contract_stage((0, 1), Some(binding));
    infer.set_contract_refinement(refinement, Type::Unit);
    infer.keep_except(selected, Field::Selection);
    assert!(infer.state.member_contracts.is_empty());
    assert!(infer.state.contract_stages.is_empty());
    assert!(infer.state.contract_refinements.is_empty());
    assert!(!infer.state.member_contract_reads.is_empty());
    infer.restore(outer);
    assert!(infer.state.member_contract_reads.is_empty());
}
