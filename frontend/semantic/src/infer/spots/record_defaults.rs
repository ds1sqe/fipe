//! Complete constructor fields and prepare derived and nested defaults.

use super::{prelude, Infer};
use crate::{
    resolve::{Origin, Target},
    token::Span,
    types::Type,
};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(in super::super) fn record_constructors(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let uses: Vec<_> = self
            .state
            .selected
            .iter()
            .filter_map(|(site, selected)| {
                let crate::typed::Selected::Constructor { ty, name } = selected
                else {
                    return None;
                };
                self.state.bound.get(site).map(|bound| {
                    (*site, self.apply(ty), name.clone(), bound.clone())
                })
            })
            .collect();
        for ((start, end), ty, label, mut bound) in uses {
            let Type::Named { name, .. } = &ty else {
                continue;
            };
            let span = Span { start, end };
            let callee = self.constructor_fields_kind(
                &name.origin,
                &name.name,
                &label,
                true,
                true,
            );
            self.unify(&callee.ty, &ty, span, span);
            let Some(slots) = callee.spots else { continue };
            let mut fields: Vec<_> = bound
                .spots
                .iter()
                .map(|(site, _)| {
                    slots
                        .iter()
                        .position(|slot| slot.site == *site)
                        .expect("constructor spot")
                })
                .collect();
            let listing = self.snapshot();
            for (field, slot) in slots.iter().enumerate() {
                if fields.contains(&field) {
                    continue;
                }
                let value = if slot.value.is_some() {
                    self.declared_default(&name.origin, &slots, field, span);
                    self.state
                        .default_instances
                        .get(&(start, end, field))
                        .map_or_else(
                            || {
                                crate::typed::DefaultValue::Type(
                                    self.apply(&slot.ty),
                                )
                            },
                            |instance| {
                                crate::typed::DefaultValue::Expression(
                                    alloc::boxed::Box::new(instance.clone()),
                                )
                            },
                        )
                } else {
                    self.default_value(&slot.ty, span)
                };
                bound.defaults.push((bound.spots.len(), value));
                bound.spots.push((slot.site, self.apply(&slot.ty)));
                fields.push(field);
            }
            self.keep_except(listing, super::trial::Field::DefaultInstances);
            bound.defaults.sort_by_key(|(spot, _)| fields[*spot]);
            self.insert(|s| &mut s.bound, (start, end), bound);
            self.insert(|s| &mut s.constructor_fields, (start, end), fields);
        }
    }

    pub(in super::super) fn record_defaults(&mut self) {
        if !self.state.errors.is_empty() {
            return;
        }
        let uses: Vec<_> = self
            .state
            .selected
            .iter()
            .filter_map(|(site, selected)| {
                if let crate::typed::Selected::Derived {
                    kind: crate::hir::Derived::Default,
                    ty,
                } = selected
                {
                    Some((*site, self.apply(ty)))
                } else {
                    None
                }
            })
            .collect();
        for ((start, end), ty) in uses {
            let deferred = self.module.expressions.iter().any(|expression| {
                matches!(expression.kind, crate::ast::ExprKind::Arms(_))
                    && expression.span.start <= start
                    && end <= expression.span.end
            }) || self.module.entries.iter().any(|entry| {
                matches!(entry, crate::ast::Entry::Item(item)
                    if matches!(item.kind, crate::ast::ItemKind::Impl { .. })
                        && item.span.start <= start
                        && end <= item.span.end)
            });
            let value = if deferred && self.has_claim(&ty, &prelude("Default"))
            {
                crate::typed::DefaultValue::Type(ty)
            } else {
                let mut value = self.default_value(&ty, Span { start, end });
                if deferred {
                    self.defer_default_member(&mut value);
                }
                value
            };
            self.insert(|s| &mut s.derived_defaults, (start, end), value);
        }
    }

    pub(in super::super) fn dynamic_default_value(
        &mut self,
        mut value: crate::typed::DefaultValue,
    ) -> crate::typed::DefaultValue {
        if let crate::typed::DefaultValue::Record { fields, .. } = &mut value {
            for (_, _, field) in fields {
                self.defer_default_member(field);
            }
        }
        value
    }

    fn defer_default_member(&mut self, value: &mut crate::typed::DefaultValue) {
        use crate::typed::DefaultValue;
        match value {
            DefaultValue::Record { ty, .. }
                if self.has_claim(ty, &prelude("Default")) =>
            {
                // A nested member must see a later written session block.
                *value = DefaultValue::Type(ty.clone());
            }
            DefaultValue::Record { fields, .. } => {
                for (_, _, field) in fields {
                    self.defer_default_member(field);
                }
            }
            DefaultValue::Array { element, .. } => {
                self.defer_default_member(element);
            }
            DefaultValue::Expression(expression) => {
                let replacements: Vec<_> = expression
                    .typed
                    .derived_defaults
                    .iter()
                    .filter_map(|(site, value)| match value {
                        DefaultValue::Record { ty, .. }
                            if self.has_claim(ty, &prelude("Default")) =>
                        {
                            Some((*site, ty.clone()))
                        }
                        _ => None,
                    })
                    .collect();
                if !replacements.is_empty() {
                    let typed = expression.typed.make_mut();
                    for (site, ty) in replacements {
                        typed
                            .derived_defaults
                            .insert(site, DefaultValue::Type(ty));
                    }
                }
            }
            _ => (),
        }
    }

    pub(in super::super) fn default_value(
        &mut self,
        ty: &Type,
        span: Span,
    ) -> crate::typed::DefaultValue {
        let ty = self.apply(ty);
        if let Type::Limited { meaning, .. } = &ty {
            return self.default_value(meaning, span);
        }
        if let Type::Named { name, .. } = &ty {
            if self.claim_member_count(&ty, &prelude("Default"), "default") > 0
            {
                let callee = self.type_member(
                    &Target::Type {
                        origin: name.origin.clone(),
                        name: name.name.clone(),
                    },
                    "default",
                    span,
                );
                self.unify(&callee.ty, &ty, span, span);
                let contract = callee
                    .host_use()
                    .map(|usage| usage.applied(&self.state.subst));
                if let Some(selected) = callee.selected {
                    return crate::typed::DefaultValue::Prepared {
                        contract,
                        selected: alloc::boxed::Box::new(
                            selected.applied(&self.state.subst),
                        ),
                        meanings: callee
                            .meanings
                            .iter()
                            .map(|ty| self.apply(ty))
                            .collect(),
                        ty: self.apply(&callee.ty),
                    };
                }
            }
        }
        match &ty {
            Type::Named { name, .. } if name.origin != Origin::Prelude => {
                let callee = self.constructor_fields_kind(
                    &name.origin,
                    &name.name,
                    &name.name,
                    true,
                    true,
                );
                self.unify(&callee.ty, &ty, span, span);
                let slots = callee.spots.unwrap_or_default();
                let listing = self.snapshot();
                let mut fields = Vec::new();
                for (index, slot) in slots.iter().enumerate() {
                    let value = if slot.value.is_some() {
                        self.declared_default(
                            &name.origin,
                            &slots,
                            index,
                            span,
                        );
                        self.state
                            .default_instances
                            .get(&(span.start, span.end, index))
                            .map_or_else(
                                || {
                                    crate::typed::DefaultValue::Type(
                                        self.apply(&slot.ty),
                                    )
                                },
                                |instance| {
                                    crate::typed::DefaultValue::Expression(
                                        alloc::boxed::Box::new(
                                            instance.clone(),
                                        ),
                                    )
                                },
                            )
                    } else {
                        self.default_value(&slot.ty, span)
                    };
                    fields.push((slot.site, self.apply(&slot.ty), value));
                }
                self.keep_except(
                    listing,
                    super::trial::Field::DefaultInstances,
                );
                return crate::typed::DefaultValue::Record { ty, fields };
            }
            Type::Array { element, .. } => {
                let element =
                    alloc::boxed::Box::new(self.default_value(element, span));
                return crate::typed::DefaultValue::Array { ty, element };
            }
            _ => (),
        }
        crate::typed::DefaultValue::Type(ty)
    }
}
