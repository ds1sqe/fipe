//! Declare impl members and source bindings as items before their lines.
use super::{last, lower, Body, Group, Infer, Item, Key, Status};
use crate::{
    ast::{Arm, Entry, ExprKind, ImplMember, ItemKind},
    resolve::Target,
    token::Span,
    typed::binding::Head,
    types::Type,
};
use alloc::{vec, vec::Vec};

impl Infer<'_> {
    /// The impl members of this module, known before their lines: one
    /// group per impl, in order.
    pub fn declare(&mut self) {
        let module = self.module;
        for entry in &module.entries {
            if let Entry::Item(item) = entry {
                if let ItemKind::Impl {
                    target,
                    claim,
                    members,
                } = &item.kind
                {
                    self.declare_impl(*target, *claim, members);
                    let names = self.outside_names(item.span);
                    if let Some(group) = self.groups.last_mut() {
                        group.names = names;
                    }
                }
            }
        }
    }

    pub fn declare_source_bindings(&mut self) {
        for entry in &self.module.entries {
            let Entry::Line(id) = entry else { continue };
            let ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } = &self.module.expressions[id.0].kind
            else {
                continue;
            };
            let crate::ast::PatternKind::Name(name) =
                &self.module.patterns[pattern.0].kind
            else {
                continue;
            };
            let arms = match &self.module.expressions[value.0].kind {
                ExprKind::Arms(arms) => Some(arms.as_slice()),
                _ => None,
            };
            let ty = match (annotation, arms) {
                (Some(annotation), _) => self.lower_here(*annotation),
                (None, Some(arms)) => self.skeleton(arms),
                (None, None) => self.fresh(),
            };
            let mut item = Item::new(
                Key::Binding(last(name)),
                ty,
                arms.map(|a| self.heads(a)),
                name.span,
            );
            item.body = Some(Body::Value(*value));
            item.annotated = annotation.is_some();
            let group = self.groups.len();
            let first = self.items.len();
            self.push_item(item, group);
            self.groups.push(Group {
                members: vec![first],
                self_type: None,
                names: Vec::new(),
            });
        }
    }

    /// The sites of the bindings named inside `span` but bound outside.
    fn outside_names(&self, span: Span) -> Vec<Span> {
        let inside = |s: Span| span.start <= s.start && s.end <= span.end;
        let mut names = Vec::new();
        for (id, target) in self.resolved.expressions() {
            let mut target = target;
            while let Target::Members { head, .. } = target {
                target = head;
            }
            if let Target::Local { site } = target {
                if inside(self.span(id)) && !inside(*site) {
                    names.push(*site);
                }
            }
        }
        names
    }

    fn declare_impl(
        &mut self,
        target: crate::ast::TypeId,
        claim: Option<crate::ast::TypeId>,
        members: &[ImplMember],
    ) {
        let module = self.module;
        let group = self.groups.len();
        let ty = lower::named(module, target).unwrap_or_default();
        let self_type = self.lower_here(target);
        self.self_type = Some(self_type.clone());
        let class = claim.map(|id| self.lower_here(id));
        let required = class
            .as_ref()
            .map(|class| {
                self.member_limits(
                    class,
                    &self_type,
                    module.types[target.0].span,
                    &mut Vec::new(),
                )
            })
            .unwrap_or_default();
        let first = self.items.len();
        let mut constructor = Vec::new();
        for member in members {
            match member {
                // A program member with no value, which resolve reports.
                ImplMember::Named { value: None, .. } => {}
                ImplMember::Named {
                    public,
                    name,
                    annotation,
                    value: Some(value),
                    ..
                } => {
                    let arms = match &module.expressions[value.0].kind {
                        ExprKind::Arms(arms) => Some(arms.as_slice()),
                        _ => None,
                    };
                    let member_ty = match (annotation, arms) {
                        (Some(annotation), _) => self.lower_here(*annotation),
                        (None, Some(arms)) => self.skeleton(arms),
                        (None, None) => self.fresh(),
                    };
                    let heads = arms.map(|arms| self.heads(arms));
                    if let Some(heads) = &heads {
                        self.self_parameter(&member_ty, heads, name.span);
                    }
                    let key = Key::Member(ty.clone(), last(name));
                    let mut item = Item::new(key, member_ty, heads, name.span);
                    item.public = *public;
                    item.annotated = annotation.is_some();
                    item.body = Some(Body::Value(*value));
                    if let Some(class) = &class {
                        self.constrain_claim_member(
                            class,
                            &self_type,
                            &required,
                            &item,
                            module.types[target.0].span,
                        );
                    }
                    self.push_item(item, group);
                }
                ImplMember::Constructor { arm, .. } => {
                    constructor.push(arm.clone());
                }
            }
        }
        if !constructor.is_empty() {
            let skeleton = self.skeleton(&constructor);
            let heads = Some(self.heads(&constructor));
            let site = item_span(&constructor);
            let mut item =
                Item::new(Key::Constructor(ty), skeleton, heads, site);
            item.body = Some(Body::Arms(constructor));
            self.push_item(item, group);
        }
        self.groups.push(Group {
            members: (first..self.items.len()).collect(),
            self_type: Some(self_type),
            names: Vec::new(),
        });
        self.self_type = None;
    }

    fn push_item(&mut self, mut item: Item, group: usize) {
        item.group = group;
        self.items.push(item);
        self.state.status.push(Status::Pending);
    }

    /// In an impl member the parameter `self` has type `Self`.
    fn self_parameter(&mut self, ty: &Type, heads: &[Head], span: Span) {
        let Some(self_type) = self.self_type.clone() else {
            return;
        };
        let Some((parameters, _)) = self.peel(ty, heads.len()) else {
            return;
        };
        for (head, parameter) in heads.iter().zip(parameters) {
            if head.name.as_deref() == Some("self") {
                self.unify(&parameter, &self_type, span, span);
            }
        }
    }
}

fn item_span(arms: &[Arm]) -> Span {
    arms.first().map_or_else(Span::default, |arm| arm.span)
}
