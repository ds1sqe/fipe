//! The choice among a type's overloaded members: the member types its
//! claims require, the callee that defers the choice and the member a
//! known argument meaning selects.
use super::{Callee, Infer, Slot};
use crate::{token::Span, types::Type};
use alloc::{string::String, vec::Vec};

impl Infer<'_> {
    pub(super) fn member_choices(
        &mut self,
        head: &Type,
        member: &str,
    ) -> Vec<Type> {
        let mut choices = Vec::new();
        for class in self.claims(head, true) {
            for required in self.member_limits(
                &class,
                head,
                Span::default(),
                &mut Vec::new(),
            ) {
                if let crate::types::Obligation::Member { name, ty, .. } =
                    required
                {
                    if name == member && !choices.contains(&ty) {
                        choices.push(ty);
                    }
                }
            }
        }
        choices
    }

    pub(super) fn overloaded_member(
        &mut self,
        head: &Type,
        member: &str,
    ) -> Option<Callee> {
        if self.member_choices(head, member).len() < 2 {
            return None;
        }
        let self_slot = self.overloaded_self_slot(head, member);
        let argument = self.fresh();
        let mut callee = Callee::plain(self.fresh());
        callee.spots = Some(
            (0..2)
                .map(|index| Slot {
                    place_kind: crate::typed::Place::Parameter(
                        (index == self_slot).then(|| String::from("self")),
                    ),
                    name: (index == self_slot).then(|| String::from("self")),
                    ty: if index == self_slot {
                        head.clone()
                    } else {
                        argument.clone()
                    },
                    default: false,
                    value: None,
                    site: Span::default(),
                })
                .collect(),
        );
        callee.self_slot = Some(self_slot);
        callee.conversion = Some((head.clone(), String::from(member)));
        Some(callee)
    }

    /// Find the written self position in the member's first arms block.
    fn overloaded_self_slot(&self, head: &Type, member: &str) -> usize {
        let Type::Named { name: owner, .. } = head else {
            return 1;
        };
        for (module, _) in self.impl_scopes(&owner.origin, &owner.name) {
            for members in super::lower::impls(module, &owner.name) {
                for entry in members {
                    let crate::ast::ImplMember::Named {
                        name,
                        value: Some(value),
                        ..
                    } = entry
                    else {
                        continue;
                    };
                    if super::last(name) != member {
                        continue;
                    }
                    let crate::ast::ExprKind::Arms(arms) =
                        &module.expressions[value.0].kind
                    else {
                        continue;
                    };
                    return super::arms::heads_in(module, arms)
                        .iter()
                        .position(|h| h.name.as_deref() == Some("self"))
                        .unwrap_or(1);
                }
            }
        }
        1
    }

    pub(super) fn select_member(
        &mut self,
        head: &Type,
        member: &str,
        source: &Type,
        span: Span,
    ) -> Type {
        let choices = self.member_choices(head, member);
        let sources: Vec<_> = choices
            .iter()
            .filter_map(|ty| match ty {
                Type::Function { parameter, .. } => Some((**parameter).clone()),
                _ => None,
            })
            .collect();
        self.choose_meaning(source, &sources, head, span)
            .map_or_else(|| self.fresh(), |i| choices[i].clone())
    }
}
