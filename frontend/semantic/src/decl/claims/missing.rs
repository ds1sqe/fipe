//! Each listed claim needs a blanket block or a way to derive or supply
//! every member.
use super::{owner::Owner, Error, Work};
use crate::ast::{Entry, ImplMember, ItemKind, Module, TypeId, TypeKind};
use alloc::{string::String, vec::Vec};

impl<E, F: FnMut(u64) -> Result<(), E>> Work<'_, F> {
    pub(super) fn check_missing(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        for entry in &module.entries {
            self.charge(1)?;
            let Entry::Item(item) = entry else { continue };
            let ItemKind::Type {
                name,
                base: Some(base),
                parameters,
                members: Some(_),
                ..
            } = &item.kind
            else {
                continue;
            };
            let declaration = self.declared_owner(name, parameters)?;
            let parts =
                if let TypeKind::Both(parts) = &module.types[base.0].kind {
                    self.charge(parts.len() as u64)?;
                    parts.clone()
                } else {
                    self.charge(1)?;
                    alloc::vec![*base]
                };
            self.charge(parts.len() as u64)?;
            for part in parts {
                self.check_missing_part(
                    module,
                    others,
                    &declaration,
                    part,
                    errors,
                )?;
            }
        }
        Ok(())
    }
    /// Check how a type satisfies one part of its listed claim.
    fn check_missing_part(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        declaration: &Owner,
        part: TypeId,
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        let mut names = Vec::new();
        if !self.asked(module, part, others, &mut Vec::new(), &mut names)?
            || names.is_empty()
        {
            return Ok(());
        }
        if self.derives(module, part, others, &mut Vec::new())? {
            return Ok(());
        }
        let wanted = self.contextual_key(module, part, &declaration.names)?;
        if !self.has_blanket_block(module, others, declaration, &wanted)? {
            let mut all = true;
            self.charge(names.len() as u64)?;
            for name in &names {
                if self.derived_member(module, part, name, others)? {
                    continue;
                }
                if !self.member_supplied(
                    module,
                    others,
                    declaration,
                    part,
                    name,
                )? {
                    all = false;
                    break;
                }
            }
            if !all {
                self.error(
                    errors,
                    module.types[part.0].span,
                    "listed claim has no block or derived member",
                )?;
            }
        }
        Ok(())
    }
    /// Look for a blanket block that lists the requested claim.
    fn has_blanket_block(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        declaration: &Owner,
        wanted: &str,
    ) -> Result<bool, E> {
        let mut present = false;
        for entry in &module.entries {
            self.charge(1)?;
            if let Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Impl {
                        target,
                        claim: Some(claim),
                        ..
                    },
                ..
            }) = entry
            {
                let context = self.owner(module, *target)?;
                if context.path == declaration.path
                    && context.blanket
                    && self.listed_in(
                        module,
                        *claim,
                        wanted,
                        &context.names,
                        others,
                        &mut Vec::new(),
                    )?
                {
                    present = true;
                    break;
                }
            }
        }
        Ok(present)
    }
    /// Look for a blanket block that supplies this member through
    /// a listed limit.
    fn member_supplied(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        declaration: &Owner,
        part: TypeId,
        name: &str,
    ) -> Result<bool, E> {
        let mut found = false;
        for entry in &module.entries {
            self.charge(1)?;
            let Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Impl {
                        target,
                        claim: Some(claim),
                        members,
                    },
                ..
            }) = entry
            else {
                continue;
            };
            let context = self.owner(module, *target)?;
            if context.path == declaration.path && context.blanket {
                let claim =
                    self.contextual_key(module, *claim, &context.names)?;
                if self.listed_in(
                    module,
                    part,
                    &claim,
                    &declaration.names,
                    others,
                    &mut Vec::new(),
                )? {
                    self.charge(members.len() as u64)?;
                    if members.iter().any(|m| {
                        matches!(
                            m,
                            ImplMember::Named { name: n, .. }
                                if n.segments.last().is_some_and(|n| n == name)
                        )
                    }) {
                        found = true;
                        break;
                    }
                }
            }
        }
        Ok(found)
    }
    fn derives(
        &mut self,
        module: &Module,
        id: TypeId,
        others: &[(&str, &Module)],
        visiting: &mut Vec<String>,
    ) -> Result<bool, E> {
        self.charge(1)?;
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => {
                self.charge(parts.len() as u64)?;
                for part in parts {
                    if !self.derives(module, *part, others, visiting)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            TypeKind::Named { name, .. } => {
                let text = self.key(module, id)?;
                self.charge(visiting.len() as u64)?;
                if visiting.contains(&text) {
                    return Ok(false);
                }
                self.charge(1)?;
                visiting.push(text);
                let mut own = None;
                for entry in &module.entries {
                    self.charge(1)?;
                    if let Entry::Item(crate::ast::Item {
                        kind:
                            ItemKind::Type {
                                name: n,
                                base,
                                limits,
                                ..
                            },
                        ..
                    }) = entry
                    {
                        self.charge(n.segments.len() as u64)?;
                        if n.segments == name.segments {
                            own = Some((base, limits));
                            break;
                        }
                    }
                }
                let builtin = others.is_empty() || own.is_none();
                let mut result = builtin
                    && name.segments.len() == 1
                    && matches!(
                        name.segments[0].as_str(),
                        "Eq" | "Ord" | "Show" | "Default"
                    );
                if !result {
                    if let Some((Some(base), limits)) = own {
                        if limits.is_empty() {
                            result =
                                self.derives(module, *base, others, visiting)?;
                        }
                    }
                }
                visiting.pop();
                Ok(result)
            }
            _ => Ok(false),
        }
    }
}
