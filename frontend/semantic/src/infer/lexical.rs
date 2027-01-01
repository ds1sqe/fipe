//! Capture lexical facts and switch contexts for queued obligations.
use super::{bind, trial, ContractBindingUse, Infer, Owed, SavedRoot, State};
use crate::{
    resolve::{Origin, Resolved},
    token::Span,
    typed::{
        binding::{Local, SpotSupply},
        contract::{ContractUse, UseSite},
    },
    types::{Scheme, Subst, Type},
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};

/// One actual invocation, independent of the source expression's identity.
#[derive(Clone)]
pub(super) struct DefaultOwner {
    pub(super) key: (Origin, Span),
}

pub(super) type LexicalOwner = Option<Rc<DefaultOwner>>;

pub(super) fn same_owner(a: &LexicalOwner, b: &LexicalOwner) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
        _ => false,
    }
}

/// Immutable lexical facts. Shared solver queues and substitution never live here.
#[derive(Clone)]
pub(super) struct LexicalFacts {
    pub(super) constructor_fields: BTreeMap<(usize, usize), Vec<usize>>,
    pub(super) derived_defaults:
        BTreeMap<(usize, usize), crate::typed::DefaultValue>,
    pub(super) conversions: BTreeMap<(usize, usize), crate::typed::Conversion>,
    pub(super) pattern_equals: BTreeMap<usize, crate::typed::Comparison>,
    pub(super) body_parameters: BTreeMap<(usize, usize), Vec<Type>>,
    pub(super) tests: Vec<crate::typed::Test>,
    pub(super) default_instances:
        BTreeMap<(usize, usize, usize), crate::typed::DeclaredExpression>,
    pub(super) host_uses: BTreeMap<UseSite, ContractUse>,
    pub(super) member_contracts:
        BTreeMap<crate::typed::MemberContractUse, crate::typed::MemberContract>,
    pub(super) member_contract_reads:
        BTreeMap<(usize, usize), Vec<Vec<crate::typed::MemberContractRead>>>,
    pub(super) contract_stages: BTreeMap<(usize, usize), ContractBindingUse>,
    pub(super) contract_refinements: BTreeMap<
        (crate::typed::MemberContractUse, Span, Span, usize, usize),
        Type,
    >,
    pub(super) accesses: BTreeMap<(usize, usize), Vec<crate::typed::Access>>,
    pub(super) roots: BTreeMap<(usize, usize), SavedRoot>,
    pub(super) pattern_types: BTreeMap<usize, Type>,
    pub(super) selected: BTreeMap<(usize, usize), crate::typed::Selected>,
    pub(super) meaning_arguments: BTreeMap<(usize, usize), Vec<Type>>,
    pub(super) main_lifts: Vec<bind::Lift>,
    pub(super) callee_types: BTreeMap<(usize, usize), Type>,
    pub(super) rebuild_types: BTreeMap<(usize, usize), Type>,
    pub(super) rebuilds: BTreeMap<(usize, usize), crate::hir::Rebuild>,
    pub(super) modes: BTreeMap<(usize, usize), crate::hir::Mode>,
    pub(super) types: Vec<Option<Type>>,
    pub(super) entries: Vec<crate::limits::EntryInput>,
    pub(super) checks: Vec<crate::typed::Check>,
    pub(super) casts: Vec<Option<alloc::boxed::Box<crate::typed::Cast>>>,
    pub(super) supplied: BTreeMap<(usize, usize), Vec<(String, SpotSupply)>>,
    pub(super) bound: BTreeMap<(usize, usize), crate::typed::Bound>,
    pub(super) bindings: Vec<Option<Scheme>>,
    pub(super) locals: BTreeMap<(usize, usize), Local>,
    pub(super) claims: Vec<(Type, bool, Vec<Type>)>,
    pub(super) env: Vec<Type>,
}

impl LexicalFacts {
    pub(super) fn capture(state: &State) -> Self {
        Self {
            constructor_fields: state.constructor_fields.clone(),
            derived_defaults: state.derived_defaults.clone(),
            conversions: state.conversions.clone(),
            pattern_equals: state.pattern_equals.clone(),
            body_parameters: state.body_parameters.clone(),
            tests: state.tests.clone(),
            default_instances: state.default_instances.clone(),
            host_uses: state.host_uses.clone(),
            member_contracts: state.member_contracts.clone(),
            member_contract_reads: state.member_contract_reads.clone(),
            contract_stages: state.contract_stages.clone(),
            contract_refinements: state.contract_refinements.clone(),
            accesses: state.accesses.clone(),
            roots: state.roots.clone(),
            pattern_types: state.pattern_types.clone(),
            selected: state.selected.clone(),
            meaning_arguments: state.meaning_arguments.clone(),
            main_lifts: state.main_lifts.clone(),
            callee_types: state.callee_types.clone(),
            rebuild_types: state.rebuild_types.clone(),
            rebuilds: state.rebuilds.clone(),
            modes: state.modes.clone(),
            types: state.types.clone(),
            entries: state.entries.clone(),
            checks: state.checks.clone(),
            casts: state.casts.clone(),
            supplied: state.supplied.clone(),
            bound: state.bound.clone(),
            bindings: state.bindings.clone(),
            locals: state.locals.clone(),
            claims: state.claims.clone(),
            env: state.env.clone(),
        }
    }

    pub(super) fn install(&self, state: &mut State) {
        state.constructor_fields = self.constructor_fields.clone();
        state.derived_defaults = self.derived_defaults.clone();
        state.conversions = self.conversions.clone();
        state.pattern_equals = self.pattern_equals.clone();
        state.body_parameters = self.body_parameters.clone();
        state.tests.clone_from(&self.tests);
        state.default_instances = self.default_instances.clone();
        state.host_uses = self.host_uses.clone();
        state.member_contracts = self.member_contracts.clone();
        state.member_contract_reads = self.member_contract_reads.clone();
        state.contract_stages = self.contract_stages.clone();
        state.contract_refinements = self.contract_refinements.clone();
        state.accesses = self.accesses.clone();
        state.roots = self.roots.clone();
        state.pattern_types = self.pattern_types.clone();
        state.selected = self.selected.clone();
        state.meaning_arguments = self.meaning_arguments.clone();
        state.main_lifts.clone_from(&self.main_lifts);
        state.callee_types = self.callee_types.clone();
        state.rebuild_types = self.rebuild_types.clone();
        state.rebuilds = self.rebuilds.clone();
        state.modes = self.modes.clone();
        state.types.clone_from(&self.types);
        state.entries.clone_from(&self.entries);
        state.checks.clone_from(&self.checks);
        state.casts.clone_from(&self.casts);
        state.supplied = self.supplied.clone();
        state.bound = self.bound.clone();
        state.bindings.clone_from(&self.bindings);
        state.locals = self.locals.clone();
        state.claims.clone_from(&self.claims);
        state.env.clone_from(&self.env);
    }

    pub(super) fn restore_field(
        &self,
        current: &mut Self,
        field: trial::Field,
    ) {
        match field {
            trial::Field::Selection => {
                current.selected.clone_from(&self.selected);
                current.host_uses.clone_from(&self.host_uses);
                current.member_contracts.clone_from(&self.member_contracts);
                current.contract_stages.clone_from(&self.contract_stages);
                current
                    .contract_refinements
                    .clone_from(&self.contract_refinements);
                current
                    .meaning_arguments
                    .clone_from(&self.meaning_arguments);
            }
            trial::Field::DefaultInstances => {
                current
                    .default_instances
                    .clone_from(&self.default_instances);
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct LexicalContext {
    pub(super) owner: LexicalOwner,
    pub(super) resolved: Rc<Resolved>,
    pub(super) self_type: Option<Type>,
    pub(super) home: Option<Origin>,
    pub(super) facts: LexicalFacts,
}

impl Infer<'_> {
    pub(super) fn lexical_context(&self) -> Rc<LexicalContext> {
        Rc::new(LexicalContext {
            owner: self.state.lexical_owner.clone(),
            resolved: self
                .state
                .lexical_resolved
                .clone()
                .unwrap_or_else(|| Rc::new(self.resolved.clone())),
            self_type: self.self_type.clone(),
            home: self.declared_home.clone(),
            facts: LexicalFacts::capture(&self.state),
        })
    }

    pub(super) fn push_owed(&mut self, mut owed: Owed) {
        owed.lexical_owner.clone_from(&self.state.lexical_owner);
        self.state.obligations.push(owed);
    }

    fn queued_lexical_context(
        &self,
        owner: &LexicalOwner,
    ) -> Rc<LexicalContext> {
        self.state
            .lexical_frames
            .iter()
            .rev()
            .find(|frame| same_owner(&frame.owner, owner))
            .cloned()
            .or_else(|| {
                self.state
                    .pending_defaults
                    .iter()
                    .find(|pending| same_owner(&pending.context.owner, owner))
                    .map(|pending| Rc::clone(&pending.context))
            })
            .expect("a queued lexical owner is active, suspended, or pending")
    }

    pub(super) fn with_lexical_owner<R>(
        &mut self,
        owner: &LexicalOwner,
        action: impl FnOnce(&mut Infer<'_>) -> R,
    ) -> R {
        if same_owner(&self.state.lexical_owner, owner) {
            return action(self);
        }
        let target = self.queued_lexical_context(owner);
        let previous = self.lexical_context();
        let before = self.state.trial_lexical_contexts(&previous);
        self.journal_shared_context();
        self.state.lexical_frames.push(Rc::clone(&previous));
        let mut inner = Infer {
            capture_contracts: self.capture_contracts,
            capture_intrinsics: self.capture_intrinsics,
            source_contracts: self.source_contracts.clone(),
            contract_modules: self.contract_modules.clone(),
            module: self.module,
            resolved: &target.resolved,
            declarations: self.declarations,
            files: self.files,
            frame: self.frame,
            visiting: self.visiting.clone(),
            file_cache: self.file_cache,
            indexes: self.indexes.clone(),
            declared_names: self.declared_names.clone(),
            expression_ids: self.expression_ids.clone(),
            operators: self.operators.clone(),
            weak: self.weak,
            state: State::new(Subst::default(), self.module.expressions.len()),
            items: Vec::new(),
            groups: Vec::new(),
            self_type: None,
            declared_home: None,
            declared_claim: None,
            checked_file_scope: self.checked_file_scope.clone(),
            caller_this: self.caller_this,
        };
        target.facts.install(&mut inner.state);
        self.state.move_common(&mut inner.state);
        inner.state.lexical_owner.clone_from(&target.owner);
        inner.state.lexical_resolved = Some(Rc::clone(&target.resolved));
        inner.items = core::mem::take(&mut self.items);
        inner.groups = core::mem::take(&mut self.groups);
        inner.weak = self.weak;
        inner.self_type.clone_from(&target.self_type);
        inner.declared_home.clone_from(&target.home);
        let guard = owner.as_ref().map(|owner| owner.key.clone());
        let pushed = guard
            .as_ref()
            .is_some_and(|key| !inner.state.defaults.contains(key));
        if pushed {
            inner
                .state
                .defaults
                .push(guard.clone().expect("owner guard"));
        }
        let result = action(&mut inner);
        if pushed {
            assert_eq!(inner.state.defaults.pop(), guard);
        }
        assert_eq!(
            inner.state.trials, 0,
            "lexical callbacks close their trials"
        );
        let updated = inner.lexical_context();
        if let Some(frame) = inner
            .state
            .lexical_frames
            .iter_mut()
            .rev()
            .find(|frame| same_owner(&frame.owner, owner))
        {
            *frame = updated;
        } else {
            inner
                .state
                .pending_defaults
                .iter_mut()
                .find(|p| same_owner(&p.context.owner, owner))
                .expect("pending owner")
                .context = updated;
        }
        let caller =
            inner.state.lexical_frames.pop().expect("suspended caller");
        inner.state.move_common(&mut self.state);
        caller.facts.install(&mut self.state);
        self.state.lexical_owner.clone_from(&caller.owner);
        self.state.lexical_resolved = Some(Rc::clone(&caller.resolved));
        self.items = inner.items;
        self.groups = inner.groups;
        self.self_type.clone_from(&caller.self_type);
        self.declared_home.clone_from(&caller.home);
        for old in before {
            self.state.journal(trial::Undo::Capsule(old));
        }
        result
    }
}
