//! A dot reads a field, then a member of the head's meaning. Unknown
//! heads carry the same lookup as a member obligation; selectors do too.

mod file_values;
mod supplied_members;
mod type_members;

use super::{
    contracts, files, last, lower, prelude, Callee, Infer, Owed, Reason, Slot,
};
use crate::{
    ast::{Entry, ImplMember},
    limits::meanings::meaning,
    resolve::{Origin, Target},
    token::Span,
    types::{Obligation, Type},
};
use alloc::{string::String, vec::Vec};

impl Infer<'_> {
    /// `head.a.b`: each member of the value before it.
    pub(super) fn members(
        &mut self,
        head: Type,
        members: &[String],
        span: Span,
    ) -> Callee {
        let mut current = head;
        for (index, member) in members.iter().enumerate() {
            let applied = meaning(&self.apply(&current)).clone();
            if matches!(applied, Type::Var(_) | Type::Rigid(_)) {
                current = self.fresh();
                self.owe_member(&applied, member, &current, span, index);
                self.record_access(
                    span,
                    applied.clone(),
                    current.clone(),
                    crate::typed::Selected::Member {
                        head: applied,
                        name: member.clone(),
                        argument: None,
                    },
                    None,
                );
                continue;
            }
            if let Some((ty, selected)) = self.field(&applied, member) {
                self.record_access(
                    span,
                    applied.clone(),
                    ty.clone(),
                    selected,
                    None,
                );
                current = ty;
                continue;
            }
            if self.private_field(&applied, member) {
                self.error(
                    span,
                    Reason::PrivateField {
                        field: member.clone(),
                    },
                );
                return Callee::plain(self.fresh());
            }
            let Some(mut callee) = self.self_function(member, &applied, span)
            else {
                let reason = if self.hidden_member(&applied, member) {
                    Reason::PrivateMember {
                        member: member.clone(),
                    }
                } else {
                    Reason::NoField {
                        ty: applied,
                        other: span,
                    }
                };
                self.error(span, reason);
                return Callee::plain(self.fresh());
            };
            let slot = callee.self_slot.unwrap_or_default();
            callee.supplied = Some((slot, applied.clone(), span));
            let selected = callee.selected.clone().unwrap_or_else(|| {
                crate::typed::Selected::Member {
                    head: applied.clone(),
                    name: member.clone(),
                    argument: None,
                }
            });
            self.record_access(
                span,
                applied,
                callee.whole(),
                selected,
                Some(&callee),
            );
            if index + 1 == members.len() {
                return callee;
            }
            current = self.complete_member_access(callee, span);
        }
        let mut callee = Callee::plain(current);
        callee.selected = self
            .state
            .accesses
            .get(&(span.start, span.end))
            .and_then(|steps| steps.last())
            .map(|step| step.selected.clone());
        callee
    }

    fn complete_member_access(&mut self, callee: Callee, span: Span) -> Type {
        let (current, bound) = self.apply_link(callee, span);
        let key = (span.start, span.end);
        self.journal_key(|s| &mut s.accesses, key);
        if let Some(step) = self
            .state
            .accesses
            .get_mut(&key)
            .and_then(|steps| steps.last_mut())
        {
            step.result = current.clone();
            step.bound = bound;
        }
        current
    }

    /// Apply a chain's head or one of its inner steps to no argument, and
    /// return its own binding. The head, every step and the whole chain
    /// share the chain's site, so a later one overwrites the default
    /// instances recorded under that site: the binding returned carries
    /// each of its declared defaults inline instead.
    pub(super) fn apply_link(
        &mut self,
        callee: Callee,
        span: Span,
    ) -> (Type, Option<crate::typed::Bound>) {
        let home = callee.home.clone().unwrap_or(Origin::This);
        let sources: Vec<_> = callee
            .spots
            .iter()
            .flatten()
            .map(|slot| (slot.site, slot.value, slot.name.clone()))
            .collect();
        let current = self.apply_callee(callee, &[], None, span, None);
        let mut bound = self.state.bound.get(&(span.start, span.end)).cloned();
        if let Some(bound) = &mut bound {
            self.own_access_defaults(bound, &home, &sources, span);
        }
        (current, bound)
    }

    fn own_access_defaults(
        &mut self,
        bound: &mut crate::typed::Bound,
        home: &Origin,
        sources: &[(Span, Option<crate::ast::ExprId>, Option<String>)],
        stage: Span,
    ) {
        for (spot, default) in &mut bound.defaults {
            let crate::typed::DefaultValue::Declared { origin, value } =
                default
            else {
                continue;
            };
            if !self.state.errors.is_empty() {
                continue;
            }
            let source = sources.get(*spot);
            let matches_source = source.is_some_and(|(site, expected, _)| {
                bound
                    .spots
                    .get(*spot)
                    .is_some_and(|(actual, _)| actual == site)
                    && *expected == Some(*value)
                    && self.effective_default_origin(origin)
                        == self.effective_default_origin(home)
            });
            if matches_source
                && source.is_some_and(|(site, _, _)| {
                    self.state.defaults.contains(&(home.clone(), *site))
                })
            {
                continue;
            }
            let instance = self
                .state
                .default_instances
                .get(&(stage.start, stage.end, *spot))
                .filter(|instance| {
                    matches_source
                        && instance.value == *value
                        && self.effective_default_origin(&instance.origin)
                            == self.effective_default_origin(origin)
                });
            if let Some(instance) = instance {
                *default = crate::typed::DefaultValue::Expression(
                    alloc::boxed::Box::new(instance.clone()),
                );
            } else {
                self.error(
                    stage,
                    Reason::Default {
                        name: source
                            .and_then(|(_, _, name)| name.clone())
                            .unwrap_or_default(),
                        cause: None,
                    },
                );
            }
        }
    }

    fn effective_default_origin(&self, origin: &Origin) -> Origin {
        if *origin == Origin::This {
            self.declared_home.as_ref().unwrap_or(origin).clone()
        } else {
            origin.clone()
        }
    }

    fn owe_member(
        &mut self,
        applied: &Type,
        member: &str,
        current: &Type,
        span: Span,
        step: usize,
    ) {
        let prior = self.state.obligations.iter().enumerate().rev().find_map(
            |(index, o)| match &o.obligation {
                Obligation::Member { head, name, ty, .. }
                    if !o.solved
                        && name == member
                        && self.apply(head) == *applied =>
                {
                    Some((index, ty.clone()))
                }
                _ => None,
            },
        );
        let read = crate::typed::MemberContractRead { span, step };
        if let Some((index, prior)) = prior {
            self.journal_list(|s| &mut s.obligations);
            if !self.state.obligations[index].contract_reads.contains(&read) {
                self.state.obligations[index].contract_reads.push(read);
            }
            self.unify(&prior, current, span, span);
        } else {
            self.require_member(applied.clone(), member, current.clone(), span);
            self.state
                .obligations
                .last_mut()
                .expect("new member requirement")
                .contract_reads
                .push(read);
        }
    }

    fn record_access(
        &mut self,
        span: Span,
        head: Type,
        result: Type,
        selected: crate::typed::Selected,
        callee: Option<&Callee>,
    ) {
        let step = self
            .state
            .accesses
            .get(&(span.start, span.end))
            .map_or(0, Vec::len);
        if let Some(callee) = callee {
            self.record_host_use(
                crate::typed::contract::UseSite::Access(span, step),
                callee,
            );
        }
        self.journal_key(|s| &mut s.accesses, (span.start, span.end));
        self.state
            .accesses
            .entry((span.start, span.end))
            .or_default()
            .push(crate::typed::Access {
                callee: callee.map_or_else(|| result.clone(), Callee::whole),
                head,
                result,
                selected,
                meanings: callee.map_or_else(Vec::new, |c| c.meanings.clone()),
                bound: None,
            });
    }

    /// Resolve the member obligations whose head is known.
    pub(super) fn dots(&mut self) {
        if self.state.solving_dots {
            return;
        }
        self.state.solving_dots = true;
        self.solve_families(false);
        self.solve_rebuilds(false);
        loop {
            let mut ready = Vec::new();
            while self.state.dots_start < self.state.obligations.len()
                && self.state.obligations[self.state.dots_start].solved
            {
                self.state.dots_start += 1;
            }
            for index in self.state.dots_start..self.state.obligations.len() {
                if self.state.obligations[index].solved {
                    continue;
                }
                let owed = self.state.obligations[index].clone();
                let head = self.apply(owed.obligation.subject());
                if matches!(head, Type::Var(_)) {
                    continue;
                }
                let waiting = match &owed.obligation {
                    Obligation::Claim { class, .. } => {
                        let class = self.apply(class);
                        matches!(&class, Type::Named { name, arguments } if arguments.first().is_some_and(|a| matches!(a, Type::Var(_))) && self.claims(&head, true).iter().filter(|c| matches!(c, Type::Named { name: n, .. } if n == name)).count() > 1)
                    }
                    Obligation::Member { name, ty, .. } => {
                        self.member_choices(&head, name).len() > 1
                            && match self.apply(ty) {
                                Type::Function { parameter, .. } => {
                                    matches!(*parameter, Type::Var(_))
                                }
                                Type::Var(_) => true,
                                _ => false,
                            }
                    }
                };
                if !waiting {
                    ready.push(index);
                }
            }
            if ready.is_empty() {
                self.state.solving_dots = false;
                return;
            }
            for index in ready {
                // Solving applies callees, which may solve this one first.
                if !self.state.obligations[index].solved {
                    self.solve_obligation(index);
                    let owed = self.state.obligations[index].clone();
                    self.member(&owed);
                }
            }
        }
    }

    /// `head.name: ty` on a known head: its field, else the remaining
    /// application of a `self`-spot function to it.
    fn member(&mut self, owed: &Owed) {
        self.with_lexical_owner(&owed.lexical_owner, |inner| {
            inner.member_owned(owed);
        });
    }

    fn member_owned(&mut self, owed: &Owed) {
        let Obligation::Member { name, dot, .. } = &owed.obligation else {
            self.claim(owed);
            return;
        };
        let dot = if *dot == Span::default() {
            owed.span
        } else {
            *dot
        };
        let site = (dot.start, dot.end);
        let written = self.state.accesses.get(&site).is_some_and(|steps| steps.iter().any(|step| matches!(&step.selected,
            crate::typed::Selected::Member { name: member, .. } | crate::typed::Selected::Static { name: member, .. } if member == name)))
            || matches!(self.state.selected.get(&site), Some(crate::typed::Selected::Member { name: member, .. } | crate::typed::Selected::Static { name: member, .. }) if member == name);
        if written {
            self.solve_member(owed);
            return;
        }
        // A structural requirement checks an implementation without executing it here.
        let selected = self.state.selected.get(&site).cloned();
        let ty = self.state.callee_types.get(&site).cloned();
        let meanings = self.state.meaning_arguments.get(&site).cloned();
        let bound = self.state.bound.get(&site).cloned();
        let conversion = self.state.conversions.get(&site).cloned();
        self.solve_member(owed);
        restore(&mut self.state.selected, site, selected);
        restore(&mut self.state.callee_types, site, ty);
        restore(&mut self.state.meaning_arguments, site, meanings);
        restore(&mut self.state.bound, site, bound);
        restore(&mut self.state.conversions, site, conversion);
    }

    fn solve_member(&mut self, owed: &Owed) {
        let Obligation::Member {
            head,
            name,
            ty,
            dot,
        } = &owed.obligation
        else {
            self.claim(owed);
            return;
        };
        let contract_errors = self.state.errors.len();
        let original = self.apply(head);
        let (head, dot) = (
            meaning(&original).clone(),
            if *dot == Span::default() {
                owed.span
            } else {
                *dot
            },
        );
        if matches!(head, Type::Rigid(_)) {
            self.solve_rigid_member(head, name, ty, dot, owed.span);
            return;
        }
        if let Some(literal) = owed.literal.clone() {
            if let Type::Named { name: owner, .. } = &head {
                if owner.origin == Origin::Prelude {
                    self.check_literal(literal, &original, owed.span, dot);
                    return;
                }
            }
        }
        if name == "literal" || name == "read" {
            if let Type::Named { name: owner, .. } = &head {
                let target = Target::Type {
                    origin: owner.origin.clone(),
                    name: owner.name.clone(),
                };
                let callee = self.type_member(&target, name, dot);
                self.record_owed_host_use(owed, &callee);
                self.unify(ty, &callee.whole(), dot, owed.span);
                return;
            }
        }
        if self.member_choices(&head, name).len() > 1 {
            let source = match self.apply(ty) {
                Type::Function { parameter, .. } => *parameter,
                _ => self.fresh(),
            };
            let selected = self.select_member(&head, name, &source, dot);
            self.unify(ty, &selected, dot, owed.span);
            return;
        }
        let mut provider = None;
        let value = if let Some((field, selected)) = self.field(&head, name) {
            self.record_field(dot, &head, name, &selected);
            field
        } else if self.private_field(&head, name) {
            self.error(
                dot,
                Reason::PrivateField {
                    field: name.clone(),
                },
            );
            return;
        } else if let Some(mut callee) = self
            .self_function(name, &head, dot)
            .filter(|callee| callee.self_slot.is_some())
        {
            self.record_owed_host_use(owed, &callee);
            provider = self.member_contract_provider(&callee);
            callee.supplied =
                callee.self_slot.map(|slot| (slot, head.clone(), dot));
            self.apply_callee(callee, &[], None, dot, None)
        } else if self.hidden_member(&head, name) {
            self.error(
                dot,
                Reason::PrivateMember {
                    member: name.clone(),
                },
            );
            return;
        } else {
            self.error(
                dot,
                Reason::MissingMember {
                    ty: head,
                    name: name.clone(),
                },
            );
            return;
        };
        self.unify(ty, &value, dot, owed.span);
        self.publish_member_contract(
            owed,
            contract_errors,
            provider,
            original,
            value,
        );
    }

    fn solve_rigid_member(
        &mut self,
        head: Type,
        name: &str,
        ty: &Type,
        dot: Span,
        site: Span,
    ) {
        let supplied = self.assumed_member(&head, name, dot);
        if let Some((supplied, claimed)) = supplied {
            // A bound's `Self.name` member (`Self.default`) has no row a
            // value of a type parameter selects at run time (P1b): only a
            // `self` member of some assumed bound is reached through it.
            if claimed && !self.bound_receiver(&head, name) {
                self.error(
                    dot,
                    Reason::MissingMember {
                        ty: head,
                        name: String::from(name),
                    },
                );
                return;
            }
            self.unify(ty, &supplied, dot, site);
            return;
        }
        self.error(
            dot,
            Reason::NoField {
                ty: head,
                other: site,
            },
        );
    }

    fn publish_member_contract(
        &mut self,
        owed: &Owed,
        contract_errors: usize,
        provider: Option<(crate::typed::Selected, Origin, Vec<Type>)>,
        original: Type,
        value: Type,
    ) {
        if self.state.errors.len() == contract_errors
            && !owed.contract_reads.is_empty()
        {
            if let (Some(key), Some((selected, home, meanings))) =
                (&owed.contract_use, provider)
            {
                self.set_member_contract(
                    key.clone(),
                    crate::typed::MemberContract {
                        selected,
                        home,
                        meanings,
                        receiver: original,
                        callable: value,
                        reads: owed.contract_reads.clone(),
                    },
                );
            }
        }
    }

    fn member_contract_provider(
        &self,
        callee: &Callee,
    ) -> Option<(crate::typed::Selected, Origin, Vec<Type>)> {
        let crate::typed::Selected::Value { origin, site } =
            callee.selected.as_ref()?
        else {
            return None;
        };
        let written = if *origin == Origin::This {
            self.items.iter().any(|item| {
                item.site == *site && item.annotated && item.body.is_some()
            })
        } else if matches!(
            origin,
            Origin::Host(_) | Origin::File(_) | Origin::Line(_)
        ) {
            // This callee came from the checked member-selection path. Only
            // its exact owning declaration decides explicit-contract eligibility.
            self.owner(origin).is_some_and(|module| module.entries.iter().any(|entry| {
                let Entry::Item(item) = entry else { return false };
                let crate::ast::ItemKind::Impl { members, .. } = &item.kind else { return false };
                members.iter().any(|member| matches!(member,
                    ImplMember::Named { name, annotation: Some(_), value: Some(_), .. }
                    if name.span == *site))
            }))
        } else {
            false
        };
        written.then(|| {
            (
                callee.selected.clone().unwrap(),
                callee.home.clone().unwrap_or(Origin::This),
                callee.meanings.clone(),
            )
        })
    }

    fn record_field(
        &mut self,
        dot: Span,
        head: &Type,
        name: &str,
        selected: &crate::typed::Selected,
    ) {
        self.select((dot.start, dot.end), selected.clone());
        self.journal_key(|s| &mut s.accesses, (dot.start, dot.end));
        let subst = &self.state.subst;
        if let Some(steps) = self.state.accesses.get_mut(&(dot.start, dot.end))
        {
            for step in steps {
                if matches!(&step.selected, crate::typed::Selected::Member { head: h, name: n, .. } if subst.apply(h) == *head && n == name)
                {
                    step.selected = selected.clone();
                }
            }
        }
    }

    /// Whether an assumed bound of `head` declares `name` with a `self`
    /// receiver.
    fn bound_receiver(&mut self, head: &Type, name: &str) -> bool {
        let classes: Vec<_> = self
            .state
            .obligations
            .iter()
            .filter(|o| o.assumed)
            .filter_map(|o| match &o.obligation {
                Obligation::Claim { head: h, class, .. } if h == head => {
                    Some(class.clone())
                }
                _ => None,
            })
            .collect();
        classes
            .iter()
            .any(|class| self.claim_receiver(class, head, name))
    }

    /// The member type `head`'s assumptions supply for `name`, and whether
    /// only its assumed claims (no direct member assumption) supply it.
    fn assumed_member(
        &mut self,
        head: &Type,
        name: &str,
        dot: Span,
    ) -> Option<(Type, bool)> {
        let assumed: Vec<_> = self
            .state
            .obligations
            .iter()
            .filter(|o| o.assumed)
            .map(|o| o.obligation.clone())
            .collect();
        let mut members = Vec::new();
        for obligation in assumed {
            match obligation {
                Obligation::Member { .. } => members.push((obligation, false)),
                Obligation::Claim { head: h, class, .. } if h == *head => {
                    members.extend(
                        self.member_limits(&class, head, dot, &mut Vec::new())
                            .into_iter()
                            .map(|member| (member, true)),
                    );
                }
                Obligation::Claim { .. } => {}
            }
        }
        let mut found =
            members.into_iter().filter_map(|(o, claimed)| match o {
                Obligation::Member {
                    head: h,
                    name: n,
                    ty: t,
                    ..
                } if h == *head && n == *name => Some((t, claimed)),
                _ => None,
            });
        let (ty, claimed) = found.next()?;
        Some((ty, claimed && found.all(|(_, claimed)| claimed)))
    }

    /// A readable field of a record type.
    pub(super) fn field(
        &mut self,
        ty: &Type,
        name: &str,
    ) -> Option<(Type, crate::typed::Selected)> {
        if let Some(fields) = self.fields(ty) {
            if let Some((index, field)) = fields
                .into_iter()
                .enumerate()
                .find(|(_, f)| f.name == name && f.public)
            {
                return Some((
                    field.ty,
                    crate::typed::Selected::Field {
                        head: ty.clone(),
                        index,
                    },
                ));
            }
        }
        self.member_limits(ty, ty, Span::default(), &mut Vec::new())
            .into_iter()
            .find_map(|o| {
                let Obligation::Member {
                    name: n,
                    ty: member,
                    ..
                } = o
                else {
                    return None;
                };
                (n == name && (name == "eq" || !contains_type(&member, ty)))
                    .then(|| {
                        (
                            member,
                            crate::typed::Selected::Member {
                                head: ty.clone(),
                                name: String::from(name),
                                argument: None,
                            },
                        )
                    })
            })
    }
}

pub(super) fn contains_type(ty: &Type, needle: &Type) -> bool {
    if ty == needle {
        return true;
    }
    match ty {
        Type::Function { parameter, result } => {
            contains_type(parameter, needle) || contains_type(result, needle)
        }
        Type::Named { arguments, .. }
        | Type::Sum(arguments)
        | Type::Tuple(arguments)
        | Type::Either(arguments)
        | Type::Both(arguments) => {
            arguments.iter().any(|t| contains_type(t, needle))
        }
        Type::Limited { meaning, .. } => contains_type(meaning, needle),
        Type::Array { element, length } => {
            contains_type(element, needle) || contains_type(length, needle)
        }
        _ => false,
    }
}

impl Infer<'_> {
    fn private_field(&mut self, ty: &Type, name: &str) -> bool {
        self.fields(ty).is_some_and(|fields| {
            fields.iter().any(|f| f.name == name && !f.public)
        })
    }
    pub(super) fn finish_dots(&mut self) {
        for index in self.state.dots_start..self.state.obligations.len() {
            let owed = &self.state.obligations[index];
            if !owed.solved
                && !matches!(
                    self.apply(owed.obligation.subject()),
                    Type::Var(_) | Type::Rigid(_)
                )
            {
                let owed = owed.clone();
                self.solve_obligation(index);
                self.member(&owed);
            }
        }
    }
}

fn restore<T>(
    map: &mut alloc::collections::BTreeMap<(usize, usize), T>,
    site: (usize, usize),
    value: Option<T>,
) {
    if let Some(value) = value {
        map.insert(site, value);
    } else {
        map.remove(&site);
    }
}
