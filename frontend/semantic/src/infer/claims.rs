//! Named limits are satisfied by claims on the subject's meaning.
mod blocks;
pub(super) use blocks::base_names;
mod members;
mod qualifiers;
mod type_defaults;

use super::lower::{Scope, SelfKind, Vars};
use super::{
    is_prelude, last, lower, prelude, Body, Infer, Item, Key, Owed, Reason,
    Status,
};
use crate::{
    ast::{Entry, ItemKind, TypeKind},
    limits::meanings::meaning,
    token::Span,
    types::{Obligation, Scheme, Type},
};
use alloc::vec::Vec;

/// Prefix of the rigid parameters that only the generic derivation proof
/// creates. A run-time default exists for no other rigid parameter.
const DERIVE_RIGID: &str = "$derive";

impl Infer<'_> {
    pub(super) fn trim_claims(&mut self, scheme: &mut Scheme) {
        for obligation in &mut scheme.obligations {
            if let Obligation::Claim { head, class, .. } = obligation {
                *class = self.claim_type(class, head, true);
            }
        }
        let claims: Vec<_> = scheme
            .obligations
            .iter()
            .filter_map(|o| match o {
                Obligation::Claim { head, class, .. } => {
                    let mut parts = Vec::new();
                    self.claim_parts(class, head, &mut parts);
                    Some((head.clone(), class.clone(), parts))
                }
                Obligation::Member { .. } => None,
            })
            .collect();
        scheme.obligations.retain(|o| match o {
            Obligation::Claim { head, class, .. } => {
                let mut others = claims
                    .iter()
                    .filter(|(h, c, _)| h == head && c != class)
                    .peekable();
                others.peek().is_none() || {
                    let class = self.claim_type(class, head, false);
                    !others.any(|(_, _, parts)| parts.contains(&class))
                }
            }
            Obligation::Member { .. } => true,
        });
    }

    pub(super) fn claim_type(
        &mut self,
        class: &Type,
        head: &Type,
        trim: bool,
    ) -> Type {
        let Type::Named { name, arguments } = class else {
            return class.clone();
        };
        let Some(module) = self.owner(&name.origin) else {
            return class.clone();
        };
        let Some(scope) = self.scope(&name.origin) else {
            return class.clone();
        };
        let Some((parameters, _)) = self.type_item(module, &name.name) else {
            return class.clone();
        };
        let mut vars = Vars::new(SelfKind::Type(head.clone()));
        let mut args = Vec::new();
        let mut defaults = Vec::new();
        for (index, parameter) in parameters.iter().enumerate() {
            let default =
                parameter.default.map(|d| self.lower(&scope, d, &mut vars));
            let argument = arguments
                .get(index)
                .cloned()
                .or_else(|| default.clone())
                .unwrap_or_else(|| self.fresh());
            vars.names
                .push((super::last(&parameter.name), argument.clone()));
            args.push(argument);
            defaults.push(default);
        }
        if trim {
            while args
                .last()
                .zip(defaults.last())
                .is_some_and(|(a, d)| d.as_ref() == Some(a))
            {
                args.pop();
                defaults.pop();
            }
        }
        Type::named(name.origin.clone(), &name.name, args)
    }

    /// A combination also claims each of its named parts.
    pub(super) fn claim_parts(
        &mut self,
        class: &Type,
        head: &Type,
        found: &mut Vec<Type>,
    ) {
        let class = self.claim_type(class, head, false);
        if found.contains(&class) {
            return;
        }
        found.push(class.clone());
        let Type::Named { name, arguments } = &class else {
            return;
        };
        let Some(module) = self.owner(&name.origin) else {
            return;
        };
        let Some(scope) = self.scope(&name.origin) else {
            return;
        };
        for entry in self.type_entries(module, &name.name) {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Type {
                name: n,
                parameters,
                base: Some(base),
                members: None,
                ..
            } = &item.kind
            else {
                continue;
            };
            if super::last(n) != name.name {
                continue;
            }
            let mut vars = Vars::new(SelfKind::Type(head.clone()));
            vars.names.extend(
                parameters
                    .iter()
                    .zip(arguments)
                    .map(|(p, a)| (super::last(&p.name), a.clone())),
            );
            let parts = match &module.types[base.0].kind {
                TypeKind::Both(parts) => parts.clone(),
                _ => alloc::vec![*base],
            };
            for part in parts {
                let part = self.lower(&scope, part, &mut vars);
                self.claim_parts(&part, head, found);
            }
        }
    }
}

impl Infer<'_> {
    /// Listed claims and blocks are read only in the meaning's own scopes.
    pub(super) fn claims(
        &mut self,
        head: &Type,
        ready_only: bool,
    ) -> Vec<Type> {
        let head = meaning(head);
        if matches!(head, Type::Array { .. }) {
            return self.array_members(head, None, Span::default()).0;
        }
        if let Some((_, _, claims)) = self
            .state
            .claims
            .iter()
            .find(|(h, r, _)| h == head && *r == ready_only)
        {
            return claims.clone();
        }
        let Type::Named { name, arguments } = head else {
            return Vec::new();
        };
        let Some(module) = self.owner(&name.origin) else {
            return Vec::new();
        };
        let Some(scope) = self.scope(&name.origin) else {
            return Vec::new();
        };
        let mut listed = Vec::new();
        let mut shaped = false;
        for entry in self.type_entries(module, &name.name) {
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Type {
                name: n,
                parameters,
                base,
                members,
                ..
            } = &item.kind
            else {
                continue;
            };
            if super::last(n) != name.name {
                continue;
            }
            shaped = members.is_some();
            let mut vars = Vars::new(SelfKind::Type(head.clone()));
            vars.names.extend(
                parameters
                    .iter()
                    .zip(arguments)
                    .map(|(p, a)| (super::last(&p.name), a.clone())),
            );
            if let Some(base) = base.filter(|_| shaped) {
                let parts = match &module.types[base.0].kind {
                    TypeKind::Both(parts) => parts.clone(),
                    _ => alloc::vec![base],
                };
                for part in parts {
                    let class = self.lower(&scope, part, &mut vars);
                    if !self
                        .member_limits(
                            &class,
                            head,
                            Span::default(),
                            &mut Vec::new(),
                        )
                        .is_empty()
                    {
                        self.claim_parts(&class, head, &mut listed);
                    }
                }
            }
        }
        let mut blocks = self.written_claims(head);
        if !shaped {
            let mut parts = Vec::new();
            self.claim_parts(head, head, &mut parts);
            for part in parts {
                let required = self.member_limits(
                    &part,
                    head,
                    Span::default(),
                    &mut Vec::new(),
                );
                if !required.is_empty() && required.iter().all(|r| matches!(r, Obligation::Member { name, ty, .. } if derived(&part) == Some("eq") || (self.claim_receiver(&part, head, name) && !super::dot::contains_type(ty, head)))) && !blocks.contains(&part) {
                    blocks.push(part);
                }
            }
            self.state
                .claims
                .push((head.clone(), ready_only, blocks.clone()));
            return blocks;
        }
        if ready_only {
            listed.retain(|c| {
                blocks.contains(c)
                    || self.derivable(c, head)
                    || self.claim_members_available(head, c)
            });
        }
        self.state
            .claims
            .push((head.clone(), ready_only, listed.clone()));
        listed
    }

    fn written_claims(&mut self, head: &Type) -> Vec<Type> {
        let Type::Named { name, arguments } = head else {
            return Vec::new();
        };
        let mut blocks = Vec::new();
        for (module, scope) in self.impl_scopes(&name.origin, &name.name) {
            for entry in self.type_entries(module, &name.name) {
                let Entry::Item(item) = entry else { continue };
                let ItemKind::Impl {
                    target,
                    claim: Some(claim),
                    ..
                } = &item.kind
                else {
                    continue;
                };
                if super::lower::named(module, *target).as_deref()
                    != Some(&name.name)
                {
                    continue;
                }
                if !self.impl_owner(&scope, *target, head) {
                    continue;
                }
                let mut vars = Vars::new(SelfKind::Type(head.clone()));
                if let Some((params, _)) = self
                    .type_item(self.owner(&name.origin).unwrap(), &name.name)
                {
                    vars.names.extend(
                        params
                            .iter()
                            .zip(arguments)
                            .map(|(p, a)| (super::last(&p.name), a.clone())),
                    );
                }
                let class = self.lower(&scope, *claim, &mut vars);
                self.claim_parts(&class, head, &mut blocks);
            }
        }
        blocks
    }

    fn derivable(&mut self, class: &Type, head: &Type) -> bool {
        let mut parts = Vec::new();
        self.claim_parts(class, head, &mut parts);
        parts.iter().all(|part| {
            if derived(part).is_some() { return true; }
            let Type::Named { name, .. } = part else { return false };
            self.owner(&name.origin).is_some_and(|module| module.entries.iter().any(|e| matches!(e, Entry::Item(crate::ast::Item { kind: ItemKind::Type { name: n, members: None, base: Some(_), limits, .. }, .. }) if super::last(n) == name.name && limits.is_empty())))
        })
    }

    pub(super) fn claim_member_count(
        &mut self,
        head: &Type,
        class: &Type,
        member: &str,
    ) -> usize {
        let Type::Named { name: owner, .. } = head else {
            return 0;
        };
        let mut parts = Vec::new();
        self.claim_parts(class, head, &mut parts);
        let mut count = 0;
        for (module, scope) in self.impl_scopes(&owner.origin, &owner.name) {
            for entry in self.type_entries(module, &owner.name) {
                let Entry::Item(item) = entry else { continue };
                let ItemKind::Impl {
                    target,
                    claim: Some(id),
                    members,
                } = &item.kind
                else {
                    continue;
                };
                if super::lower::named(module, *target).as_deref()
                    != Some(&owner.name)
                {
                    continue;
                }
                if !self.impl_owner(&scope, *target, head) {
                    continue;
                }
                let mut vars = Vars::new(SelfKind::Type(head.clone()));
                let other = self.lower(&scope, *id, &mut vars);
                let other = self.claim_type(&other, head, false);
                let mut other_parts = Vec::new();
                self.claim_parts(&other, head, &mut other_parts);
                if parts.contains(&other) || other_parts.contains(class) {
                    count += members.iter().filter(|m| matches!(m, crate::ast::ImplMember::Named { name, .. } if super::last(name) == member)).count();
                }
            }
        }
        count
    }

    fn claim_members_available(&mut self, head: &Type, class: &Type) -> bool {
        let mut parts = Vec::new();
        self.claim_parts(class, head, &mut parts);
        let required =
            self.member_limits(class, head, Span::default(), &mut Vec::new());
        !required.is_empty()
            && required.iter().all(|r| match r {
                Obligation::Member { name, .. } => {
                    self.claim_member_count(head, class, name) > 0
                        || parts
                            .iter()
                            .any(|p| derived(p) == Some(name.as_str()))
                }
                Obligation::Claim { .. } => false,
            })
    }

    pub(super) fn has_claim(&mut self, head: &Type, class: &Type) -> bool {
        let class = self.claim_type(class, head, false);
        ((matches!(head, Type::Array { .. } | Type::Unit)
            || matches!(head, Type::Tuple(_))
                && !super::is_prelude(&class, "Default"))
            && derived(&class).is_some())
            || self.claims(head, true).contains(&class)
    }

    pub(super) fn require_claim(&mut self, head: Type, class: Type, dot: Span) {
        let parts = self.combination_parts(&class, &head);
        if !parts.is_empty() {
            for part in parts {
                self.require_claim(head.clone(), part, dot);
            }
            return;
        }
        self.push_owed(super::Owed::new(
            Obligation::Claim { head, class, dot },
            dot,
        ));
    }

    pub(super) fn claim(&mut self, owed: &super::Owed) {
        let Obligation::Claim { head, class, dot } = &owed.obligation else {
            return;
        };
        let original = self.apply(head);
        let head = meaning(&original).clone();
        let class = self.claim_type(&self.apply(class), &head, false);
        let dot = if *dot == Span::default() {
            owed.span
        } else {
            *dot
        };
        let parts = self.combination_parts(&class, &head);
        if !parts.is_empty() {
            for part in parts {
                self.require_claim(head.clone(), part, dot);
            }
            return;
        }
        if derived(&class).is_some() {
            match &head {
                Type::Array { element, .. } => {
                    self.require_claim((**element).clone(), class, dot);
                    return;
                }
                Type::Tuple(parts) if !super::is_prelude(&class, "Default") => {
                    for part in parts {
                        self.require_claim(part.clone(), class.clone(), dot);
                    }
                    return;
                }
                Type::Unit => return,
                _ => {}
            }
        }
        if self.array_claim(&head, &class, dot) {
            return;
        }
        let mut candidates = self.claim_candidates(&head);
        candidates.retain(|candidate| matches!((&class,candidate), (Type::Named { name: a, .. },Type::Named { name: b, .. }) if a == b));
        if candidates.len() > 1 {
            let sources: Vec<_> = candidates
                .iter()
                .filter_map(|c| match c {
                    Type::Named { arguments, .. } => arguments.first().cloned(),
                    _ => None,
                })
                .collect();
            let source = match &class {
                Type::Named { arguments, .. } => {
                    arguments.first().cloned().unwrap_or_else(|| self.fresh())
                }
                _ => self.fresh(),
            };
            let Some(index) =
                self.choose_meaning(&source, &sources, &head, dot)
            else {
                return;
            };
            candidates = alloc::vec![candidates[index].clone()];
        }
        if let [selected] = candidates.as_slice() {
            if self.state.subst.unify(&class, selected).is_err() {
                self.error(
                    dot,
                    super::Reason::MissingClaim {
                        ty: head,
                        claim: class,
                    },
                );
                return;
            }
            if self.written_items_at_word(owed, &head, &class, dot) {
                return;
            }
            if let Some(literal) = owed.literal.clone() {
                if matches!(&head, Type::Named { name, .. } if name.origin == crate::resolve::Origin::Prelude)
                {
                    self.check_literal(literal, &original, owed.span, dot);
                }
            }
            if !matches!(head, Type::Rigid(_)) {
                if let Some(member) = derived(selected) {
                    self.derive_claim(&head, selected, member, dot);
                }
            }
        } else if candidates.len() > 1 {
            self.error(
                dot,
                super::Reason::Conversion {
                    source: None,
                    target: head,
                    candidates,
                },
            );
        } else {
            self.missing_claim(owed, &original, head, class, dot);
        }
    }

    /// A prelude list function's `Items` obligation discharged by a
    /// written claim: the prelude's list functions are natives over
    /// sequences, and none walks a written claim through its `fold` row.
    fn written_items_at_word(
        &mut self,
        owed: &super::Owed,
        head: &Type,
        class: &Type,
        dot: Span,
    ) -> bool {
        let (Some(word), Type::Named { name, .. }) = (&owed.prelude_word, head)
        else {
            return false;
        };
        if name.origin == crate::resolve::Origin::Prelude
            || !super::is_prelude(class, "Items")
        {
            return false;
        }
        self.error(
            dot,
            super::Reason::Limit {
                message: alloc::format!(
                    "prelude list functions run over arrays, Vec and Deque; \
                     `{}`'s written `Items` claim is not walked by `{word}`",
                    name.name
                ),
            },
        );
        true
    }

    fn missing_claim(
        &mut self,
        owed: &super::Owed,
        original: &Type,
        head: Type,
        class: Type,
        dot: Span,
    ) {
        if let Some(literal) = owed
            .literal
            .clone()
            .filter(|_| owed.literal_argument && owed.span != dot)
        {
            self.check_literal(literal, original, owed.span, dot);
            if let Some(super::Error {
                reason:
                    super::Reason::Mismatch {
                        expected, actual, ..
                    },
                ..
            }) = self.state.errors.last_mut()
            {
                core::mem::swap(expected, actual);
            }
        } else {
            self.error(
                dot,
                super::Reason::MissingClaim {
                    ty: head,
                    claim: class,
                },
            );
        }
    }

    fn claim_candidates(&mut self, head: &Type) -> Vec<Type> {
        if matches!(head, Type::Rigid(_)) {
            let assumptions: Vec<_> = self
                .state
                .obligations
                .iter()
                .filter_map(|o| match &o.obligation {
                    Obligation::Claim { head: h, class, .. }
                        if o.assumed && h == head =>
                    {
                        Some(class.clone())
                    }
                    _ => None,
                })
                .collect();
            let mut candidates = Vec::new();
            for assumed in assumptions {
                self.claim_parts(&assumed, head, &mut candidates);
            }
            candidates
        } else {
            self.claims(head, true)
        }
    }

    /// Prove a generic declaration with only its own parameter bounds. A
    /// concrete receiver may have more claims than the owner promises.
    pub(super) fn generic_derivation_ready(
        &mut self,
        head: &Type,
        class: &Type,
        member: &str,
        span: Span,
    ) -> Option<bool> {
        let Type::Named { name, .. } = head else {
            return None;
        };
        // Prelude containers derive conditionally for their actual elements.
        if name.origin == crate::resolve::Origin::Prelude {
            return None;
        }
        let (parameters, _) = self
            .owner(&name.origin)
            .and_then(|module| self.type_item(module, &name.name))
            .filter(|(params, members)| {
                !params.is_empty() && members.is_some()
            })?;
        if self
            .state
            .deriving
            .iter()
            .any(|(n, c)| n == name && c == class)
        {
            return Some(true);
        }
        let obligations = core::mem::take(&mut self.state.obligations);
        let snapshot = self.snapshot();
        self.state.deriving.push((name.clone(), class.clone()));
        let arguments = parameters
            .iter()
            .map(|_| {
                Type::Rigid(alloc::format!(
                    "{DERIVE_RIGID}{}",
                    self.state.subst.fresh().0
                ))
            })
            .collect();
        let owner = Type::named(name.origin.clone(), &name.name, arguments);
        let errors = self.state.errors.len();
        self.assume_parameter_claims(&owner, span);
        let mut next = self.state.obligations.len();
        let available = if member == "default" {
            self.default_available(&owner)
        } else {
            self.require_derived_parts(&owner, class, span).is_some()
        };
        while self.state.errors.len() == errors
            && next < self.state.obligations.len()
        {
            let owed = self.state.obligations[next].clone();
            self.claim(&owed);
            next += 1;
        }
        let ready = available && self.state.errors.len() == errors;
        self.state.deriving.pop();
        self.restore(snapshot);
        self.state.obligations = obligations;
        Some(ready)
    }

    fn derive_claim(
        &mut self,
        head: &Type,
        class: &Type,
        member: &str,
        span: Span,
    ) {
        // A written block supplies the implementation; otherwise its parts
        // carry the derivation's claim obligations.
        let Type::Named { name, arguments } = head else {
            return;
        };
        if name.origin == crate::resolve::Origin::Prelude
            && matches!(name.name.as_str(), "Vec" | "Deque")
            && member != "default"
        {
            for argument in arguments {
                let present = self.state.obligations.iter().any(|o| matches!(&o.obligation, Obligation::Claim { head: h, class: c, .. } if self.apply(h) == *argument && c == class));
                if !present {
                    self.require_claim(argument.clone(), class.clone(), span);
                }
            }
            return;
        }
        if self.claim_member_count(head, class, member) > 0 {
            return;
        }
        match self.generic_derivation_ready(head, class, member, span) {
            Some(false) => {
                self.block_error(
                    span,
                    class,
                    "cannot derive this member from the type parameter bounds",
                );
                return;
            }
            // A declaration has no concrete arguments to check after its proof.
            Some(true) if arguments.is_empty() => return,
            _ => {}
        }
        if member == "default" {
            if !self.default_available(head) {
                self.block_error(span, class, "has no type default");
            }
            return;
        }
        let _ = self.require_derived_parts(head, class, span);
    }
}

fn derived(class: &Type) -> Option<&'static str> {
    let Type::Named { name, .. } = class else {
        return None;
    };
    if name.origin != crate::resolve::Origin::Prelude {
        return None;
    }
    match name.name.as_str() {
        "Eq" => Some("eq"),
        "Ord" => Some("cmp"),
        "Show" => Some("show"),
        "Default" => Some("default"),
        _ => None,
    }
}

impl<'a> Infer<'a> {
    fn impl_owner(
        &mut self,
        scope: &Scope<'a>,
        target: crate::ast::TypeId,
        head: &Type,
    ) -> bool {
        let mut vars = Vars::new(SelfKind::Type(head.clone()));
        let target = self.lower(scope, target, &mut vars);
        matches!((meaning(&target),meaning(head)),(Type::Named { name: a, .. },Type::Named { name: b, .. }) if a == b)
    }
}

impl Infer<'_> {
    fn combination_parts(&mut self, class: &Type, head: &Type) -> Vec<Type> {
        let Type::Named { name, arguments } = class else {
            return Vec::new();
        };
        let (Some(module), Some(scope)) =
            (self.owner(&name.origin), self.scope(&name.origin))
        else {
            return Vec::new();
        };
        let Some((parameters, base)) =
            module.entries.iter().find_map(|e| match e {
                Entry::Item(item) => match &item.kind {
                    ItemKind::Type {
                        resource: _,
                        name: n,
                        parameters,
                        base: Some(base),
                        members: None,
                        limits,
                    } if super::last(n) == name.name && limits.is_empty() => {
                        Some((parameters, base))
                    }
                    _ => None,
                },
                Entry::Line(_) => None,
            })
        else {
            return Vec::new();
        };
        let TypeKind::Both(parts) = &module.types[base.0].kind else {
            return Vec::new();
        };
        let mut vars = Vars::new(SelfKind::Type(head.clone()));
        vars.names.extend(
            parameters
                .iter()
                .zip(arguments)
                .map(|(p, a)| (super::last(&p.name), a.clone())),
        );
        parts
            .iter()
            .map(|p| self.lower(&scope, *p, &mut vars))
            .collect()
    }
}
