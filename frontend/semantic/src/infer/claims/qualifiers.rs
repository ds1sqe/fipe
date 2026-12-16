//! Checks for the qualifiers required by a claim member's contract.
use super::{derived, Infer, Reason, SelfKind, Vars};
use crate::{
    ast::{Entry, ItemKind, TypeKind},
    token::Span,
    types::{Obligation, Scheme, Type},
};
use alloc::vec::Vec;

/// A trial can stop on the member signature before it checks prerequisites.
pub(in super::super) struct QualifierProblem {
    class: Type,
    cause: Option<Reason>,
}

impl QualifierProblem {
    pub(in super::super) fn declaration_reason(self) -> Reason {
        self.cause.unwrap_or_else(|| Reason::ClaimBlock {
            claim: self.class,
            problem: "has stronger member prerequisites".into(),
        })
    }
}

impl Infer<'_> {
    pub(super) fn check_claim_qualifiers(
        &mut self,
        head: &Type,
        class: &Type,
        name: &str,
        expected: (&Type, &Type),
        actual: &Scheme,
        span: Span,
    ) {
        if let Some(problem) = self
            .claim_qualifier_problem(head, class, name, expected, actual, span)
        {
            self.block_error(
                span,
                &problem.class,
                "has stronger member prerequisites",
            );
        }
    }

    /// Check a member's prerequisites independently of callers and body checks.
    /// The inner journal is restored before putting the original queues back:
    /// obligation flag indices in each journal then always name their own queue.
    pub(in super::super) fn claim_qualifier_problem(
        &mut self,
        head: &Type,
        class: &Type,
        name: &str,
        expected: (&Type, &Type),
        actual: &Scheme,
        span: Span,
    ) -> Option<QualifierProblem> {
        if actual.obligations.is_empty() && actual.literals.is_empty() {
            return None;
        }
        assert!(
            !self.state.solving_dots,
            "claim conformance inside a solver"
        );
        let obligations = core::mem::take(&mut self.state.obligations);
        let families = core::mem::take(&mut self.state.families);
        let rebuilding = core::mem::take(&mut self.state.rebuilding);
        let claims = core::mem::take(&mut self.state.claims);
        let dots_start = core::mem::replace(&mut self.state.dots_start, 0);
        let snapshot = self.snapshot();
        let errors = self.state.errors.len();
        let mut variables = Vec::new();
        let head = self.apply(head);
        let class = self.apply(class);
        head.variables(&mut variables);
        class.variables(&mut variables);
        let rigid: Vec<_> = variables
            .into_iter()
            .map(|v| (v, Type::Rigid(alloc::format!("claim{}", v.0))))
            .collect();
        let head = crate::types::replace(&head, &rigid);
        let class = crate::types::replace(&class, &rigid);
        let contract = crate::types::replace(&self.apply(expected.1), &rigid);
        let expected = crate::types::replace(&self.apply(expected.0), &rigid);
        // Built-in sequence derivation is conditional on its elements, unlike
        // an explicit universal user claim. Reuse that existing contract.
        if matches!(&head, Type::Named { name, .. } if name.origin == crate::resolve::Origin::Prelude && matches!(name.name.as_str(), "Vec" | "Deque"))
            && derived(&class).is_some()
        {
            self.derive_claim(&head, &class, name, span);
            for owed in &mut self.state.obligations {
                owed.solved = true;
                owed.assumed = true;
            }
        }
        let mut premises = Vars::new(SelfKind::Type(head.clone()));
        self.parameter_claims(&head, &mut premises, span);
        self.parameter_claims(&class, &mut premises, span);
        let mut parts = Vec::new();
        self.claim_parts(&class, &head, &mut parts);
        premises.obligations.extend(parts.into_iter().map(|class| {
            Obligation::Claim {
                head: head.clone(),
                class,
                dot: span,
            }
        }));
        self.contract_qualifiers(
            &class,
            &head,
            name,
            &contract,
            &mut premises.obligations,
            &mut Vec::new(),
        );
        for obligation in premises.obligations {
            let mut owed = super::Owed::new(obligation, span);
            owed.assumed = true;
            owed.solved = true;
            self.push_owed(owed);
        }
        let mut scheme = actual.clone();
        scheme.ty = crate::types::replace(&self.apply(&scheme.ty), &rigid);
        scheme.obligations = scheme
            .obligations
            .into_iter()
            .map(|o| o.map(|t| crate::types::replace(&self.apply(t), &rigid)))
            .collect();
        for (head, _, _) in &mut scheme.literals {
            *head = crate::types::replace(&self.apply(head), &rigid);
        }
        let (actual, _) = self.instantiate_with_meanings(&scheme, span);
        self.unify(&expected, &actual, span, span);
        let before_dots = self.state.errors.len();
        self.dots();
        let problem = self.qualifier_result(class, errors, before_dots);
        self.restore(snapshot);
        if let Some(site) = &mut self.declared_claim {
            site.restore_sources(&mut self.state.errors);
        }
        self.state.obligations = obligations;
        self.state.families = families;
        self.state.rebuilding = rebuilding;
        self.state.claims = claims;
        self.state.dots_start = dots_start;
        problem
    }

    fn qualifier_result(
        &self,
        class: Type,
        start: usize,
        before_dots: usize,
    ) -> Option<QualifierProblem> {
        let error = self.state.errors.get(start);
        if error.is_none() && self.state.obligations.iter().all(|o| o.solved) {
            return None;
        }
        let cause = error
            .filter(|e| {
                start != before_dots
                    || !matches!(
                        e.reason,
                        Reason::MissingClaim { .. }
                            | Reason::MissingMember { .. }
                    )
            })
            .map(|e| e.reason.clone());
        Some(QualifierProblem { class, cause })
    }

    /// The selected required member's qualifiers, including inherited contracts.
    fn contract_qualifiers(
        &mut self,
        class: &Type,
        head: &Type,
        member: &str,
        expected: &Type,
        found: &mut Vec<Obligation>,
        visiting: &mut Vec<crate::types::TypeName>,
    ) {
        let Type::Named { name, arguments } = class else {
            return;
        };
        if visiting.contains(name) {
            return;
        }
        let (Some(module), Some(scope)) =
            (self.owner(&name.origin), self.scope(&name.origin))
        else {
            return;
        };
        visiting.push(name.clone());
        for entry in self.type_entries(module, &name.name) {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Type {
                parameters,
                base,
                limits,
                members: None,
                ..
            } = &item.kind
            else {
                continue;
            };
            let mut vars = Vars::new(SelfKind::Type(head.clone()));
            for (index, p) in parameters.iter().enumerate() {
                let argument =
                    arguments.get(index).cloned().unwrap_or_else(|| {
                        match p.default {
                            Some(id) => self.lower(&scope, id, &mut vars),
                            None => self.fresh(),
                        }
                    });
                vars.names.push((super::last(&p.name), argument));
            }
            if let Some(base) = base {
                let bases = match &module.types[base.0].kind {
                    TypeKind::Both(xs) => xs.clone(),
                    _ => alloc::vec![*base],
                };
                for base in bases {
                    let base = self.lower(&scope, base, &mut vars);
                    self.contract_qualifiers(
                        &base, head, member, expected, found, visiting,
                    );
                }
            }
            for limit in limits {
                if let crate::ast::Limit::Member { name, ty, .. } = limit {
                    if super::last(name) == member {
                        let ty = self.lower(&scope, *ty, &mut vars);
                        self.unify(expected, &ty, name.span, name.span);
                    }
                }
            }
            found.extend(vars.obligations);
        }
        visiting.pop();
    }
}
