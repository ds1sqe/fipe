//! Checks for written claim blocks, plain impls, aliases and listed members.
use super::{derived, members::limits_fit, Infer, Scope, SelfKind, Vars};
use crate::{
    ast::{Entry, ItemKind, TypeKind},
    token::Span,
    types::{Obligation, Type},
};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(in super::super) fn check_claim_blocks(&mut self) {
        for entry in &self.module.entries {
            let Entry::Item(item) = entry else { continue };
            self.check_alias(&item.kind);
            match &item.kind {
                ItemKind::Impl {
                    target,
                    claim: Some(id),
                    members,
                } => {
                    self.check_claim_block(*target, *id, members);
                }
                ItemKind::Impl {
                    target,
                    claim: None,
                    members,
                } => {
                    self.check_plain_block(*target, members, item.span);
                }
                ItemKind::Type {
                    name,
                    base: Some(base),
                    members: Some(_),
                    ..
                } => {
                    let head = Type::named(
                        crate::resolve::Origin::This,
                        &super::last(name),
                        Vec::new(),
                    );
                    let parts = match &self.module.types[base.0].kind {
                        TypeKind::Both(parts) => parts.clone(),
                        _ => alloc::vec![*base],
                    };
                    for part in parts {
                        let mut vars = Vars::new(SelfKind::Type(head.clone()));
                        let class = self.lower(&Scope::This, part, &mut vars);
                        let holding = matches!(&class,Type::Named { name, .. } if name.origin == crate::resolve::Origin::Prelude && matches!(name.name.as_str(),"Bits" | "Size"));
                        if !holding
                            && self
                                .member_limits(
                                    &class,
                                    &head,
                                    Span::default(),
                                    &mut Vec::new(),
                                )
                                .is_empty()
                        {
                            self.block_error(
                                self.module.types[part.0].span,
                                &class,
                                "is not a member limit or holding",
                            );
                        }
                    }
                    let listed = self.claims(&head, false);
                    self.check_listed_members(
                        &head,
                        &listed,
                        self.module.types[base.0].span,
                    );
                    let ready = self.claims(&head, true);
                    for class in listed {
                        let required = self.member_limits(
                            &class,
                            &head,
                            self.module.types[base.0].span,
                            &mut Vec::new(),
                        );
                        self.check_claim_names(
                            &head,
                            &class,
                            &required,
                            self.module.types[base.0].span,
                        );
                        if !ready.contains(&class) && self.frame.is_none() {
                            self.block_error(
                                self.module.types[base.0].span,
                                &class,
                                "has no block or derived member",
                            );
                        } else if let Some(member) =
                            derived(&class).filter(|_| self.frame.is_none())
                        {
                            self.derive_claim(
                                &head,
                                &class,
                                member,
                                self.module.types[base.0].span,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn check_plain_block(
        &mut self,
        target: crate::ast::TypeId,
        members: &[crate::ast::ImplMember],
        span: Span,
    ) {
        let head = self.lower_here(target);
        for class in self.claims(&head, true) {
            let required =
                self.member_limits(&class, &head, span, &mut Vec::new());
            for member in members {
                if let crate::ast::ImplMember::Named { name, .. } = member {
                    if required.iter().any(|r| matches!(r, Obligation::Member { name: n, .. } if *n == super::last(name))) {
                                    self.block_error(name.span, &class, "has a member also written in a plain impl");
                                }
                }
            }
        }
    }

    fn check_claim_block(
        &mut self,
        target: crate::ast::TypeId,
        id: crate::ast::TypeId,
        members: &[crate::ast::ImplMember],
    ) {
        let head = self.lower_here(target);
        let mut vars = Vars::new(SelfKind::Type(head.clone()));
        let class = self.lower(&Scope::This, id, &mut vars);
        let class = self.claim_type(&class, &head, false);
        let span = self.module.types[id.0].span;
        let required = self.member_limits(&class, &head, span, &mut Vec::new());
        if required.is_empty() {
            self.block_error(span, &class, "is not a member limit");
            return;
        }
        if !self.claims(&head, false).contains(&class) {
            self.block_error(span, &class, "is not listed on the type");
        }
        if self.claim_block_count(&head, &class, span) > 1 {
            self.block_error(span, &class, "has a second block");
            return;
        }
        for member in members {
            let crate::ast::ImplMember::Named { name, .. } = member else {
                self.block_error(
                    span,
                    &class,
                    "does not ask for a constructor",
                );
                continue;
            };
            if !required.iter().any(|r| matches!(r,Obligation::Member { name: n, .. } if *n == super::last(name))) {
                            self.block_error(name.span,&class,"does not ask for this member");
                        }
        }
        self.check_claim_names(&head, &class, &required, span);
        for requirement in required {
            let Obligation::Member { name, ty, .. } = requirement else {
                continue;
            };
            let count = self.claim_member_count(&head, &class, &name);
            if count > 1
                && self.claim_block_count(
                    &head,
                    &class,
                    Span {
                        start: usize::MAX,
                        end: usize::MAX,
                    },
                ) == 1
            {
                self.block_error(span, &class, "has a member written twice");
            }
            let Some(site) = members.iter().find_map(|m| match m {
                crate::ast::ImplMember::Named { name: n, .. }
                    if super::last(n) == name =>
                {
                    Some(n.span)
                }
                _ => None,
            }) else {
                if count == 0 {
                    let mut parts = Vec::new();
                    self.claim_parts(&class, &head, &mut parts);
                    if let Some(part) =
                        parts.iter().find(|p| derived(p) == Some(name.as_str()))
                    {
                        self.derive_claim(&head, part, &name, span);
                    } else {
                        self.block_error(
                            span,
                            &class,
                            &alloc::format!("is missing member {name}"),
                        );
                    }
                }
                continue;
            };
            if let Some(index) = self.items.iter().position(|i| i.site == site)
            {
                self.check_claim_member(
                    index,
                    &head,
                    &class,
                    (&name, &ty),
                    members,
                    span,
                );
            }
        }
    }

    fn check_claim_member(
        &mut self,
        index: usize,
        head: &Type,
        class: &Type,
        required: (&str, &Type),
        members: &[crate::ast::ImplMember],
        span: Span,
    ) {
        let (name, ty) = required;
        let site = self.items[index].site;
        let callee = self.item_callee(index, site);
        let slot = callee.self_slot;
        let actual = if let Some(slot) = callee.self_slot {
            let mut callee = callee;
            callee.supplied = Some((slot, head.clone(), site));
            self.apply_callee(callee, &[], None, site, None)
        } else {
            callee.whole()
        };
        let ty = self.universal_member(class, head, ty, &actual);
        let value = match &self.items[index].body {
            Some(super::Body::Value(value)) => Some(*value),
            _ => None,
        }
        .map(|value| (value, self.receiving(&ty, slot, head)));
        self.check_member_type(&ty, &actual, (site, span), value);
        if let Some(annotation) = members.iter().find_map(|member| match member
        {
            crate::ast::ImplMember::Named {
                name, annotation, ..
            } if name.span == site => *annotation,
            _ => None,
        }) {
            let scheme = self.supplied_claim_type(
                self.module,
                &Scope::This,
                head,
                annotation,
                site,
                slot.is_some(),
            );
            self.check_claim_qualifiers(
                head,
                class,
                name,
                (&ty, &ty),
                &scheme,
                site,
            );
        }
        if let super::Status::Done(scheme) = self.state.status[index].clone() {
            let expected = self.receiving(&ty, slot, head);
            self.check_claim_qualifiers(
                head,
                class,
                name,
                (&expected, &ty),
                &scheme.scheme,
                site,
            );
        }
    }

    fn claim_block_count(
        &mut self,
        head: &Type,
        class: &Type,
        span: Span,
    ) -> usize {
        let Type::Named { name: owner, .. } = head else {
            return 0;
        };
        let mut count = 0;
        for (module, scope) in self.impl_scopes(&owner.origin, &owner.name) {
            for other in self.type_entries(module, &owner.name) {
                let Entry::Item(other) = other else { continue };
                if core::ptr::eq(module, self.module)
                    && other.span.start > span.start
                {
                    continue;
                }
                let ItemKind::Impl {
                    target,
                    claim: Some(c),
                    ..
                } = &other.kind
                else {
                    continue;
                };
                if super::lower::named(module, *target).as_deref()
                    != Some(&owner.name)
                {
                    continue;
                }
                let mut vars = Vars::new(SelfKind::Type(head.clone()));
                let c = self.lower(&scope, *c, &mut vars);
                if self.claim_type(&c, head, false) == *class {
                    count += 1;
                }
            }
        }
        count
    }

    pub(super) fn block_error(
        &mut self,
        span: Span,
        claim: &Type,
        problem: &str,
    ) {
        self.error(
            span,
            super::Reason::ClaimBlock {
                claim: claim.clone(),
                problem: alloc::string::String::from(problem),
            },
        );
    }
}

impl Infer<'_> {
    fn check_claim_names(
        &mut self,
        head: &Type,
        class: &Type,
        required: &[Obligation],
        span: Span,
    ) {
        let Type::Named { name: owner, .. } = head else {
            return;
        };
        for (module, scope) in self.impl_scopes(&owner.origin, &owner.name) {
            for entry in self.type_entries(module, &owner.name) {
                let Entry::Item(item) = entry else { continue };
                let ItemKind::Impl {
                    target,
                    claim,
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
                let Some(claim) = claim else {
                    self.check_plain_member_names(
                        members, required, class, span,
                    );
                    continue;
                };
                let mut vars = Vars::new(SelfKind::Type(head.clone()));
                let other = self.lower(&scope, *claim, &mut vars);
                if matches!((class,&other),(Type::Named { name: a, .. },Type::Named { name: b, .. }) if a == b)
                {
                    continue;
                }
                let others =
                    self.member_limits(&other, head, span, &mut Vec::new());
                self.check_claim_conflicts(required, &others, class, span);
            }
        }
    }

    fn check_plain_member_names(
        &mut self,
        members: &[crate::ast::ImplMember],
        required: &[Obligation],
        class: &Type,
        span: Span,
    ) {
        for member in members {
            let crate::ast::ImplMember::Named { name, .. } = member else {
                continue;
            };
            if required.iter().any(|r| {
                matches!(r, Obligation::Member { name: n, .. } if *n == super::last(name))
            }) {
                self.block_error(span, class, "has a member also written in a plain impl");
            }
        }
    }

    fn check_claim_conflicts(
        &mut self,
        required: &[Obligation],
        others: &[Obligation],
        class: &Type,
        span: Span,
    ) {
        for a in required {
            let Obligation::Member { name, ty, .. } = a else {
                continue;
            };
            for b in others {
                let Obligation::Member { name: n, ty: t, .. } = b else {
                    continue;
                };
                if n == name && self.state.subst.clone().unify(ty, t).is_err() {
                    self.block_error(
                        span,
                        class,
                        "conflicts with another claim's member type",
                    );
                }
            }
        }
    }
}

impl Infer<'_> {
    fn check_alias(&mut self, kind: &ItemKind) {
        if let ItemKind::Type { name, .. } = kind {
            if self.refused_cycle(name) {
                return;
            }
        }
        if let ItemKind::Type {
            base: Some(base),
            members: None,
            limits,
            ..
        } = kind
        {
            if limits.is_empty()
                && !matches!(
                    self.module.types[base.0].kind,
                    TypeKind::Both(_) | TypeKind::Either(_) | TypeKind::Not(_)
                )
            {
                let class = self.lower_here(*base);
                self.block_error(
                    self.module.types[base.0].span,
                    &class,
                    "a single base with no limit is not a type",
                );
            }
        }
    }
}

impl Infer<'_> {
    fn check_listed_members(
        &mut self,
        head: &Type,
        listed: &[Type],
        span: Span,
    ) {
        let mut seen: Vec<(&Type, alloc::string::String, Type)> = Vec::new();
        for class in listed {
            for requirement in
                self.member_limits(class, head, span, &mut Vec::new())
            {
                let Obligation::Member { name, ty, .. } = requirement else {
                    continue;
                };
                for (prior, member, other) in &seen {
                    let same_class = matches!((class,*prior), (Type::Named { name: a, .. }, Type::Named { name: b, .. }) if a == b);
                    if member == &name
                        && !same_class
                        && (!limits_fit(&ty, other)
                            || !limits_fit(other, &ty)
                            || self
                                .state
                                .subst
                                .clone()
                                .unify(&ty, other)
                                .is_err())
                    {
                        self.block_error(
                            span,
                            class,
                            "conflicts with another listed claim's member type",
                        );
                    }
                }
                seen.push((class, name, ty));
            }
        }
    }
}

impl Infer<'_> {
    pub(in crate::infer) fn refused_cycle(
        &mut self,
        name: &crate::ast::Name,
    ) -> bool {
        let cycle = self.base_cycle(&super::last(name));
        if cycle {
            let class = Type::named(
                crate::resolve::Origin::This,
                &super::last(name),
                Vec::new(),
            );
            self.block_error(name.span, &class, "has a cyclic base");
        }
        cycle
    }

    fn base_cycle(&mut self, root: &str) -> bool {
        let mut pending =
            alloc::vec![(alloc::string::String::from(root), false)];
        let mut visiting = alloc::collections::BTreeSet::new();
        while let Some((name, complete)) = pending.pop() {
            if complete {
                visiting.remove(&name);
                self.state.acyclic_types.insert(name);
                continue;
            }
            if self.state.acyclic_types.contains(&name) {
                continue;
            }
            if !visiting.insert(name.clone()) {
                return true;
            }
            pending.push((name.clone(), true));
            let owner = name;
            for entry in self.type_entries(self.module, &owner) {
                let Entry::Item(item) = entry else { continue };
                let ItemKind::Type {
                    base: Some(base), ..
                } = item.kind
                else {
                    continue;
                };
                for base in base_names(self.module, base) {
                    // `Self` in a type's base is that type.
                    let base = if base == "Self" { &owner } else { base };
                    pending.push((alloc::string::String::from(base), false));
                }
            }
        }
        false
    }
}

/// The one-segment names a base is made of; type arguments are not parts
/// of a base.
pub(in crate::infer) fn base_names(
    module: &crate::ast::Module,
    base: crate::ast::TypeId,
) -> Vec<&str> {
    let mut names = Vec::new();
    let mut parts = alloc::vec![base];
    while let Some(part) = parts.pop() {
        match &module.types[part.0].kind {
            TypeKind::Both(types) | TypeKind::Either(types) => {
                parts.extend(types);
            }
            TypeKind::Not(inner) => parts.push(*inner),
            TypeKind::Named { name, .. } if name.segments.len() == 1 => {
                names.push(name.segments[0].as_str());
            }
            _ => (),
        }
    }
    names
}
