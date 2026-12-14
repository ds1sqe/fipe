//! Member names, listed limits and derivable members inherited
//! through a limit's bases.
use super::Work;
use crate::{
    ast::{Entry, ItemKind, Limit, Module, TypeId, TypeKind},
    token::Span,
};
use alloc::{string::String, vec::Vec};

impl<E, F: FnMut(u64) -> Result<(), E>> Work<'_, F> {
    pub(super) fn derived_member(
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
    pub(super) fn asked(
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
                        let Entry::Item(crate::ast::Item {
                            kind:
                                ItemKind::Type {
                                    name: n,
                                    base: Some(base),
                                    members: None,
                                    ..
                                },
                            ..
                        }) = entry
                        else {
                            continue;
                        };
                        if n.segments.last() == name.segments.last()
                            && self
                                .listed(m, *base, wanted, others, visiting)?
                        {
                            result = true;
                            break 'modules;
                        }
                    }
                }
                visiting.pop();
                Ok(result)
            }
            _ => Ok(false),
        }
    }
    // Class identity, not an expanding instantiated key, bounds invalid cycles.
    pub(super) fn listed_in(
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
