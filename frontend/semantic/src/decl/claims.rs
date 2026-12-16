//! Declaration blocks must supply exactly the named limit's members.
//! This file holds the entry points, metered text helpers and checks for
//! each block. Its children find owners and keys, walk limit bases and
//! check for missing blocks.
mod bases;
mod missing;
mod owner;

use super::{Error, Reason};
use crate::{
    ast::{Entry, ImplMember, ItemKind, Module, TypeId, TypeKind},
    token::Span,
};
use alloc::{string::String, vec::Vec};
use core::convert::Infallible;
use owner::Owner;

pub fn check(
    module: &Module,
    others: &[(&str, &Module)],
    errors: &mut Vec<Error>,
) {
    check_with_work(module, others, errors, &mut |_| Ok::<_, Infallible>(()))
        .unwrap_or_else(|never| match never {});
}

pub fn check_with_work<E>(
    module: &Module,
    others: &[(&str, &Module)],
    errors: &mut Vec<Error>,
    work: &mut impl FnMut(u64) -> Result<(), E>,
) -> Result<(), E> {
    Work(work).check(module, others, errors)
}

// Only accounting state: both entry points run the same declaration rules.
struct Work<'a, F>(&'a mut F);

impl<E, F: FnMut(u64) -> Result<(), E>> Work<'_, F> {
    fn charge(&mut self, amount: u64) -> Result<(), E> {
        (self.0)(amount)
    }
    fn text(&mut self, text: &str) -> Result<String, E> {
        self.charge(text.len() as u64)?;
        Ok(String::from(text))
    }
    fn append(&mut self, text: &mut String, part: &str) -> Result<(), E> {
        self.charge(part.len() as u64)?;
        text.push_str(part);
        Ok(())
    }
    fn join(&mut self, parts: &[String], separator: &str) -> Result<String, E> {
        self.charge(parts.len() as u64)?;
        let mut text = String::new();
        for (index, part) in parts.iter().enumerate() {
            if index != 0 {
                self.append(&mut text, separator)?;
            }
            self.append(&mut text, part)?;
        }
        Ok(text)
    }
    fn error(
        &mut self,
        errors: &mut Vec<Error>,
        span: Span,
        problem: &str,
    ) -> Result<(), E> {
        self.charge(1)?;
        let problem = self.text(problem)?;
        errors.push(Error {
            span,
            reason: Reason::ClaimBlock { problem },
        });
        Ok(())
    }
    fn check(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        self.check_missing(module, others, errors)?;
        let mut blocks = Vec::new();
        for entry in &module.entries {
            self.charge(1)?;
            let Entry::Item(item) = entry else { continue };
            self.check_block(module, others, item, &mut blocks, errors)?;
        }
        Ok(())
    }
    /// Check the target, listing and members of a single claim block.
    fn check_block(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        item: &crate::ast::Item,
        blocks: &mut Vec<(String, String)>,
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        let ItemKind::Impl {
            target,
            claim: Some(claim),
            members,
        } = &item.kind
        else {
            return Ok(());
        };
        let Some(shaped) = self.target_shape(module, *target, others)? else {
            self.error(
                errors,
                module.types[target.0].span,
                "unknown impl target",
            )?;
            return Ok(());
        };
        let mut required = Vec::new();
        if !self.asked(
            module,
            *claim,
            others,
            &mut Vec::new(),
            &mut required,
        )? || required.is_empty()
        {
            self.error(errors, item.span, "unknown member limit")?;
            return Ok(());
        }
        let context = self.owner(module, *target)?;
        let key = (
            self.text(&context.identity)?,
            self.contextual_key(module, *claim, &context.names)?,
        );
        self.check_listed(module, others, &context, &key.1, item.span, errors)?;
        self.charge(blocks.len() as u64)?;
        if blocks.contains(&key) {
            self.error(errors, item.span, "second block for this claim")?;
        }
        self.charge(1)?;
        blocks.push((self.text(&key.0)?, self.text(&key.1)?));
        self.check_supplied(members, &required, item.span, errors)?;
        self.charge(required.len() as u64)?;
        for name in &required {
            let count = self
                .member_count(module, *target, *claim, name, others, errors)?;
            if count == 0
                && !(shaped
                    && self.derived_member(module, *claim, name, others)?)
            {
                let mut problem = self.text("missing claim member ")?;
                self.append(&mut problem, name)?;
                self.error(errors, item.span, &problem)?;
            }
        }
        self.check_plain_overlap(module, &key.0, &required, item.span, errors)?;
        Ok(())
    }
    /// Reject constructors, unasked members and repeated names in the block.
    fn check_supplied(
        &mut self,
        members: &[ImplMember],
        required: &[String],
        span: Span,
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        let mut supplied = Vec::new();
        self.charge(members.len() as u64)?;
        for member in members {
            let ImplMember::Named { name, .. } = member else {
                self.error(
                    errors,
                    span,
                    "a claim does not ask for a constructor",
                )?;
                continue;
            };
            let site = name.span;
            let name = self.text(name.segments.last().unwrap())?;
            self.charge(required.len() as u64)?;
            let asked = required.contains(&name);
            self.charge(supplied.len() as u64)?;
            if !asked {
                let detail = if supplied.contains(&name) {
                    " supplied twice"
                } else {
                    " not asked by the claim"
                };
                self.member_error(errors, site, &name, detail)?;
            }
            self.charge(1)?;
            supplied.push(name);
        }
        Ok(())
    }
    /// Report the first overlapping member in each plain impl for this owner.
    fn check_plain_overlap(
        &mut self,
        module: &Module,
        identity: &str,
        required: &[String],
        span: Span,
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        for other in &module.entries {
            self.charge(1)?;
            let Entry::Item(other) = other else { continue };
            let ItemKind::Impl {
                target,
                claim: None,
                members,
            } = &other.kind
            else {
                continue;
            };
            if identity != self.owner(module, *target)?.identity {
                continue;
            }
            self.charge(members.len() as u64)?;
            for member in members {
                let ImplMember::Named { name, .. } = member else {
                    continue;
                };
                self.charge(required.len() as u64)?;
                if required.contains(name.segments.last().unwrap()) {
                    self.error(
                        errors,
                        span,
                        "member occurs in a plain impl and a claim",
                    )?;
                    break;
                }
            }
        }
        Ok(())
    }
    fn check_listed(
        &mut self,
        module: &Module,
        others: &[(&str, &Module)],
        context: &Owner,
        claim: &str,
        span: Span,
        errors: &mut Vec<Error>,
    ) -> Result<(), E> {
        for declaration in &module.entries {
            self.charge(1)?;
            let Entry::Item(declaration) = declaration else {
                continue;
            };
            let ItemKind::Type {
                name,
                base,
                parameters,
                members: Some(_),
                ..
            } = &declaration.kind
            else {
                continue;
            };
            if self.join(&name.segments, ".")? != context.path {
                continue;
            }
            let Some(names) = self.declaration_names(parameters, context)?
            else {
                continue;
            };
            let listed = match base {
                Some(base) => self.listed_in(
                    module,
                    *base,
                    claim,
                    &names,
                    others,
                    &mut Vec::new(),
                )?,
                None => false,
            };
            if !listed {
                self.error(errors, span, "claim is not listed on the type")?;
            }
        }
        Ok(())
    }
    fn member_error(
        &mut self,
        errors: &mut Vec<Error>,
        span: Span,
        name: &str,
        detail: &str,
    ) -> Result<(), E> {
        let mut problem = self.text("member `")?;
        self.append(&mut problem, name)?;
        self.append(&mut problem, "`")?;
        self.append(&mut problem, detail)?;
        self.error(errors, span, &problem)
    }

    fn member_count(
        &mut self,
        module: &Module,
        target: TypeId,
        claim: TypeId,
        name: &str,
        others: &[(&str, &Module)],
        errors: &mut Vec<Error>,
    ) -> Result<usize, E> {
        let context = self.owner(module, target)?;
        let wanted = self.contextual_key(module, claim, &context.names)?;
        let mut count = 0;
        for entry in &module.entries {
            self.charge(1)?;
            let Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Impl {
                        target,
                        claim: Some(other),
                        members,
                    },
                ..
            }) = entry
            else {
                continue;
            };
            let other_context = self.owner(module, *target)?;
            if context.identity != other_context.identity {
                continue;
            }
            let other_key =
                self.contextual_key(module, *other, &other_context.names)?;
            if self.listed_in(
                module,
                claim,
                &other_key,
                &context.names,
                others,
                &mut Vec::new(),
            )? || self.listed_in(
                module,
                *other,
                &wanted,
                &other_context.names,
                others,
                &mut Vec::new(),
            )? {
                self.charge(members.len() as u64)?;
                for member in members {
                    let ImplMember::Named { name: n, .. } = member else {
                        continue;
                    };
                    if n.segments.last().is_none_or(|n| n != name) {
                        continue;
                    }
                    // Each block visits the related claims. Report a repeat
                    // only on the visit to the block containing that repeat.
                    if count > 0 && *other == claim {
                        self.member_error(
                            errors,
                            n.span,
                            name,
                            " supplied twice",
                        )?;
                    }
                    count += 1;
                }
            }
        }
        Ok(count)
    }
    fn target_shape(
        &mut self,
        module: &Module,
        target: TypeId,
        others: &[(&str, &Module)],
    ) -> Result<Option<bool>, E> {
        self.charge(1)?;
        if matches!(module.types[target.0].kind, TypeKind::Array { .. }) {
            return Ok(Some(false));
        }
        let TypeKind::Named { name, .. } = &module.types[target.0].kind else {
            return Ok(None);
        };
        self.charge(1)?;
        self.charge(others.len() as u64)?;
        for (prefix, m) in core::iter::once((None, module))
            .chain(others.iter().map(|(n, m)| (Some(*n), *m)))
        {
            if let Some(prefix) = prefix {
                if name.segments.len() != 1
                    && prefix
                        != self.join(
                            &name.segments[..name.segments.len() - 1],
                            ".",
                        )?
                {
                    continue;
                }
            }
            for entry in &m.entries {
                self.charge(1)?;
                if let Entry::Item(crate::ast::Item {
                    kind:
                        ItemKind::Type {
                            name: n, members, ..
                        },
                    ..
                }) = entry
                {
                    if n.segments.last() == name.segments.last() {
                        return Ok(Some(members.is_some()));
                    }
                }
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "claims_tests.rs"]
mod tests;
