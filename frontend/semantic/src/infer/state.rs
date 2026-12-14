//! Mutable inference state, trial restoration and recorded decisions.
use super::{
    bind, outcome, record, same_owner, trial, ContractBindingUse, Error,
    LexicalContext, LexicalFacts, LexicalOwner, Owed, PendingDefault,
    SavedRoot, Status, Use,
};
use crate::{
    resolve::{Origin, Resolved},
    token::Span,
    typed::{
        binding::{Local, SpotSupply},
        contract::{ContractUse, UseSite},
        Typed,
    },
    types::{Scheme, Subst, Type},
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec, vec::Vec};

/// Everything inference changes. A trial reading ([`trial`]) journals
/// its writes and is kept or restored.
#[doc(hidden)]
pub struct State {
    pub(super) lexical_owner: LexicalOwner,
    pub(super) lexical_resolved: Option<Rc<Resolved>>,
    pub(super) lexical_frames: Vec<Rc<LexicalContext>>,
    pub(super) constructor_fields: BTreeMap<(usize, usize), Vec<usize>>,
    pub(super) derived_defaults:
        BTreeMap<(usize, usize), crate::typed::DefaultValue>,
    pub(super) conversions: BTreeMap<(usize, usize), crate::typed::Conversion>,
    pub(super) pattern_equals: BTreeMap<usize, crate::typed::Comparison>,
    pub(super) body_parameters: BTreeMap<(usize, usize), Vec<Type>>,
    pub(super) tests: Vec<crate::typed::Test>,
    pub(super) pending_defaults: Vec<PendingDefault>,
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
    pub callee_types: BTreeMap<(usize, usize), Type>,
    pub(super) rebuild_types: BTreeMap<(usize, usize), Type>,
    pub(super) rebuilds: BTreeMap<(usize, usize), crate::hir::Rebuild>,
    pub(super) modes: BTreeMap<(usize, usize), crate::hir::Mode>,
    pub(super) subst: Subst,
    pub(super) types: Vec<Option<Type>>,
    /// Each value entering a place: its place type, span and kind, and
    /// whether the place was a type variable when entered.
    pub(super) entries: Vec<crate::limits::EntryInput>,
    pub(super) checks: Vec<crate::typed::Check>,
    pub(super) casts: Vec<Option<alloc::boxed::Box<crate::typed::Cast>>>,
    pub(super) families: Vec<outcome::Pending>,
    /// Marked-pipe rebuilds whose stage result is not known yet.
    pub(super) rebuilding: Vec<outcome::Rebuilding>,
    pub(super) supplied: BTreeMap<(usize, usize), Vec<(String, SpotSupply)>>,
    pub(super) bound: BTreeMap<(usize, usize), crate::typed::Bound>,
    pub(super) defaults: Vec<(Origin, Span)>,
    pub(super) bindings: Vec<Option<Scheme>>,
    /// Lexical bindings by the span of the name that bound them.
    pub(super) locals: BTreeMap<(usize, usize), Local>,
    pub(super) obligations: Vec<Owed>,
    pub(super) solving_dots: bool,
    pub(super) dots_start: usize,
    pub(super) claims: Vec<(Type, bool, Vec<Type>)>,
    pub(super) deriving: Vec<(crate::types::TypeName, Type)>,
    pub(super) lowering: Vec<crate::types::TypeName>,
    pub(super) lowered: BTreeMap<crate::types::TypeName, Type>,
    pub(super) acyclic_types: alloc::collections::BTreeSet<String>,
    pub(super) errors: Vec<Error>,
    pub(super) warnings: Vec<crate::typed::Warning>,
    /// Monomorphic types in scope: parameters and destructured values.
    pub(super) env: Vec<Type>,
    /// Per item, how far its typing is.
    pub(super) status: Vec<Status>,
    /// Uses of impl members inside their own group, unified with
    /// the binding's type at the group's end.
    pub(super) uses: Vec<Use>,
    /// Uses of impl members before their group could be typed, held
    /// monomorphic until it is and then unified with its scheme.
    pub(super) deferred: Vec<Use>,
    /// Writes to undo for the open trials, newest last; empty when none.
    pub(super) journal: Vec<trial::Undo>,
    /// How many trials are open.
    pub(super) trials: usize,
}

impl State {
    /// A fresh state over `subst` for a module of `size` expressions.
    pub(super) fn new(subst: Subst, size: usize) -> Self {
        Self {
            lexical_owner: None,
            lexical_resolved: None,
            lexical_frames: Vec::new(),
            conversions: BTreeMap::new(),
            pattern_equals: BTreeMap::new(),
            body_parameters: BTreeMap::new(),
            tests: Vec::new(),
            subst,
            pending_defaults: Vec::new(),
            default_instances: BTreeMap::new(),
            derived_defaults: BTreeMap::new(),
            constructor_fields: BTreeMap::new(),
            host_uses: BTreeMap::new(),
            member_contracts: BTreeMap::new(),
            member_contract_reads: BTreeMap::new(),
            contract_stages: BTreeMap::new(),
            contract_refinements: BTreeMap::new(),
            accesses: BTreeMap::new(),
            roots: BTreeMap::new(),
            pattern_types: BTreeMap::new(),
            selected: BTreeMap::new(),
            meaning_arguments: BTreeMap::new(),
            main_lifts: Vec::new(),
            callee_types: BTreeMap::new(),
            rebuild_types: BTreeMap::new(),
            rebuilds: BTreeMap::new(),
            modes: BTreeMap::new(),
            types: vec![None; size],
            entries: Vec::new(),
            checks: Vec::new(),
            casts: vec![None; size],
            families: Vec::new(),
            rebuilding: Vec::new(),
            supplied: BTreeMap::new(),
            bound: BTreeMap::new(),
            defaults: Vec::new(),
            bindings: vec![None; size],
            locals: BTreeMap::new(),
            obligations: Vec::new(),
            solving_dots: false,
            dots_start: 0,
            claims: Vec::new(),
            deriving: Vec::new(),
            lowering: Vec::new(),
            lowered: BTreeMap::new(),
            acyclic_types: alloc::collections::BTreeSet::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            env: Vec::new(),
            status: Vec::new(),
            uses: Vec::new(),
            deferred: Vec::new(),
            journal: Vec::new(),
            trials: 0,
        }
    }
}

impl State {
    pub(super) const fn move_common(&mut self, target: &mut Self) {
        core::mem::swap(&mut self.subst, &mut target.subst);
        core::mem::swap(&mut self.obligations, &mut target.obligations);
        core::mem::swap(&mut self.families, &mut target.families);
        core::mem::swap(&mut self.rebuilding, &mut target.rebuilding);
        core::mem::swap(&mut self.status, &mut target.status);
        core::mem::swap(&mut self.uses, &mut target.uses);
        core::mem::swap(&mut self.deferred, &mut target.deferred);
        core::mem::swap(
            &mut self.pending_defaults,
            &mut target.pending_defaults,
        );
        core::mem::swap(&mut self.dots_start, &mut target.dots_start);
        core::mem::swap(&mut self.solving_dots, &mut target.solving_dots);
        core::mem::swap(&mut self.errors, &mut target.errors);
        core::mem::swap(&mut self.warnings, &mut target.warnings);
        core::mem::swap(&mut self.defaults, &mut target.defaults);
        core::mem::swap(&mut self.lowering, &mut target.lowering);
        core::mem::swap(&mut self.lowered, &mut target.lowered);
        core::mem::swap(&mut self.acyclic_types, &mut target.acyclic_types);
        core::mem::swap(&mut self.lexical_frames, &mut target.lexical_frames);
    }

    pub(super) fn trial_lexical_contexts(
        &self,
        live: &Rc<LexicalContext>,
    ) -> Vec<Rc<LexicalContext>> {
        if !self.journaling() {
            return Vec::new();
        }
        // Rollback restores by owner. A suspended or pending copy can
        // still hold older facts for the same invocation.
        let mut before = alloc::vec![Rc::clone(live)];
        let pending = self.pending_defaults.iter().map(|p| &p.context);
        for context in self.lexical_frames.iter().rev().chain(pending) {
            if !before
                .iter()
                .any(|saved| same_owner(&saved.owner, &context.owner))
            {
                before.push(Rc::clone(context));
            }
        }
        before
    }

    /// Restore one exact context, wherever it is currently suspended.
    pub(super) fn restore_capsule(
        &mut self,
        old: &LexicalContext,
        field: Option<trial::Field>,
    ) {
        if same_owner(&self.lexical_owner, &old.owner) {
            if let Some(field) = field {
                let mut facts = LexicalFacts::capture(self);
                old.facts.restore_field(&mut facts, field);
                facts.install(self);
            } else {
                old.facts.install(self);
            }
            return;
        }
        if let Some(frame) = self
            .lexical_frames
            .iter_mut()
            .rev()
            .find(|frame| same_owner(&frame.owner, &old.owner))
        {
            let mut updated = (**frame).clone();
            if let Some(field) = field {
                old.facts.restore_field(&mut updated.facts, field);
            } else {
                updated = old.clone();
            }
            *frame = Rc::new(updated);
            return;
        }
        let pending = self
            .pending_defaults
            .iter_mut()
            .find(|pending| same_owner(&pending.context.owner, &old.owner))
            .expect("a queued default has its lexical context");
        let mut updated = (*pending.context).clone();
        if let Some(field) = field {
            old.facts.restore_field(&mut updated.facts, field);
        } else {
            updated = old.clone();
        }
        pending.context = Rc::new(updated);
    }
}

impl State {
    fn applied_access_decisions(
        &self,
        pending: &[Rc<Typed>],
    ) -> BTreeMap<(usize, usize), Vec<crate::typed::Access>> {
        self.accesses
            .iter()
            .map(|(site, steps)| {
                (
                    *site,
                    steps
                        .iter()
                        .map(|step| {
                            step.applied_preserving(&self.subst, pending)
                        })
                        .collect(),
                )
            })
            .collect()
    }

    fn applied_member_contracts(
        &self,
    ) -> BTreeMap<crate::typed::MemberContractUse, crate::typed::MemberContract>
    {
        let subst = &self.subst;
        self.member_contracts
            .iter()
            .map(|(key, contract)| {
                let mut contract = contract.clone();
                contract.selected = contract.selected.applied(subst);
                contract.meanings = contract
                    .meanings
                    .iter()
                    .map(|ty| subst.apply(ty))
                    .collect();
                contract.receiver = subst.apply(&contract.receiver);
                contract.callable = subst.apply(&contract.callable);
                (key.clone(), contract)
            })
            .collect()
    }

    fn applied_derived_defaults(
        &self,
        pending: &[Rc<Typed>],
    ) -> BTreeMap<(usize, usize), crate::typed::DefaultValue> {
        self.derived_defaults
            .iter()
            .map(|(site, value)| {
                let mut value = value.clone();
                record::apply_default_preserving(
                    &mut value,
                    &self.subst,
                    pending,
                );
                (*site, value)
            })
            .collect()
    }

    pub(super) fn decisions(&self) -> Typed {
        let subst = &self.subst;
        let pending: Vec<_> = self
            .pending_defaults
            .iter()
            .map(|plan| alloc::rc::Rc::clone(&plan.instance.typed))
            .collect();
        let mut bound = self.bound.clone();
        for binding in bound.values_mut() {
            record::apply_bound_preserving(binding, subst, &pending);
        }
        {
            let mut typed = Typed::default();
            typed.host_uses = self
                .host_uses
                .iter()
                .map(|(site, usage)| (*site, usage.applied(subst)))
                .collect();
            typed.member_contract_reads = self.member_contract_reads.clone();
            typed.member_contracts = self.applied_member_contracts();
            typed.constructor_fields = self.constructor_fields.clone();
            typed.derived_defaults = self.applied_derived_defaults(&pending);
            typed.body_parameters = self.body_parameters.clone();
            typed.tests = self
                .tests
                .iter()
                .map(|test| crate::typed::Test {
                    owner: subst.apply(&test.owner),
                    ..test.clone()
                })
                .collect();
            typed.default_instances = self
                .default_instances
                .iter()
                .map(|(site, instance)| {
                    (
                        *site,
                        record::apply_recorded_preserving(
                            instance, subst, &pending,
                        ),
                    )
                })
                .collect();
            typed.rebuild_types = self
                .rebuild_types
                .iter()
                .map(|(site, ty)| (*site, subst.apply(ty)))
                .collect();
            typed.accesses = self.applied_access_decisions(&pending);
            typed.roots = self
                .roots
                .iter()
                .map(|(site, saved)| {
                    (*site, saved.root.applied_preserving(subst, &pending))
                })
                .collect();
            typed.schemes = self
                .locals
                .iter()
                .map(|(site, local)| {
                    (*site, bind::applied(&local.scheme, subst))
                })
                .collect();
            typed.bound = bound;
            typed.pattern_types = self
                .pattern_types
                .iter()
                .map(|(i, t)| (*i, subst.apply(t)))
                .collect();
            typed.meaning_arguments = self
                .meaning_arguments
                .iter()
                .map(|(s, ts)| {
                    (*s, ts.iter().map(|t| subst.apply(t)).collect())
                })
                .collect();
            typed.conversions = self
                .conversions
                .iter()
                .map(|(site, conversion)| (*site, conversion.applied(subst)))
                .collect();
            typed.pattern_equals = self
                .pattern_equals
                .iter()
                .map(|(id, comparison)| (*id, comparison.applied(subst)))
                .collect();
            typed.selected = self
                .selected
                .iter()
                .map(|(site, selected)| {
                    let selected = selected.applied(subst);
                    (*site, selected)
                })
                .collect();
            typed.callee_types = self
                .callee_types
                .iter()
                .map(|(s, t)| (*s, subst.apply(t)))
                .collect();
            typed
        }
    }
}
