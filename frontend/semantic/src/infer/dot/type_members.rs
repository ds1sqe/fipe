//! Functions with a self spot, selectors and members of a type.
use super::super::{Expected, Key};
use super::lower::{SelfKind, Vars};
use super::{Callee, Infer, Reason};
use crate::{
    ast::Name,
    resolve::{Origin, Target},
    token::Span,
    types::{Obligation, Type},
};
use alloc::{string::String, vec::Vec};

impl Infer<'_> {
    /// A function `name` in scope with a `self` spot: this module's
    /// items, the head type's own members, those of a file module's type
    /// in its module, then the prelude and the commands.
    pub(in super::super) fn self_function(
        &mut self,
        name: &str,
        ty: &Type,
        span: Span,
    ) -> Option<Callee> {
        if let Some(member) = self.array_members(ty, Some(name), span).1 {
            return Some(member);
        }
        if self.hidden_member(ty, name) {
            return None;
        }
        if let Some(callee) = self.overloaded_member(ty, name) {
            return Some(callee);
        }
        let mut keys = Vec::new();
        if let Type::Named { name: owner, .. } = ty {
            if matches!(owner.origin, Origin::This | Origin::Line(_)) {
                keys.push(Key::Member(owner.name.clone(), String::from(name)));
            }
        }
        for key in keys {
            let Some(index) = self.item_index(&key) else {
                continue;
            };
            let has_self = self.items[index]
                .heads
                .iter()
                .flatten()
                .any(|head| head.name.as_deref() == Some("self"));
            if has_self {
                return Some(self.item_callee(index, span));
            }
        }
        // An accepted line's function, then its member of the type.
        let member = match ty {
            Type::Named { name: owner, .. } => self.frame_member(owner, name),
            _ => None,
        };
        if let Some(site) = member {
            let has_self = self
                .frame
                .and_then(|frame| frame.locals.get(&(site.start, site.end)))
                .and_then(|local| local.heads.as_ref())
                .is_some_and(|heads| {
                    heads.iter().any(|h| h.name.as_deref() == Some("self"))
                });
            if has_self {
                return Some(self.local(site, span));
            }
        }
        // A file module's type: its member, typed in that module.
        if let Type::Named { name: owner, .. } = ty {
            if let Origin::File(stem) = &owner.origin {
                let callee = self.file_member(stem, &owner.name, name, span);
                if let Some(callee) = callee.filter(|c| c.self_slot.is_some()) {
                    return Some(callee);
                }
            }
        }
        if let Type::Named { name: owner, .. } = ty {
            if let Some(callee) = self
                .supplied_member(&owner.origin, &owner.name, ty, name, span)
                .filter(|c| c.self_slot.is_some())
            {
                return Some(callee);
            }
        }
        self.derived_member(ty, name, span)
    }

    /// `.name` as a value: `a -> b` with the member obligation
    /// `a.name: b`, solved now when the expected type knows `a`.
    pub(in super::super) fn selector(
        &mut self,
        name: &Name,
        expected: Option<&Expected>,
        span: Span,
    ) -> Type {
        let record = self.fresh();
        let ty = Type::function(record.clone(), self.fresh());
        if let Some(expected) = expected {
            self.hint(&expected.ty, &ty);
        }
        let callee = self.members(record, &name.segments, span);
        let value = self.apply_callee(callee, &[], None, span, None);
        let Type::Function { result, .. } = &ty else {
            unreachable!()
        };
        self.unify(result, &value, span, span);
        ty
    }

    /// `T.member`: an owned, supplied or derived member, with `Self` as `T`.
    pub(in super::super) fn type_member(
        &mut self,
        ty: &Target,
        member: &str,
        span: Span,
    ) -> Callee {
        self.type_member_expected(ty, member, span, None)
    }

    pub(in super::super) fn type_member_expected(
        &mut self,
        ty: &Target,
        member: &str,
        span: Span,
        expected: Option<&Type>,
    ) -> Callee {
        let named = match ty {
            Target::Type { origin, name } => {
                let count = self
                    .owner(origin)
                    .and_then(|m| self.type_item(m, name))
                    .map_or(0, |(parameters, _)| parameters.len());
                let arguments = (0..count).map(|_| self.fresh()).collect();
                Some(Type::named(origin.clone(), name, arguments))
            }
            Target::SelfType => self.self_type.clone(),
            _ => None,
        };
        let Some(named @ Type::Named { .. }) = named else {
            self.error(span, Reason::NotAFunction);
            return Callee::plain(self.fresh());
        };
        if matches!(member, "from" | "try_from") && self.claims(&named, true).iter().any(|class| matches!(class, Type::Named { name, .. } if name.origin == Origin::Prelude && name.name == (if member == "from" { "From" } else { "TryFrom" }))) {
            return self.conversion_callee(named, member);
        }
        if self.hidden_member(&named, member) {
            self.error(
                span,
                Reason::PrivateMember {
                    member: String::from(member),
                },
            );
            return Callee::plain(self.fresh());
        }
        if let Some(callee) = self.overloaded_member(&named, member) {
            return callee;
        }
        let Type::Named { name: owner, .. } = &named else {
            unreachable!()
        };
        let owner = owner.clone();
        if matches!(owner.origin, Origin::This | Origin::Line(_)) {
            let key = Key::Member(owner.name.clone(), String::from(member));
            if let Some(index) = self.item_index(&key) {
                let callee = self.item_callee(index, span);
                return self.bind_member_owner(callee, &named, span);
            }
        }
        if let Some(site) = self.frame_member(&owner, member) {
            let callee = self.local(site, span);
            return self.bind_member_owner(callee, &named, span);
        }
        if let Origin::File(stem) = &owner.origin {
            if let Some(callee) =
                self.file_member(stem, &owner.name, member, span)
            {
                return self.bind_member_owner(callee, &named, span);
            }
        }
        self.supplied_member(&owner.origin, &owner.name, &named, member, span)
            .or_else(|| {
                // A derived static default needs its concrete field types to
                // select their declared defaults before lowering.
                let expected = expected.map(|ty| self.apply(ty));
                let receiver = match &expected {
                    Some(ty @ Type::Named { name, arguments })
                        if member == "default" && name == &owner && !arguments.is_empty() => ty,
                    _ => &named,
                };
                self.derived_member(receiver, member, span)
            })
            .unwrap_or_else(|| {
                let missing = self.claims(&named, false).into_iter().find(|class| self.member_limits(class,&named,span,&mut Vec::new()).iter().any(|o| matches!(o,Obligation::Member { name, .. } if name == member)));
                let reason = missing.map_or_else(|| Reason::MissingMember { ty: named.clone(), name: String::from(member) }, |claim| Reason::MissingClaim { ty: named.clone(), claim });
                self.error(span,reason);
                Callee::plain(self.fresh())
            })
    }

    pub(super) fn bind_member_owner(
        &mut self,
        callee: Callee,
        named: &Type,
        span: Span,
    ) -> Callee {
        if let Some(owner) = &callee.owner {
            self.unify(owner, named, span, span);
        }
        callee
    }

    pub(in super::super) fn derived_member(
        &mut self,
        ty: &Type,
        member: &str,
        span: Span,
    ) -> Option<Callee> {
        if member == "default"
            && self.has_claim(ty, &super::prelude("Default"))
            && self.default_available(ty)
        {
            let mut callee = Callee::plain(ty.clone());
            callee.selected = Some(crate::typed::Selected::Derived {
                ty: ty.clone(),
                kind: crate::hir::Derived::Default,
            });
            return Some(callee);
        }
        if !matches!(member, "eq" | "cmp" | "show") {
            return None;
        }
        let class = super::prelude(match member {
            "eq" => "Eq",
            "cmp" => "Ord",
            _ => "Show",
        });
        if !self.has_claim(ty, &class) {
            return None;
        }
        let result = super::prelude(match member {
            "eq" => "Bool",
            "cmp" => "Ordering",
            _ => "String",
        });
        if let Type::Array { element, .. } = ty {
            self.require_claim((**element).clone(), class, span);
            return Some(Self::derived_callee(ty, result, member, span));
        }
        if let Type::Tuple(parts) = ty {
            for part in parts {
                self.require_claim(part.clone(), class.clone(), span);
            }
            return Some(Self::derived_callee(ty, result, member, span));
        }
        if *ty == Type::Unit {
            return Some(Self::derived_callee(ty, result, member, span));
        }
        if self.generic_derivation_ready(ty, &class, member, span)
            == Some(false)
        {
            return None;
        }
        self.require_derived_parts(ty, &class, span)?;
        Some(Self::derived_callee(ty, result, member, span))
    }

    pub(in super::super) fn require_derived_parts(
        &mut self,
        ty: &Type,
        class: &Type,
        span: Span,
    ) -> Option<()> {
        let Type::Named { name, arguments } = ty else {
            return None;
        };
        let module = self.owner(&name.origin)?;
        let scope = self.scope(&name.origin)?;
        let (parameters, members) = self.type_item(module, &name.name)?;
        let mut vars = Vars::new(SelfKind::Type(ty.clone()));
        for (parameter, argument) in parameters.iter().zip(arguments) {
            vars.names
                .push((super::last(&parameter.name), argument.clone()));
        }
        let fields: Vec<_> = if let Some(members) = members {
            members
                .iter()
                .flat_map(|m| match m {
                    crate::ast::Member::Field(field) => {
                        core::slice::from_ref(field)
                    }
                    crate::ast::Member::Constructor { fields, .. } => {
                        fields.as_slice()
                    }
                })
                .map(|f| self.lower(&scope, f.ty, &mut vars))
                .collect()
        } else if matches!(name.origin, Origin::Prelude)
            && matches!(name.name.as_str(), "Vec" | "Deque")
        {
            arguments.clone()
        } else {
            return None;
        };
        for field in fields {
            let present = self.state.obligations.iter().any(|o| matches!(&o.obligation, Obligation::Claim { head, class: c, .. } if self.apply(head) == field && c == class));
            if !present {
                self.require_claim(field, class.clone(), span);
            }
        }
        Some(())
    }

    fn derived_callee(
        ty: &Type,
        result: Type,
        member: &str,
        span: Span,
    ) -> Callee {
        let mut spots = Vec::new();
        if member != "show" {
            spots.push(super::Slot {
                place_kind: crate::typed::Place::Parameter(None),
                name: None,
                ty: ty.clone(),
                default: false,
                value: None,
                site: span,
            });
        }
        let slot = spots.len();
        spots.push(super::Slot {
            place_kind: crate::typed::Place::Parameter(Some(String::from(
                "self",
            ))),
            name: Some(String::from("self")),
            ty: ty.clone(),
            default: false,
            value: None,
            site: span,
        });
        let mut callee = Callee::plain(result);
        callee.spots = Some(spots);
        callee.self_slot = Some(slot);
        callee.selected = Some(crate::typed::Selected::Derived {
            ty: ty.clone(),
            kind: match member {
                "eq" => crate::hir::Derived::Eq,
                "cmp" => crate::hir::Derived::Cmp,
                _ => crate::hir::Derived::Show,
            },
        });
        callee
    }

    /// The site of an accepted line's inherent member of its type.
    fn frame_member(
        &self,
        owner: &crate::types::TypeName,
        member: &str,
    ) -> Option<Span> {
        let Origin::Line(line) = owner.origin else {
            return None;
        };
        let key = ((line, owner.name.clone()), String::from(member));
        let (start, end) = *self.frame?.accepted.members.get(&key)?;
        Some(Span { start, end })
    }
}
