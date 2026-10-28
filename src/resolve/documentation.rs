use super::{
    DocumentationLink, Error, Membership, Name, Origin, Position, Reason,
    Resolver, Space, Target,
};
use crate::{
    ast::{Entry, ItemKind},
    documentation::{self, Text},
    token::Span,
};
use alloc::{boxed::Box, string::String};

impl super::Resolved {
    /// Exact source spellings in documentation that refer to `target`.
    #[must_use]
    pub fn documentation_uses(&self, target: &Target) -> alloc::vec::Vec<Span> {
        let mut found = alloc::collections::BTreeSet::new();
        for reference in &self.references {
            if reference.target == *target
                && self.documentation_links.iter().any(|link| {
                    link.name_span.start <= reference.span.start
                        && reference.span.end <= link.name_span.end
                })
            {
                found.insert(reference.span);
            }
        }
        for link in &self.documentation_links {
            if link.target.as_ref() != Some(target)
                || found.iter().any(|span| {
                    link.name_span.start <= span.start
                        && span.end <= link.name_span.end
                })
            {
                continue;
            }
            let length = match target {
                Target::TypeMember { member, .. } => member.len(),
                Target::Members { members, .. } => {
                    members.last().map_or(0, String::len)
                }
                _ => 0,
            };
            let start = if length == 0 {
                link.name_span.start
            } else {
                link.name_span
                    .end
                    .saturating_sub(length)
                    .max(link.name_span.start)
            };
            found.insert(Span {
                start,
                end: link.name_span.end,
            });
        }
        found.into_iter().collect()
    }
}

impl Resolver<'_> {
    pub(super) fn documentation(&mut self, text: Option<&Text>) {
        let Some(text) = text else { return };
        for (_, part) in documentation::definition_parts(text) {
            self.documentation_body(&part);
        }
    }

    pub(super) fn documentation_body(&mut self, text: &Text) {
        if !text.contains("[`") {
            return;
        }
        let Some(first) = text.lines.first() else {
            return;
        };
        if !self.documented.insert(first.source.start) {
            return;
        }
        for link in documentation::parse_body(text).links {
            let Some(span) = text.source_span(link.span) else {
                continue;
            };
            let Some(name_span) = text.source_span(Span {
                start: link.span.start + 2,
                end: link.span.end - 2,
            }) else {
                continue;
            };
            let name = Name {
                segments: link.target.split('.').map(String::from).collect(),
                span: name_span,
            };
            let errors = core::mem::take(&mut self.errors);
            let sites = core::mem::take(&mut self.error_sites);
            let (target, space) = self.documentation_target(&name);
            let link_errors = core::mem::replace(&mut self.errors, errors);
            self.error_sites = sites;
            if target.is_some() {
                if matches!(target, Some(Target::TypeMember { .. }))
                    && name.segments.len() > 1
                {
                    let mut prefix = name.clone();
                    let member = prefix.segments.pop().unwrap();
                    prefix.span.end -= member.len() + 1;
                    self.reference_name(&prefix, Space::Type);
                } else {
                    self.reference_name(&name, space);
                }
            }
            self.resolved.documentation_links.push(DocumentationLink {
                span,
                name_span,
                target,
                errors: link_errors,
            });
        }
    }

    pub(super) fn documentation_declarations(&mut self) {
        for block in self.module.logical_documentation_blocks() {
            let item = block.owner.and_then(|owner| {
                self.module.entries.iter().find_map(|entry| {
                    let Entry::Item(item) = entry else {
                        return None;
                    };
                    (item.span.start <= owner.start
                        && owner.end <= item.span.end)
                        .then_some(item)
                })
            });
            self.self_type = item.and_then(|item| match &item.kind {
                ItemKind::Type { name, .. } => Some(super::last(name)),
                ItemKind::Impl { target, .. } => {
                    super::named(self.module, *target)
                }
                ItemKind::Use { .. } | ItemKind::Declare { .. } => None,
            });
            self.parameters = item
                .and_then(|item| match &item.kind {
                    ItemKind::Type { parameters, .. } => Some(
                        parameters
                            .iter()
                            .map(|parameter| super::last(&parameter.name))
                            .collect(),
                    ),
                    _ => None,
                })
                .unwrap_or_default();
            self.documentation_body(&block.text);
        }
        self.self_type = None;
        self.parameters.clear();
        self.resolved
            .documentation_links
            .sort_by_key(|link| link.span.start);
    }

    fn documentation_target(&mut self, name: &Name) -> (Option<Target>, Space) {
        if let Some(target) = self.documentation_field(name) {
            return match target {
                Ok(target) => (Some(target), Space::Value),
                Err(error) => {
                    self.error(error.span, error.reason);
                    (None, Space::Value)
                }
            };
        }
        self.errors.clear();
        self.error_sites.clear();
        if name.is_uppercase() {
            if let Some(target) = self.type_name_target(name) {
                return (Some(self.documentation_self(target)), Space::Type);
            }
            self.errors.clear();
            self.error_sites.clear();
        }
        let target = self
            .value_name_target(name, Position::Other)
            .map(|target| self.documentation_self(target));
        if let Some(reason) = target
            .as_ref()
            .and_then(|target| self.documentation_member_error(target))
        {
            self.error(name.span, reason);
            return (None, Space::Value);
        }
        (target, Space::Value)
    }

    fn documentation_member_error(&self, target: &Target) -> Option<Reason> {
        match target {
            Target::Members { head, .. } => {
                self.documentation_member_error(head)
            }
            Target::TypeMember { ty, member } => {
                match self.has_member(ty, member) {
                    Some(Membership::Absent) => Some(Reason::UnknownMember),
                    Some(Membership::Private) => Some(Reason::PrivateMember {
                        member: member.clone(),
                    }),
                    Some(Membership::Visible) | None => None,
                }
            }
            _ => None,
        }
    }

    /// A type-qualified field is documentation syntax, not a static field read.
    fn documentation_field(
        &mut self,
        name: &Name,
    ) -> Option<Result<Target, Error>> {
        let (member, prefix) = name.segments.split_last()?;
        if prefix.is_empty() || member.starts_with(char::is_uppercase) {
            return None;
        }
        let prefix = Name {
            segments: prefix.to_vec(),
            span: Span {
                start: name.span.start,
                end: name.span.end - member.len() - 1,
            },
        };
        let ty = self.type_name_target(&prefix)?;
        let ty = self.documentation_self(ty);
        let shape = self.shape(&ty)?;
        let (_, public) =
            shape.fields.iter().find(|(field, _)| field == member)?;
        if shape.foreign && !public {
            return Some(Err(Error {
                span: name.span,
                reason: Reason::PrivateField {
                    field: member.clone(),
                },
            }));
        }
        Some(Ok(Target::TypeMember {
            ty: Box::new(ty),
            member: member.clone(),
        }))
    }

    fn documentation_self(&self, target: Target) -> Target {
        match target {
            Target::SelfType => {
                self.self_type.as_ref().map_or(Target::SelfType, |name| {
                    self.lookup_type(name).unwrap_or_else(|| Target::Type {
                        origin: Origin::This,
                        name: name.clone(),
                    })
                })
            }
            Target::TypeMember { ty, member } => Target::TypeMember {
                ty: Box::new(self.documentation_self(*ty)),
                member,
            },
            Target::Members { head, members } => Target::Members {
                head: Box::new(self.documentation_self(*head)),
                members,
            },
            other => other,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decl::Declarations, resolve::resolve_declared_source};

    #[test]
    fn declared_documentation_keeps_its_namespace_and_own_field_scope() {
        let source = "## Module [`apply`].\n\n## [`Self`] [`Self.hidden`]\npub type Box { hidden: I64 }\n## [`Box`] [`apply`] [`missing`]\npub apply: I64 -> I64\nimpl Box {\n## [`Self.hidden`] [`apply`]\npub get: (self: Self) -> I64,\n}";
        let mut declarations = Declarations::new();
        declarations.module("api", source).unwrap();
        let module = &declarations.get_module("api").unwrap().module;
        let (resolved, groups) = resolve_declared_source(
            module,
            &declarations,
            &Origin::Host("api".into()),
        );
        assert!(
            groups.iter().all(|(_, errors)| errors.is_empty()),
            "{groups:?}"
        );
        assert_eq!(resolved.documentation_links.len(), 8);
        let unresolved: alloc::vec::Vec<_> = resolved
            .documentation_links
            .iter()
            .filter(|link| link.target.is_none())
            .collect();
        assert_eq!(unresolved.len(), 1);
        assert_eq!(
            &source[unresolved[0].name_span.start..unresolved[0].name_span.end],
            "missing"
        );
        for link in &resolved.documentation_links {
            if &source[link.name_span.start..link.name_span.end] == "Self" {
                assert_eq!(
                    link.target,
                    Some(Target::Type {
                        origin: Origin::Host("api".into()),
                        name: "Box".into()
                    })
                );
            }
        }
    }
}
