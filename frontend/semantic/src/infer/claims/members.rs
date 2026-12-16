//! Claim member signatures, receivers and conformance to member limits.
use super::{Infer, Scope, SelfKind, Vars};
use crate::{
    ast::{Entry, ItemKind, TypeKind},
    token::Span,
    types::{Obligation, Scheme, Type, Var},
};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(in super::super) fn parameter_claims(
        &mut self,
        ty: &Type,
        vars: &mut Vars,
        span: Span,
    ) {
        let Type::Named { name, arguments } = ty else {
            return;
        };
        let Some(module) = self.owner(&name.origin) else {
            return;
        };
        let Some(scope) = self.scope(&name.origin) else {
            return;
        };
        let Some((parameters, _)) = self.type_item(module, &name.name) else {
            return;
        };
        let mut bound_vars = Vars::new(SelfKind::Type(ty.clone()));
        bound_vars.names.extend(
            parameters
                .iter()
                .zip(arguments)
                .map(|(p, a)| (super::last(&p.name), a.clone())),
        );
        for (parameter, head) in parameters.iter().zip(arguments) {
            let Some(bound) = parameter.bound else {
                continue;
            };
            let parts = match &module.types[bound.0].kind {
                TypeKind::Both(parts) => parts.clone(),
                _ => alloc::vec![bound],
            };
            for part in parts {
                let class = self.lower(&scope, part, &mut bound_vars);
                vars.obligations.push(Obligation::Claim {
                    head: head.clone(),
                    class,
                    dot: span,
                });
            }
        }
    }
}

impl<'a> Infer<'a> {
    pub(in super::super) fn supplied_claim_type(
        &mut self,
        module: &crate::ast::Module,
        scope: &Scope<'a>,
        head: &Type,
        ty: crate::ast::TypeId,
        span: Span,
        receiver: bool,
    ) -> Scheme {
        let Type::Named {
            name: owner,
            arguments,
        } = head
        else {
            return Scheme::mono(self.fresh());
        };
        let mut vars = Vars::new(SelfKind::Type(head.clone()));
        if let Some((parameters, _)) = self.type_item(module, &owner.name) {
            vars.names.extend(
                parameters
                    .iter()
                    .zip(arguments)
                    .map(|(p, a)| (super::last(&p.name), a.clone())),
            );
        }
        // signature() reads the outer qualifiers before lowering a type node,
        // so seed the impl's renamed formals before constraints() sees them.
        Self::seed_impl_formals(module, span, arguments, &mut vars);
        let (slots, result, self_slot) = self.signature(scope, ty, &mut vars);
        let self_slot = receiver
            .then(|| self_slot.or_else(|| slots.len().checked_sub(1)))
            .flatten();
        if receiver && self_slot.is_none() {
            self.error(span, super::Reason::NotAFunction);
        }
        let mut parameters: Vec<_> = slots.into_iter().map(|s| s.ty).collect();
        if let Some(slot) = self_slot {
            let receiver = parameters.remove(slot);
            self.unify(head, &receiver, span, span);
        }
        let ty = parameters
            .into_iter()
            .rev()
            .fold(result, |r, p| Type::function(p, r));
        Scheme {
            ty,
            obligations: vars.obligations,
            ..Scheme::mono(Type::Unit)
        }
    }

    fn seed_impl_formals(
        module: &crate::ast::Module,
        span: Span,
        arguments: &[Type],
        vars: &mut Vars,
    ) {
        for entry in &module.entries {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Impl { target, .. } = &item.kind else {
                continue;
            };
            if item.span.start > span.start || span.end > item.span.end {
                continue;
            }
            let TypeKind::Named {
                arguments: formals, ..
            } = &module.types[target.0].kind
            else {
                break;
            };
            for (formal, actual) in formals.iter().zip(arguments) {
                let TypeKind::Named { name, arguments } =
                    &module.types[formal.0].kind
                else {
                    continue;
                };
                let name = super::last(name);
                if arguments.is_empty()
                    && !vars.names.iter().any(|(n, _)| *n == name)
                {
                    vars.names.push((name, actual.clone()));
                }
            }
            break;
        }
    }
}

impl Infer<'_> {
    /// Member-local variables are promises, not choices for the impl.
    pub(in super::super) fn universal_member(
        &self,
        class: &Type,
        head: &Type,
        expected: &Type,
        actual: &Type,
    ) -> Type {
        let mut fixed = Vec::new();
        head.variables(&mut fixed);
        class.variables(&mut fixed);
        let mut variables = Vec::new();
        expected.variables(&mut variables);
        let mut replacements: Vec<_> = variables
            .into_iter()
            .filter(|v| !fixed.contains(v))
            .map(|v| (v, Type::Rigid(alloc::format!("member{}", v.0))))
            .collect();
        // Sequence also admits the head's own number parameter.
        if super::is_prelude(class, "Sequence") {
            if let Some((var, supplied)) =
                self.sequence_member_length(head, expected, actual)
            {
                replacements.retain(|(v, _)| *v != var);
                replacements.push((var, supplied));
            }
        }
        crate::types::replace(expected, &replacements)
    }

    fn sequence_member_length(
        &self,
        head: &Type,
        expected: &Type,
        actual: &Type,
    ) -> Option<(Var, Type)> {
        let (
            Type::Function { parameter, .. },
            Type::Function {
                parameter: source,
                result,
            },
        ) = (expected, actual)
        else {
            return None;
        };
        let mut trial = self.state.subst.clone();
        trial.unify(result, head).ok()?;
        let (
            Type::Array { length, .. },
            Type::Array {
                length: supplied, ..
            },
            Type::Named { name, arguments },
        ) = (&**parameter, trial.apply(source), head)
        else {
            return None;
        };
        let own = self
            .owner(&name.origin)
            .and_then(|m| self.type_item(m, &name.name))
            .is_some_and(|(ps, _)| {
                ps.iter()
                    .zip(arguments)
                    .any(|(p, a)| !p.name.is_uppercase() && *a == *supplied)
            });
        if !own {
            return None;
        }
        let Type::Var(var) = &**length else {
            return None;
        };
        Some((*var, *supplied))
    }

    /// A member limit's type with the receiver at its slot.
    pub(super) fn receiving(
        &mut self,
        expected: &Type,
        slot: Option<usize>,
        head: &Type,
    ) -> Type {
        slot.map_or_else(
            || expected.clone(),
            |slot| {
                let (mut parameters, result) = self
                    .peel(expected, slot)
                    .unwrap_or_else(|| (Vec::new(), expected.clone()));
                parameters.push(head.clone());
                parameters
                    .into_iter()
                    .rev()
                    .fold(result, |r, p| Type::function(p, r))
            },
        )
    }

    /// A member meets a member limit as a function value enters a place
    /// (07-checks §What is known 8): proved, or a check error. A member
    /// with a body is proved by what it is known as, with the other
    /// entries; one without is known by its declared limits.
    /// `value` is the member's body with the limit's whole type, its
    /// receiver included.
    pub(in super::super) fn check_member_type(
        &mut self,
        expected: &Type,
        actual: &Type,
        (span, other): (Span, Span),
        value: Option<(crate::ast::ExprId, Type)>,
    ) {
        self.compare_member_type(expected, actual, (span, other), value, false);
    }

    pub(in super::super) fn check_declared_member_type(
        &mut self,
        expected: &Type,
        actual: &Type,
        span: Span,
    ) {
        self.compare_member_type(expected, actual, (span, span), None, true);
    }

    fn compare_member_type(
        &mut self,
        expected: &Type,
        actual: &Type,
        (span, other): (Span, Span),
        value: Option<(crate::ast::ExprId, Type)>,
        declaration: bool,
    ) {
        let expected = self.apply(expected);
        let actual = self.apply(actual);
        let errors = self.state.errors.len();
        self.unify(&expected, &actual, span, other);
        if self.state.errors.len() != errors || limits_fit(&actual, &expected) {
            return;
        }
        if let Some((value, whole)) = value {
            self.state.entries.push((
                value,
                whole,
                span,
                crate::typed::Place::Result,
                false,
                None,
            ));
            return;
        }
        let message = match crate::limits::function_proved(
            &self.limit_inputs(),
            &expected,
            &actual,
        ) {
            Some(true) => return,
            Some(false) if declaration => alloc::format!(
                "member type {} does not meet the limits of {}",
                actual.beside(&expected),
                expected.beside(&actual)
            ),
            None if declaration => alloc::format!(
                "cannot prove that member type {} meets the limits of {}",
                actual.beside(&expected),
                expected.beside(&actual)
            ),
            Some(false) => alloc::format!("refuted entry against {expected}"),
            None => {
                alloc::format!("unproved function entry against {expected}")
            }
        };
        self.error(span, super::Reason::Limit { message });
    }
}

impl Infer<'_> {
    pub(in super::super) fn claim_receiver(
        &mut self,
        class: &Type,
        head: &Type,
        member: &str,
    ) -> bool {
        let mut parts = Vec::new();
        self.claim_parts(class, head, &mut parts);
        parts.iter().any(|part| {
            let Type::Named { name, .. } = part else { return false };
            self.owner(&name.origin).is_some_and(|module| module.entries.iter().any(|entry| {
                matches!(entry, Entry::Item(item) if matches!(&item.kind,
                    ItemKind::Type { name: n, limits, .. } if super::last(n) == name.name && limits.iter().any(|limit| matches!(limit,
                        crate::ast::Limit::Member { name, .. } if super::last(name) == member && name.segments.first().is_some_and(|n| n == "self")))))
            }))
        })
    }
}

impl Infer<'_> {
    pub(in super::super) fn constrain_claim_member(
        &mut self,
        class: &Type,
        head: &Type,
        required: &[Obligation],
        item: &super::Item,
        other: Span,
    ) {
        let super::Key::Member(_, name) = &item.key else {
            return;
        };
        let Some(expected) = required.iter().find_map(|r| match r {
            Obligation::Member { name: n, ty, .. } if n == name => Some(ty),
            _ => None,
        }) else {
            return;
        };
        let slot = item.heads.as_ref().and_then(|heads| {
            heads.iter().position(|h| h.name.as_deref() == Some("self"))
        });
        if self.claim_receiver(class, head, name) != slot.is_some() {
            self.block_error(item.site, class, "has the wrong receiver");
            return;
        }
        let expected = self.receiving(expected, slot, head);
        let value = match &item.body {
            Some(super::Body::Value(value)) => Some((*value, expected.clone())),
            _ => None,
        };
        self.check_member_type(&expected, &item.ty, (item.site, other), value);
    }
}

// A supplied value may promise stronger results, but must accept every
// parameter admitted by the required member, including nested places.
pub(super) fn limits_fit(actual: &Type, expected: &Type) -> bool {
    match (actual, expected) {
        (Type::Var(_), _) | (_, Type::Var(_)) => true,
        (Type::Limited { name: a, .. }, Type::Limited { name: e, .. }) => {
            a == e
        }
        (_, Type::Limited { .. }) => false,
        (Type::Limited { meaning, .. }, _) => limits_fit(meaning, expected),
        (
            Type::Function {
                parameter: ap,
                result: ar,
            },
            Type::Function {
                parameter: ep,
                result: er,
            },
        ) => limits_fit(ep, ap) && limits_fit(ar, er),
        (
            Type::Named { arguments: a, .. },
            Type::Named { arguments: e, .. },
        )
        | (Type::Tuple(a), Type::Tuple(e))
        | (Type::Either(a), Type::Either(e)) => {
            a.iter().zip(e).all(|(a, e)| limits_fit(a, e))
        }
        (Type::Array { element: a, .. }, Type::Array { element: e, .. }) => {
            limits_fit(a, e)
        }
        _ => true,
    }
}
