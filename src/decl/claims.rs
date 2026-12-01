//! Declaration blocks must supply exactly the named limit's members.
use super::{Error, Reason};
use crate::{
    ast::{
        Entry, ImplMember, ItemKind, Limit, Module, Name, TypeId, TypeKind,
        TypeParameter,
    },
    token::{Magnitude, Span},
};
use alloc::{string::String, vec::Vec};
use core::convert::Infallible;

pub(super) fn check(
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
    fn binder(&mut self, position: usize) -> Result<String, E> {
        self.charge(u64::from(usize::BITS) + 1)?;
        Ok(alloc::format!("?{position}"))
    }
    fn number(&mut self, number: &Magnitude) -> Result<String, E> {
        let bits = number.bit_length() as u64;
        // Decimal conversion copies limbs and performs repeated division.
        if let Some(cost) = bits.checked_add(1).and_then(|n| n.checked_mul(n)) {
            self.charge(cost)?;
        } else {
            // Overflow exceeds any inclusive u64 meter; no-op callers stay unchanged.
            self.charge(u64::MAX)?;
            self.charge(1)?;
        }
        Ok(alloc::format!("{number}"))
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
    #[allow(
        clippy::too_many_lines,
        reason = "one ordered pass over a module's claim entries"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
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
            let ItemKind::Impl {
                target,
                claim: Some(claim),
                members,
            } = &item.kind
            else {
                continue;
            };
            let Some(shaped) = self.target_shape(module, *target, others)?
            else {
                self.error(
                    errors,
                    module.types[target.0].span,
                    "unknown impl target",
                )?;
                continue;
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
                continue;
            }
            let context = self.owner(module, *target)?;
            let key = (
                self.text(&context.identity)?,
                self.contextual_key(module, *claim, &context.names)?,
            );
            self.check_listed(
                module, others, &context, &key.1, item.span, errors,
            )?;
            self.charge(blocks.len() as u64)?;
            if blocks.contains(&key) {
                self.error(errors, item.span, "second block for this claim")?;
            }
            self.charge(1)?;
            blocks.push((self.text(&key.0)?, self.text(&key.1)?));
            let mut supplied = Vec::new();
            self.charge(members.len() as u64)?;
            for member in members {
                let ImplMember::Named { name, .. } = member else {
                    self.error(
                        errors,
                        item.span,
                        "a claim does not ask for a constructor",
                    )?;
                    continue;
                };
                let name = self.text(name.segments.last().unwrap())?;
                self.charge(required.len() as u64)?;
                if !required.contains(&name) {
                    self.error(
                        errors,
                        item.span,
                        "member not asked by the claim",
                    )?;
                }
                self.charge(supplied.len() as u64)?;
                if supplied.contains(&name) {
                    self.error(errors, item.span, "member supplied twice")?;
                }
                self.charge(1)?;
                supplied.push(name);
            }
            self.charge(required.len() as u64)?;
            for name in &required {
                let count =
                    self.member_count(module, *target, *claim, name, others)?;
                if count > 1 {
                    self.error(errors, item.span, "member supplied twice")?;
                } else if count == 0
                    && !(shaped
                        && self.derived_member(module, *claim, name, others)?)
                {
                    let mut problem = self.text("missing claim member ")?;
                    self.append(&mut problem, name)?;
                    self.error(errors, item.span, &problem)?;
                }
            }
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
                if key.0 != self.owner(module, *target)?.identity {
                    continue;
                }
                self.charge(members.len() as u64)?;
                for member in members {
                    if let ImplMember::Named { name, .. } = member {
                        self.charge(required.len() as u64)?;
                        if required.contains(name.segments.last().unwrap()) {
                            self.error(
                                errors,
                                item.span,
                                "member occurs in a plain impl and a claim",
                            )?;
                            break;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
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
            if let ItemKind::Type {
                name,
                base,
                parameters,
                members: Some(_),
                ..
            } = &declaration.kind
            {
                if self.join(&name.segments, ".")? == context.path {
                    if let Some(names) =
                        self.declaration_names(parameters, context)?
                    {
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
                            self.error(
                                errors,
                                span,
                                "claim is not listed on the type",
                            )?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn member_count(
        &mut self,
        module: &Module,
        target: TypeId,
        claim: TypeId,
        name: &str,
        others: &[(&str, &Module)],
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
            if context.identity == other_context.identity {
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
                        if matches!(member, ImplMember::Named { name: n, .. } if n.segments.last().is_some_and(|n| n == name))
                        {
                            count += 1;
                        }
                    }
                }
            }
        }
        Ok(count)
    }
    fn derived_member(
        &mut self,
        module: &Module,
        claim: TypeId,
        name: &str,
        others: &[(&str, &Module)],
    ) -> Result<bool, E> {
        self.charge(1)?;
        let class = match name {
            "eq" => "Eq",
            "cmp" => "Ord",
            "show" => "Show",
            "default" => "Default",
            _ => return Ok(false),
        };
        self.listed(module, claim, class, others, &mut Vec::new())
    }
    fn key(&mut self, module: &Module, id: TypeId) -> Result<String, E> {
        self.charge(1)?;
        match &module.types[id.0].kind {
            TypeKind::Named { name, arguments } => {
                let mut text = self.join(&name.segments, ".")?;
                if !arguments.is_empty() {
                    self.append(&mut text, "<")?;
                    self.charge(arguments.len() as u64)?;
                    for (index, argument) in arguments.iter().enumerate() {
                        if index != 0 {
                            self.append(&mut text, ",")?;
                        }
                        let argument = self.key(module, *argument)?;
                        self.append(&mut text, &argument)?;
                    }
                    self.append(&mut text, ">")?;
                }
                Ok(text)
            }
            TypeKind::Array { element, length } => {
                let element = self.key(module, *element)?;
                let length = self.key(module, *length)?;
                let mut text = self.text("[")?;
                self.append(&mut text, &element)?;
                self.append(&mut text, ";")?;
                self.append(&mut text, &length)?;
                self.append(&mut text, "]")?;
                Ok(text)
            }
            TypeKind::Number(n) => self.number(n),
            _ => Ok(String::new()),
        }
    }
    fn asked(
        &mut self,
        module: &Module,
        id: TypeId,
        others: &[(&str, &Module)],
        visiting: &mut Vec<String>,
        names: &mut Vec<String>,
    ) -> Result<bool, E> {
        self.charge(1)?;
        if let TypeKind::Both(parts) = &module.types[id.0].kind {
            self.charge(parts.len() as u64)?;
            for part in parts {
                if !self.asked(module, *part, others, visiting, names)? {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        let TypeKind::Named { name, .. } = &module.types[id.0].kind else {
            return Ok(false);
        };
        let text = self.join(&name.segments, ".")?;
        self.charge(visiting.len() as u64)?;
        if visiting.contains(&text) {
            return Ok(false);
        }
        self.charge(1)?;
        visiting.push(text);
        let mut declaration = None;
        self.charge(1)?;
        self.charge(others.len() as u64)?;
        for (prefix, m) in
            core::iter::once(("", module)).chain(others.iter().copied())
        {
            if name.segments.len() != 1
                && prefix
                    != self
                        .join(&name.segments[..name.segments.len() - 1], ".")?
            {
                continue;
            }
            for entry in &m.entries {
                self.charge(1)?;
                if let Entry::Item(crate::ast::Item {
                    kind:
                        ItemKind::Type {
                            name: n,
                            base,
                            limits,
                            members: None,
                            ..
                        },
                    ..
                }) = entry
                {
                    if n.segments.last() == name.segments.last() {
                        declaration = Some((m, base, limits));
                        break;
                    }
                }
            }
            if declaration.is_some() {
                break;
            }
        }
        let result = if let Some((m, base, limits)) = declaration {
            let mut valid = match base {
                Some(base) => self.asked(m, *base, others, visiting, names)?,
                None => true,
            };
            self.charge(limits.len() as u64)?;
            for limit in limits {
                if let Limit::Member { name, .. } = limit {
                    let name = self.text(name.segments.last().unwrap())?;
                    self.charge(names.len() as u64)?;
                    if !names.contains(&name) {
                        self.charge(1)?;
                        names.push(name);
                    }
                } else {
                    valid = false;
                }
            }
            valid
        } else {
            false
        };
        visiting.pop();
        Ok(result)
    }
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn listed(
        &mut self,
        module: &Module,
        id: TypeId,
        wanted: &str,
        others: &[(&str, &Module)],
        visiting: &mut Vec<String>,
    ) -> Result<bool, E> {
        self.charge(1)?;
        let text = self.key(module, id)?;
        if text == wanted {
            return Ok(true);
        }
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => {
                self.charge(parts.len() as u64)?;
                for part in parts {
                    if self.listed(module, *part, wanted, others, visiting)? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            TypeKind::Named { name, .. } => {
                self.charge(visiting.len() as u64)?;
                if visiting.contains(&text) {
                    return Ok(false);
                }
                self.charge(1)?;
                visiting.push(text);
                let mut result = false;
                self.charge(1)?;
                self.charge(others.len() as u64)?;
                'modules: for m in core::iter::once(module)
                    .chain(others.iter().map(|(_, m)| *m))
                {
                    for entry in &m.entries {
                        self.charge(1)?;
                        if let Entry::Item(crate::ast::Item {
                            kind:
                                ItemKind::Type {
                                    name: n,
                                    base: Some(base),
                                    members: None,
                                    ..
                                },
                            ..
                        }) = entry
                        {
                            if n.segments.last() == name.segments.last()
                                && self.listed(
                                    m, *base, wanted, others, visiting,
                                )?
                            {
                                result = true;
                                break 'modules;
                            }
                        }
                    }
                }
                visiting.pop();
                Ok(result)
            }
            _ => Ok(false),
        }
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one ordered pass over a module's entries, charging work as it goes"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn check_missing(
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
                let mut names = Vec::new();
                if !self.asked(
                    module,
                    part,
                    others,
                    &mut Vec::new(),
                    &mut names,
                )? || names.is_empty()
                {
                    continue;
                }
                if self.derives(module, part, others, &mut Vec::new())? {
                    continue;
                }
                let wanted =
                    self.contextual_key(module, part, &declaration.names)?;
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
                                &wanted,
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
                if !present {
                    let mut all = true;
                    self.charge(names.len() as u64)?;
                    for name in &names {
                        if self.derived_member(module, part, name, others)? {
                            continue;
                        }
                        let mut found = false;
                        for entry in &module.entries {
                            self.charge(1)?;
                            if let Entry::Item(crate::ast::Item {
                                kind:
                                    ItemKind::Impl {
                                        target,
                                        claim: Some(claim),
                                        members,
                                    },
                                ..
                            }) = entry
                            {
                                let context = self.owner(module, *target)?;
                                if context.path == declaration.path
                                    && context.blanket
                                {
                                    let claim = self.contextual_key(
                                        module,
                                        *claim,
                                        &context.names,
                                    )?;
                                    if self.listed_in(
                                        module,
                                        part,
                                        &claim,
                                        &declaration.names,
                                        others,
                                        &mut Vec::new(),
                                    )? {
                                        self.charge(members.len() as u64)?;
                                        if members.iter().any(|m| matches!(m, ImplMember::Named { name: n, .. } if n.segments.last() == Some(name))) { found = true; break; }
                                    }
                                }
                            }
                        }
                        if !found {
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
            }
        }
        Ok(())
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
    fn direct_binder(
        &mut self,
        module: &Module,
        id: TypeId,
    ) -> Result<Option<String>, E> {
        self.charge(1)?;
        match &module.types[id.0].kind {
            TypeKind::Named { name, arguments }
                if arguments.is_empty()
                    && name.segments.len() == 1
                    && name.segments[0] != "Self" =>
            {
                Ok(Some(self.text(&name.segments[0])?))
            }
            _ => Ok(None),
        }
    }
    fn owner(&mut self, module: &Module, id: TypeId) -> Result<Owner, E> {
        self.charge(1)?;
        let TypeKind::Named { name, arguments } = &module.types[id.0].kind
        else {
            return Ok(Owner {
                path: String::new(),
                identity: self.key(module, id)?,
                names: Vec::new(),
                actual: Vec::new(),
                blanket: false,
            });
        };
        let mut parameters = None;
        for entry in &module.entries {
            self.charge(1)?;
            if let Entry::Item(crate::ast::Item {
                kind:
                    ItemKind::Type {
                        name: n,
                        parameters: p,
                        ..
                    },
                ..
            }) = entry
            {
                self.charge(n.segments.len() as u64)?;
                if n.segments == name.segments {
                    parameters = Some(p.as_slice());
                    break;
                }
            }
        }
        let mut names = Vec::new();
        self.charge(arguments.len() as u64)?;
        for argument in arguments {
            if let Some(name) = self.direct_binder(module, *argument)? {
                self.charge(names.len() as u64)?;
                if !names.iter().any(|(known, _)| known == &name) {
                    let value = self.binder(names.len())?;
                    self.charge(1)?;
                    names.push((name, value));
                }
            }
        }
        let implicit =
            arguments.is_empty() && parameters.is_some_and(|p| !p.is_empty());
        let mut actual = Vec::new();
        if implicit {
            let parameters = parameters.unwrap();
            self.charge(parameters.len() as u64)?;
            for (position, p) in parameters.iter().enumerate() {
                let value = self.binder(position)?;
                self.charge(1)?;
                names.push((
                    self.join(&p.name.segments, ".")?,
                    self.text(&value)?,
                ));
                self.charge(1)?;
                actual.push(value);
            }
        } else {
            self.charge(arguments.len() as u64)?;
            for argument in arguments {
                let value = self.contextual_key(module, *argument, &names)?;
                self.charge(1)?;
                actual.push(value);
            }
        }
        let path = self.join(&name.segments, ".")?;
        let identity = self.identity(&path, &actual)?;
        let mut blanket = false;
        if let Some(parameters) = parameters {
            blanket = implicit;
            if !blanket
                && arguments.len() == parameters.len()
                && names.len() == parameters.len()
            {
                blanket = true;
                self.charge(arguments.len() as u64)?;
                for argument in arguments {
                    if self.direct_binder(module, *argument)?.is_none() {
                        blanket = false;
                        break;
                    }
                }
            }
        }
        self.charge(1)?;
        names.push((self.text("Self")?, self.text(&identity)?));
        Ok(Owner {
            path,
            identity,
            names,
            actual,
            blanket,
        })
    }
    fn identity(&mut self, path: &str, actual: &[String]) -> Result<String, E> {
        let mut identity = self.text(path)?;
        if !actual.is_empty() {
            self.append(&mut identity, "<")?;
            let arguments = self.join(actual, ",")?;
            self.append(&mut identity, &arguments)?;
            self.append(&mut identity, ">")?;
        }
        Ok(identity)
    }
    fn contextual_key(
        &mut self,
        module: &Module,
        id: TypeId,
        names: &[(String, String)],
    ) -> Result<String, E> {
        self.charge(1)?;
        match &module.types[id.0].kind {
            TypeKind::Named { name, arguments } => {
                if arguments.is_empty() && name.segments.len() == 1 {
                    self.charge(names.len() as u64)?;
                    if let Some((_, value)) =
                        names.iter().find(|(n, _)| n == &name.segments[0])
                    {
                        return self.text(value);
                    }
                }
                let mut text = self.join(&name.segments, ".")?;
                if !arguments.is_empty() {
                    self.append(&mut text, "<")?;
                    self.charge(arguments.len() as u64)?;
                    for (index, argument) in arguments.iter().enumerate() {
                        if index != 0 {
                            self.append(&mut text, ",")?;
                        }
                        let argument =
                            self.contextual_key(module, *argument, names)?;
                        self.append(&mut text, &argument)?;
                    }
                    self.append(&mut text, ">")?;
                }
                Ok(text)
            }
            TypeKind::Array { element, length } => {
                let element = self.contextual_key(module, *element, names)?;
                let length = self.contextual_key(module, *length, names)?;
                let mut text = self.text("[")?;
                self.append(&mut text, &element)?;
                self.append(&mut text, ";")?;
                self.append(&mut text, &length)?;
                self.append(&mut text, "]")?;
                Ok(text)
            }
            TypeKind::Number(n) => self.number(n),
            TypeKind::Unit => self.text("()"),
            TypeKind::Tuple(parts)
            | TypeKind::Both(parts)
            | TypeKind::Either(parts)
            | TypeKind::Sum(parts) => {
                let separator = match &module.types[id.0].kind {
                    TypeKind::Tuple(_) => "*",
                    TypeKind::Both(_) => "&",
                    TypeKind::Either(_) => "|",
                    TypeKind::Sum(_) => "+",
                    _ => unreachable!(),
                };
                let mut text = self.text("(")?;
                self.charge(parts.len() as u64)?;
                for (index, part) in parts.iter().enumerate() {
                    if index != 0 {
                        self.append(&mut text, separator)?;
                    }
                    let part = self.contextual_key(module, *part, names)?;
                    self.append(&mut text, &part)?;
                }
                self.append(&mut text, ")")?;
                Ok(text)
            }
            TypeKind::Function { parameter, result } => {
                let parameter =
                    self.contextual_key(module, *parameter, names)?;
                let result = self.contextual_key(module, *result, names)?;
                let mut text = self.text("(")?;
                self.append(&mut text, &parameter)?;
                self.append(&mut text, "->")?;
                self.append(&mut text, &result)?;
                self.append(&mut text, ")")?;
                Ok(text)
            }
            TypeKind::Not(inner) => {
                let inner = self.contextual_key(module, *inner, names)?;
                let mut text = self.text("!(")?;
                self.append(&mut text, &inner)?;
                self.append(&mut text, ")")?;
                Ok(text)
            }
            // Obligations/defaults are retained elsewhere, as in inference's lower().
            TypeKind::Qualified { ty, .. } | TypeKind::Labeled { ty, .. } => {
                self.contextual_key(module, *ty, names)
            }
        }
    }
    fn declaration_names(
        &mut self,
        parameters: &[TypeParameter],
        owner: &Owner,
    ) -> Result<Option<Vec<(String, String)>>, E> {
        if parameters.len() != owner.actual.len() {
            return Ok(None);
        }
        let mut names = Vec::new();
        self.charge(parameters.len() as u64)?;
        for (p, value) in parameters.iter().zip(&owner.actual) {
            self.charge(1)?;
            names.push((self.join(&p.name.segments, ".")?, self.text(value)?));
        }
        self.charge(1)?;
        names.push((self.text("Self")?, self.text(&owner.identity)?));
        Ok(Some(names))
    }
    fn declared_owner(
        &mut self,
        name: &Name,
        parameters: &[TypeParameter],
    ) -> Result<Owner, E> {
        let path = self.join(&name.segments, ".")?;
        let mut actual = Vec::new();
        self.charge(parameters.len() as u64)?;
        for position in 0..parameters.len() {
            let value = self.binder(position)?;
            self.charge(1)?;
            actual.push(value);
        }
        let identity = self.identity(&path, &actual)?;
        let mut result = Owner {
            path,
            identity,
            names: Vec::new(),
            actual,
            blanket: true,
        };
        result.names = self.declaration_names(parameters, &result)?.unwrap();
        Ok(result)
    }
    // Class identity, not an expanding instantiated key, bounds invalid cycles.
    fn listed_in(
        &mut self,
        module: &Module,
        id: TypeId,
        wanted: &str,
        names: &[(String, String)],
        others: &[(&str, &Module)],
        visiting: &mut Vec<(*const Module, Span)>,
    ) -> Result<bool, E> {
        self.charge(1)?;
        if self.contextual_key(module, id, names)? == wanted {
            return Ok(true);
        }
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => {
                self.charge(parts.len() as u64)?;
                for part in parts {
                    if self.listed_in(
                        module, *part, wanted, names, others, visiting,
                    )? {
                        return Ok(true);
                    }
                }
                Ok(false)
            }
            TypeKind::Named { name, arguments } => {
                self.charge(1)?;
                self.charge(others.len() as u64)?;
                for m in core::iter::once(module)
                    .chain(others.iter().map(|(_, m)| *m))
                {
                    for entry in &m.entries {
                        self.charge(1)?;
                        let Entry::Item(item) = entry else { continue };
                        let ItemKind::Type {
                            name: n,
                            parameters,
                            base: Some(base),
                            members: None,
                            ..
                        } = &item.kind
                        else {
                            continue;
                        };
                        if n.segments.last() != name.segments.last() {
                            continue;
                        }
                        let identity = (core::ptr::from_ref(m), item.span);
                        self.charge(visiting.len() as u64)?;
                        if visiting.contains(&identity) {
                            continue;
                        }
                        // Do not capture an identically spelled owner formal in this class.
                        let mut inherited = Vec::new();
                        self.charge(
                            parameters.len().min(arguments.len()) as u64
                        )?;
                        for (p, id) in parameters.iter().zip(arguments) {
                            let key =
                                self.contextual_key(module, *id, names)?;
                            self.charge(1)?;
                            inherited
                                .push((self.join(&p.name.segments, ".")?, key));
                        }
                        self.charge(names.len() as u64)?;
                        if let Some((_, value)) =
                            names.iter().find(|(name, _)| name == "Self")
                        {
                            self.charge(1)?;
                            inherited
                                .push((self.text("Self")?, self.text(value)?));
                        }
                        self.charge(1)?;
                        visiting.push(identity);
                        let found = self.listed_in(
                            m, *base, wanted, &inherited, others, visiting,
                        )?;
                        visiting.pop();
                        if found {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            _ => Ok(false),
        }
    }
}

// Compare owners in the same implicit binder scope used by walk_impl.
struct Owner {
    path: String,
    identity: String,
    names: Vec<(String, String)>,
    actual: Vec<String>,
    blanket: bool,
}

#[cfg(test)]
mod tests {
    #[test]
    fn metered_claims_preserve_errors_and_the_inclusive_boundary() {
        let module =
            crate::parse::parse(crate::lex::lex("type V\nimpl V: Zero {}"))
                .unwrap();
        let prelude = crate::decl::Declarations::new();
        let others = [("prelude", &prelude.prelude.module)];
        let mut expected = alloc::vec::Vec::new();
        super::check(&module, &others, &mut expected);
        assert!(!expected.is_empty());
        let mut required = 0_u64;
        let mut actual = alloc::vec::Vec::new();
        super::check_with_work(&module, &others, &mut actual, &mut |amount| {
            required = required.checked_add(amount).unwrap();
            Ok::<_, ()>(())
        })
        .unwrap();
        assert_eq!(actual, expected);
        for maximum in [required, required - 1] {
            let mut spent = 0_u64;
            let mut actual = alloc::vec::Vec::new();
            let result = super::check_with_work(
                &module,
                &others,
                &mut actual,
                &mut |amount| {
                    spent = spent.checked_add(amount).ok_or(())?;
                    if spent > maximum {
                        Err(())
                    } else {
                        Ok(())
                    }
                },
            );
            if maximum == required {
                result.unwrap();
                assert_eq!(actual, expected);
            } else {
                assert_eq!(result, Err(()));
            }
        }
    }
}
