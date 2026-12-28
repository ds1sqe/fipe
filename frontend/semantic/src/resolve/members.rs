//! Type membership, constructor and implementation checks, and definitions.
use super::{
    accepted, last, named, Defined, Export, Membership, Origin, Reason,
    Resolver, Space, Target,
};
use crate::{
    ast::{
        Entry, ExprId, ExprKind, ImplMember, ItemKind, Member, Module, Name,
        TypeId, TypeKind,
    },
    token::Span,
};
use alloc::{string::String, vec::Vec};

impl Resolver<'_> {
    /// Whether `ty`'s namespace has `member`: an impl member of the
    /// type in its owning module. `None` when we cannot read that module.
    pub(super) fn has_member(
        &self,
        ty: &Target,
        member: &str,
    ) -> Option<Membership> {
        if let Target::Type {
            origin: Origin::Line(line),
            name,
        } = ty
        {
            // Its impls are in this module or in accepted lines.
            let frame = self.frame_in?;
            let lines = frame.impls.get(&(*line, name.clone()));
            let module =
                |index: &usize| frame.modules().get(*index).map(|m| &**m);
            let found = core::iter::once(self.module)
                .chain(module(line))
                .chain(lines.into_iter().flatten().filter_map(module))
                .map(|module| self.impl_has(module, name, member, false))
                .find(|membership| *membership != Membership::Absent)
                .unwrap_or(Membership::Absent);
            return Some(found);
        }
        let (module, name) = match ty {
            Target::Type {
                origin: Origin::This,
                name,
            } => (self.module, name),
            Target::Type {
                origin: Origin::Prelude,
                name,
            } => (&self.declarations.prelude.module, name),
            Target::Type {
                origin: Origin::Commands,
                name,
            } => (&self.declarations.commands.as_ref()?.module, name),
            Target::Type {
                origin: Origin::Host(host),
                name,
            } => (&self.declarations.get_module(host)?.module, name),
            Target::Type {
                origin: Origin::File(stem),
                name,
            } => {
                // Another file module's inherent member must be `pub`.
                return Some(self.impl_has(
                    self.file(stem)?,
                    name,
                    member,
                    self.resolved.context_owner.as_deref() != Some(stem),
                ));
            }
            _ => return None,
        };
        Some(self.impl_has(module, name, member, false))
    }

    /// Whether an impl of the type `name` in `module` has `member`; with
    /// `public`, an inherent member that is not `pub` is [`Membership::
    /// Private`] rather than visible.
    fn impl_has(
        &self,
        module: &Module,
        name: &str,
        member: &str,
        public: bool,
    ) -> Membership {
        let explicit = explicit_member(module, name, member, public);
        if explicit != Membership::Absent {
            return explicit;
        }
        if matches!(member, "eq" | "cmp" | "show" | "default") && module.entries.iter().any(|entry| matches!(entry,
            Entry::Item(crate::ast::Item { kind: ItemKind::Type { name: n, members: Some(_), .. }, .. }) if last(n) == name)) {
            return Membership::Visible;
        }
        for entry in &module.entries {
            if let Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Type {
                        name: n,
                        base: Some(base),
                        members: Some(_),
                        ..
                    },
                ..
            }) = entry
            {
                if last(n) == name
                    && self.claim_member(module, *base, member, &mut Vec::new())
                {
                    return Membership::Visible;
                }
            }
        }
        Membership::Absent
    }

    fn claim_member(
        &self,
        module: &Module,
        id: TypeId,
        member: &str,
        visiting: &mut Vec<String>,
    ) -> bool {
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => parts
                .iter()
                .any(|p| self.claim_member(module, *p, member, visiting)),
            TypeKind::Named { name, .. } => {
                let text = name.segments.join(".");
                if visiting.contains(&text) {
                    return false;
                }
                visiting.push(text);
                let candidates = [module, &self.declarations.prelude.module];
                let found = candidates.iter().find_map(|m| {
                    m.entries.iter().find_map(|e| match e {
                        Entry::Item(crate::ast::Item {
                            kind:
                                ItemKind::Type {
                                    name: n,
                                    base,
                                    limits,
                                    members: None,
                                    ..
                                },
                            ..
                        }) if last(n) == last(name) => Some((*m, base, limits)),
                        _ => None,
                    })
                });
                let result = found.is_some_and(|(m,base,limits)| limits.iter().any(|l| matches!(l,crate::ast::Limit::Member { name, .. } if last(name) == member)) || base.is_some_and(|b| self.claim_member(m,b,member,visiting)));
                visiting.pop();
                result
            }
            _ => false,
        }
    }

    /// A record's constructor is the type's name; a sum's are its members.
    pub(super) fn constructors(
        &mut self,
        ty: &Name,
        members: &[Member],
        public: bool,
    ) {
        let mut sum = false;
        let mut seen: Vec<&Name> = Vec::new();
        for member in members {
            match member {
                Member::Field(field) => {
                    self.case(&field.name, false);
                    self.field_once(&mut seen, &field.name);
                }
                Member::Constructor { name, fields, .. } => {
                    sum = true;
                    self.case(name, true);
                    let mut own: Vec<&Name> = Vec::new();
                    for field in fields {
                        self.case(&field.name, false);
                        self.field_once(&mut own, &field.name);
                    }
                    self.define(
                        name,
                        Space::Value,
                        Target::Constructor {
                            origin: Origin::This,
                            ty: last(ty),
                            name: last(name),
                        },
                        public,
                    );
                }
            }
        }
        if !sum {
            self.define(
                ty,
                Space::Value,
                Target::Constructor {
                    origin: Origin::This,
                    ty: last(ty),
                    name: last(ty),
                },
                public,
            );
        }
    }

    /// One field per name in a record or a constructor.
    fn field_once<'n>(&mut self, seen: &mut Vec<&'n Name>, name: &'n Name) {
        let text = last(name);
        if let Some(first) = seen.iter().find(|n| last(n) == text) {
            let first = first.span;
            self.error(name.span, Reason::Duplicate { first });
        } else {
            seen.push(name);
        }
    }

    /// `impl T` belongs to the module declaring T and supplies its members.
    pub(super) fn impl_item(
        &mut self,
        target: TypeId,
        members: &[ImplMember],
        claimed: bool,
    ) {
        let span = self.module.types[target.0].span;
        if let Some(name) = named(self.module, target) {
            if let Some(Target::Type { origin, name }) = self.lookup_type(&name)
            {
                if self.owner(&origin).is_some_and(|(module, _)| module.entries.iter().any(|entry| matches!(entry,
                    Entry::Item(crate::ast::Item { kind: ItemKind::Type { name: n, base, members: None, limits, .. }, .. })
                        if last(n) == name && (base.is_some() || !limits.is_empty())))) {
                    self.error(span, Reason::LimitedImpl);
                    return;
                }
            }
        }
        // An accepted line's type is the session's own.
        let local = named(self.module, target).is_some_and(|name| {
            self.defined(&name, Space::Type).map_or_else(
                || {
                    self.frame_in.and_then(|f| f.types.get(&name)).is_some_and(
                        |target| {
                            matches!(
                                target,
                                Target::Type {
                                    origin: Origin::Line(_),
                                    ..
                                }
                            )
                        },
                    )
                },
                |defined| matches!(defined.target, Target::Type { .. }),
            )
        });
        if !local
            && named(self.module, target)
                .is_some_and(|name| self.lookup_type(&name).is_some())
        {
            self.error(span, Reason::ImplOutsideModule);
        }
        let ty = named(self.module, target).unwrap_or_default();
        for member in members {
            let ImplMember::Named { name, .. } = member else {
                continue;
            };
            self.case(name, false);
            if let (
                Some(frame),
                Some(Target::Type {
                    origin: Origin::Line(line),
                    name: owner,
                }),
            ) = (self.frame_in, self.lookup_type(&ty))
            {
                if let Some(first) =
                    frame.members.get(&((line, owner), last(name)))
                {
                    let first = Span {
                        start: first.0,
                        end: first.1,
                    };
                    if !claimed || !self.claim_site(first) {
                        self.error(name.span, Reason::Duplicate { first });
                        continue;
                    }
                }
            }
            // One definition per (type, name), owned by the meaning.
            let text = last(name);
            let key = (ty.clone(), text);
            if let Some((first, prior_claim)) = self.members.get(&key) {
                if !(claimed && *prior_claim) {
                    let first = *first;
                    self.error(name.span, Reason::Duplicate { first });
                    continue;
                }
            }
            self.members.entry(key).or_insert((name.span, claimed));
        }
    }

    fn claim_site(&self, site: Span) -> bool {
        core::iter::once(self.module).chain(self.frame_in.into_iter().flat_map(accepted::Accepted::modules).map(|m| &**m)).any(|module| module.entries.iter().any(|e| matches!(e,Entry::Item(item) if matches!(item.kind,ItemKind::Impl { claim: Some(_), .. }) && item.span.start <= site.start && site.end <= item.span.end)))
    }

    /// A used module holds items and bindings only.
    pub(super) fn main_line(&mut self, id: ExprId) {
        let expr = &self.module.expressions[id.0];
        if self.own.is_some() && !matches!(expr.kind, ExprKind::Bind { .. }) {
            self.error(expr.span, Reason::NoMain);
        }
    }

    pub(super) fn define(
        &mut self,
        name: &Name,
        space: Space,
        target: Target,
        public: bool,
    ) {
        let text = last(name);
        if let Some(first) = self.defined(&text, space) {
            let first = first.site;
            self.error(name.span, Reason::Duplicate { first });
            return;
        }
        if matches!(
            (&target, self.lookup_value(&text)),
            (Target::Constructor { .. }, Some(Target::Type { .. }))
                | (Target::Type { .. }, Some(Target::Constructor { .. }))
        ) && matches!(space, Space::Value)
        {
            self.error(name.span, Reason::Duplicate { first: name.span });
            return;
        }
        if public {
            self.resolved.exports.push(Export {
                name: text.clone(),
                target: target.clone(),
                span: name.span,
            });
        }
        self.frame_index[space as usize].insert(text.clone(), self.frame.len());
        self.frame.push(Defined {
            alias: None,
            name: text,
            space,
            target,
            site: name.span,
        });
    }

    pub(super) fn case(&mut self, name: &Name, uppercase: bool) {
        if name.is_uppercase() != uppercase {
            self.error(name.span, Reason::CaseRule { uppercase });
        }
    }
}

fn explicit_member(
    module: &Module,
    name: &str,
    member: &str,
    public: bool,
) -> Membership {
    let mut hidden = false;
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        let ItemKind::Impl {
            target, members, ..
        } = &item.kind
        else {
            continue;
        };
        if named(module, *target).as_deref() != Some(name) {
            continue;
        }
        for entry in members {
            let ImplMember::Named {
                name,
                public: visible,
                ..
            } = entry
            else {
                continue;
            };
            if last(name) != member {
                continue;
            }
            if *visible || !public || module.claim_member(name.span) {
                return Membership::Visible;
            }
            hidden = true;
        }
    }
    if hidden {
        Membership::Private
    } else {
        Membership::Absent
    }
}
