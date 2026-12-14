//! Conversion and supplied members from the impls in scope.
use super::lower::{Scope, SelfKind, Vars};
use super::{Callee, Infer, Reason};
use crate::{
    ast::{self, Entry, ImplMember, ItemKind, Module, Name},
    resolve::Origin,
    token::Span,
    types::Type,
};
use alloc::{string::String, vec::Vec};

impl<'a> Infer<'a> {
    pub(in super::super) fn conversion_members(
        &mut self,
        origin: &Origin,
        owner: &str,
        ty: &Type,
        member: &str,
        span: Span,
    ) -> Vec<Callee> {
        // Ordinary local members are collected from their registered items by
        // the callers; supplied members must not add those definitions again.
        if *origin == Origin::This
            && self.declared_home.is_none()
            && self.checked_file_scope.is_none()
        {
            return Vec::new();
        }
        let mut callees = Vec::new();
        if let Origin::File(stem) = origin {
            let Some((module, typed)) = self.file_typed(stem, span) else {
                return callees;
            };
            for members in super::lower::impls(module, owner) {
                for entry in members {
                    let ImplMember::Named { public, name, .. } = entry else {
                        continue;
                    };
                    if super::last(name) != member
                        || (!*public
                            && !module.claim_member(name.span)
                            && !self.private_owner(origin))
                    {
                        continue;
                    }
                    if let Some((_, local)) =
                        typed.frozen.iter().find(|(site, _)| {
                            *site == (name.span.start, name.span.end)
                        })
                    {
                        let (ty, meanings, owner) =
                            self.imported_member(local, stem, span);
                        let mut callee =
                            self.with_heads(ty, local.heads.as_deref());
                        callee.meanings = meanings;
                        callee.owner = owner;
                        callee.selected = Some(crate::typed::Selected::Value {
                            origin: origin.clone(),
                            site: name.span,
                        });
                        callees.push(callee);
                    }
                }
            }
        } else if matches!(origin, Origin::Line(_)) {
            for (module, _) in self.impl_scopes(origin, owner) {
                self.frozen_members(module, owner, member, span, &mut callees);
            }
        } else {
            callees = self.supplied_members(origin, owner, ty, member, span);
        }
        callees
    }

    /// The members named `member` that the impls of `owner` in an
    /// accepted line's `module` bound, as that line froze them.
    fn frozen_members(
        &mut self,
        module: &Module,
        owner: &str,
        member: &str,
        span: Span,
        callees: &mut Vec<Callee>,
    ) {
        for members in super::lower::impls(module, owner) {
            for entry in members {
                let ImplMember::Named { name, .. } = entry else {
                    continue;
                };
                if super::last(name) == member
                    && self.frame.is_some_and(|f| {
                        f.locals.contains_key(&(name.span.start, name.span.end))
                    })
                {
                    callees.push(self.local(name.span, span));
                }
            }
        }
    }

    /// The origin under which an impl found in `scope` is checked, for
    /// a type of `origin`: this module's own for an impl the entry
    /// writes for an accepted line's type. `None` for an accepted
    /// line's impl: it was typed with its line and is frozen, never
    /// checked again under the line of the type.
    const fn impl_origin<'o>(
        scope: &Scope<'_>,
        origin: &'o Origin,
    ) -> Option<&'o Origin> {
        match scope {
            Scope::Line { .. } => None,
            Scope::This => Some(&Origin::This),
            Scope::Declared { .. } => Some(origin),
        }
    }

    pub(super) fn supplied_member(
        &mut self,
        origin: &Origin,
        owner: &str,
        named: &Type,
        member: &str,
        span: Span,
    ) -> Option<Callee> {
        self.supplied_members(origin, owner, named, member, span)
            .into_iter()
            .next()
    }

    pub fn supplied_members(
        &mut self,
        origin: &Origin,
        owner: &str,
        named: &Type,
        member: &str,
        span: Span,
    ) -> Vec<Callee> {
        if *origin == Origin::This {
            if let Some(stem) = self.checked_file_scope.clone() {
                return self.checked_file_scope_members(
                    &stem, owner, named, member, span,
                );
            }
        }
        let mut callees = Vec::new();
        for (module, scope) in self.impl_scopes(origin, owner) {
            let Some(origin) = Self::impl_origin(&scope, origin) else {
                self.frozen_members(module, owner, member, span, &mut callees);
                continue;
            };
            for members in super::lower::impls(module, owner) {
                for entry in members {
                    if let Some(callee) = self.impl_entry_callee(
                        (module, &scope),
                        (origin, owner),
                        named,
                        member,
                        entry,
                        span,
                    ) {
                        callees.push(callee);
                    }
                }
            }
        }
        callees
    }

    fn impl_entry_callee(
        &mut self,
        (module, scope): (&'a Module, &Scope<'a>),
        (origin, owner): (&Origin, &str),
        named: &Type,
        member: &str,
        entry: &ImplMember,
        span: Span,
    ) -> Option<Callee> {
        let ImplMember::Named {
            name,
            annotation,
            value,
            ..
        } = entry
        else {
            return None;
        };
        if super::last(name) != member {
            return None;
        }
        let written = if value.is_some() {
            let callee = self.written_supplied_member(
                origin, owner, module, name, named, span,
            )?;
            if annotation.is_none() {
                return Some(callee);
            }
            Some(callee)
        } else {
            None
        };
        let ty = (*annotation)?;
        let mut vars = Vars::new(SelfKind::Type(named.clone()));
        if let Type::Named { arguments, .. } = named {
            if let Some((parameters, _)) = self.type_item(module, owner) {
                for (parameter, argument) in parameters.iter().zip(arguments) {
                    vars.names
                        .push((super::last(&parameter.name), argument.clone()));
                }
            }
        }
        let (slots, result, self_slot) = self.signature(scope, ty, &mut vars);
        let self_slot =
            super::contracts::supplied_self_spot(member, &slots, self_slot);
        let source_contract = if written.is_none() {
            self.original_supplied(origin, owner, module, ty, name)
        } else {
            None
        };
        let mut callee = self.finish_declared_callee(
            slots,
            result,
            self_slot,
            vars,
            span,
            source_contract,
        );
        callee.home = Some(origin.clone());
        if let Some(written) = written {
            self.overlay_written_member(
                written,
                callee,
                (module, ty),
                origin,
                name,
                span,
            )
        } else {
            callee.selected = Some(crate::typed::Selected::Declared {
                origin: origin.clone(),
                site: name.span,
            });
            Some(callee)
        }
    }

    fn overlay_written_member(
        &mut self,
        mut written: Callee,
        declared: Callee,
        declaration: (&Module, crate::ast::TypeId),
        origin: &Origin,
        name: &Name,
        span: Span,
    ) -> Option<Callee> {
        let (module, annotation) = declaration;

        self.unify(&declared.whole(), &written.whole(), span, name.span);
        // Retain the declared parameter/result limits while the
        // checked heads keep their actual raw boundary and self.
        if let Some(spots) = &mut written.spots {
            let Some((parameters, result)) =
                self.peel(&declared.whole(), spots.len())
            else {
                self.error(
                    span,
                    Reason::DeclarationValue {
                        name: super::last(name),
                        origin: origin.clone(),
                        declaration: name.span,
                    },
                );
                return None;
            };
            for (slot, parameter) in spots.iter_mut().zip(parameters) {
                slot.ty = parameter;
            }
            written.ty = result;
        } else {
            // An alias without checked heads has no raw boundary;
            // retain the complete declared type before overlay.
            written.ty = declared.whole();
        }
        written.parameters = declared.parameters;
        self.overlay_declared_signature(
            &mut written,
            module,
            annotation,
            origin,
            (&super::last(name), name.span),
            span,
        );

        Some(written)
    }

    fn written_supplied_member(
        &mut self,
        origin: &Origin,
        owner: &str,
        module: &Module,
        name: &Name,
        named: &Type,
        span: Span,
    ) -> Option<Callee> {
        let mut callee = if *origin == Origin::This
            || self.declared_home.as_ref() == Some(origin)
        {
            let index =
                self.items.iter().position(|item| item.site == name.span)?;
            self.item_callee(index, span)
        } else {
            if matches!(
                self.file_cache.constructor(&(origin.clone(), name.span)),
                Some(crate::typed::files::Constructor::Checking(_))
            ) {
                self.error(
                    span,
                    Reason::DeclarationValue {
                        name: super::last(name),
                        origin: origin.clone(),
                        declaration: name.span,
                    },
                );
                return None;
            }
            let local =
                self.supplied_constructor(origin, owner, module, name.span)?;
            let body = module.entries.iter().find_map(|entry| match entry {
                Entry::Item(ast::Item {
                    kind: ItemKind::Impl { members, .. },
                    ..
                }) => members.iter().find_map(|entry| match entry {
                    ImplMember::Named {
                        name: found, value, ..
                    } if found.span == name.span => *value,
                    _ => None,
                }),
                _ => None,
            });
            let source_contract = body.and_then(|value| {
                self.original_written(
                    origin,
                    &super::last(name),
                    name.span,
                    value,
                    &local.scheme.rehome(origin),
                    local.owner.as_ref().map(|ty| ty.rehome(origin)),
                )
            });
            let (ty, meanings, owner) =
                self.imported_declared_member(&local, origin, span);
            let mut callee = self.with_heads(ty, local.heads.as_deref());
            callee.source_contract = source_contract;
            callee.meanings = meanings;
            callee.owner = owner;
            callee.selected = Some(crate::typed::Selected::Value {
                origin: origin.clone(),
                site: name.span,
            });
            callee
        };
        if let Some(owner) = &callee.owner {
            self.unify(owner, named, span, name.span);
        }
        callee.home = Some(origin.clone());
        Some(callee)
    }

    /// A File default uses the already checked members of its own module.
    /// Its types remain `This`, while definition/cache identity stays the File.
    fn checked_file_scope_members(
        &mut self,
        stem: &str,
        owner: &str,
        named: &Type,
        member: &str,
        span: Span,
    ) -> Vec<Callee> {
        let origin = Origin::File(String::from(stem));
        let module = self
            .owner(&origin)
            .expect("checked File scope has its module");
        let typed = self
            .cached_file(stem)
            .expect("checked File scope has completed metadata")
            .typed;
        let mut callees = Vec::new();
        for members in super::lower::impls(module, owner) {
            for entry in members {
                let ImplMember::Named {
                    name,
                    value: Some(_),
                    ..
                } = entry
                else {
                    continue;
                };
                if super::last(name) != member {
                    continue;
                }
                let Some((_, local)) = typed.frozen.iter().find(|(site, _)| {
                    *site == (name.span.start, name.span.end)
                }) else {
                    continue;
                };
                // Frozen variables belong to the File's substitution: import the
                // complete scheme/owner pair, retaining local nominal spelling.
                let (ty, meanings, owner) =
                    self.imported_declared_member(local, &Origin::This, span);
                let mut callee = self.with_heads(ty, local.heads.as_deref());
                callee.meanings = meanings;
                callee.owner = owner;
                callee.home = Some(Origin::File(String::from(stem)));
                callee.selected = Some(crate::typed::Selected::Value {
                    origin: Origin::File(String::from(stem)),
                    site: name.span,
                });
                callees.push(self.bind_member_owner(callee, named, span));
            }
        }
        callees
    }

    /// The modules that may hold impls of type `ty`: its own, or for an
    /// accepted line's type, this module and the lines with its impls.
    pub(in super::super) fn impl_scopes(
        &self,
        origin: &Origin,
        ty: &str,
    ) -> Vec<(&'a Module, Scope<'a>)> {
        let Origin::Line(line) = origin else {
            return self
                .owner(origin)
                .zip(self.scope(origin))
                .into_iter()
                .collect();
        };
        let mut scopes = alloc::vec![(self.module, Scope::This)];
        let lines = self
            .frame
            .and_then(|f| f.accepted.impls.get(&(*line, String::from(ty))));
        for index in lines.into_iter().flatten() {
            let origin = Origin::Line(*index);
            if let (Some(module), Some(scope)) =
                (self.owner(&origin), self.scope(&origin))
            {
                scopes.push((module, scope));
            }
        }
        scopes
    }
}
