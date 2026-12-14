//! The owner of a claim block and the keys that compare types in its
//! binder context.
use super::Work;
use crate::{
    ast::{Entry, ItemKind, Module, Name, TypeId, TypeKind, TypeParameter},
    token::Magnitude,
};
use alloc::{string::String, vec::Vec};

impl<E, F: FnMut(u64) -> Result<(), E>> Work<'_, F> {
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
    pub(super) fn key(
        &mut self,
        module: &Module,
        id: TypeId,
    ) -> Result<String, E> {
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
    pub(super) fn owner(
        &mut self,
        module: &Module,
        id: TypeId,
    ) -> Result<Owner, E> {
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
    pub(super) fn contextual_key(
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
    pub(super) fn declaration_names(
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
    pub(super) fn declared_owner(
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
}

// Compare owners in the same implicit binder scope used by walk_impl.
pub(super) struct Owner {
    pub(super) path: String,
    pub(super) identity: String,
    pub(super) names: Vec<(String, String)>,
    actual: Vec<String>,
    pub(super) blanket: bool,
}
