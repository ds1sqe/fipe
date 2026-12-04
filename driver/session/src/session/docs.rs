use super::{Report, Session};
use crate::documentation::LogicalBlock;
use alloc::vec::Vec;

use crate::{
    ast::{
        Entry, ExprId, ExprKind, ImplMember, ItemKind, Member, Module,
        PatternKind, TypeKind,
    },
    resolve::{Origin, Target},
    token::Span,
};

struct DocOwner<'a> {
    module: &'a Module,
    span: Option<Span>,
    raw: Option<&'a str>,
}

impl Session {
    /// Documentation on a binding or resolved name in this session's report.
    /// Reads only the owner's syntax; documentation has no typing effect.
    #[must_use]
    pub fn documentation<'a>(
        &'a self,
        report: &'a Report,
        id: ExprId,
    ) -> Option<&'a str> {
        self.documentation_owner(report, id)?.raw
    }

    /// Logical documentation on a binding or resolved name, including header bodies.
    /// Raw borrowed documentation remains available through `documentation`.
    #[must_use]
    pub fn documentation_view<'a>(
        &'a self,
        report: &'a Report,
        id: ExprId,
    ) -> Vec<LogicalBlock<'a>> {
        self.documentation_owner(report, id)
            .map_or_else(Vec::new, |owner| {
                owner
                    .module
                    .logical_documentation_blocks()
                    .into_iter()
                    .filter(|block| block.owner == owner.span)
                    .collect()
            })
    }

    fn documentation_owner<'a>(
        &'a self,
        report: &'a Report,
        id: ExprId,
    ) -> Option<DocOwner<'a>> {
        let module = report.module.as_ref()?;
        let expression = module.expr(id)?;
        if let ExprKind::Bind { doc, .. } = &expression.kind {
            return Some(DocOwner {
                module,
                span: Some(expression.span),
                raw: doc.as_deref(),
            });
        }
        let target = report.resolved.as_ref()?.expr(id)?;
        self.target_owner(module, target)
    }

    fn doc_module<'a>(
        &'a self,
        current: &'a Module,
        origin: &Origin,
    ) -> Option<&'a Module> {
        match origin {
            Origin::This => Some(current),
            Origin::Prelude => Some(&self.declarations.prelude.module),
            Origin::Commands => {
                self.declarations.commands.as_ref().map(|ns| &ns.module)
            }
            Origin::Host(name) => {
                self.declarations.get_module(name).map(|ns| &ns.module)
            }
            Origin::File(name) => self
                .files
                .iter()
                .find(|(stem, _)| stem == name)
                .map(|(_, module)| module),
            Origin::Line(_) => self.frame.accepted.module(origin),
        }
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn target_owner<'a>(
        &'a self,
        current: &'a Module,
        target: &Target,
    ) -> Option<DocOwner<'a>> {
        match target {
            Target::Local { site } => {
                local_owner(current, *site).or_else(|| {
                    self.frame
                        .accepted
                        .modules()
                        .iter()
                        .find_map(|module| local_owner(module, *site))
                })
            }
            Target::Module(origin) => {
                let module = self.doc_module(current, origin)?;
                Some(DocOwner {
                    module,
                    span: None,
                    raw: module.doc.as_deref(),
                })
            }
            Target::Value { origin, name } | Target::Type { origin, name } => {
                named_owner(self.doc_module(current, origin)?, name)
            }
            Target::Constructor { origin, ty, name } => {
                let module = self.doc_module(current, origin)?;
                for entry in &module.entries {
                    if let Entry::Item(item) = entry {
                        if let ItemKind::Type {
                            name: owner,
                            members: Some(members),
                            ..
                        } = &item.kind
                        {
                            if owner.segments.last()? != ty {
                                continue;
                            }
                            if name == ty {
                                return Some(DocOwner {
                                    module,
                                    span: Some(item.span),
                                    raw: item.doc.as_deref(),
                                });
                            }
                            for member in members {
                                if let Member::Constructor {
                                    name: owner,
                                    doc,
                                    span,
                                    ..
                                } = member
                                {
                                    if owner.segments.last()? == name {
                                        return Some(DocOwner {
                                            module,
                                            span: Some(*span),
                                            raw: doc.as_deref(),
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                None
            }
            Target::TypeMember { ty, member } => {
                let Target::Type { origin, name } = ty.as_ref() else {
                    return None;
                };
                let module = self.doc_module(current, origin)?;
                if let Origin::Line(index) = origin {
                    let owner = (*index, name.clone());
                    if let Some(lines) = self.frame.accepted.impls.get(&owner) {
                        return lines.iter().rev().find_map(|index| {
                            member_owner(
                                &self.frame.accepted.modules()[*index],
                                name,
                                member,
                            )
                        });
                    }
                }
                member_owner(module, name, member)
            }
            _ => None,
        }
    }
}

fn local_owner(module: &Module, site: Span) -> Option<DocOwner<'_>> {
    module.expressions.iter().find_map(|expr| {
        let ExprKind::Bind { doc, pattern, .. } = &expr.kind else {
            return None;
        };
        let span = module.pattern(*pattern)?.span;
        (span.start <= site.start && site.end <= span.end).then_some(DocOwner {
            module,
            span: Some(expr.span),
            raw: doc.as_deref(),
        })
    })
}

fn named_owner<'a>(module: &'a Module, name: &str) -> Option<DocOwner<'a>> {
    module.entries.iter().rev().find_map(|entry| {
        let (owner, doc, span) = match entry {
            Entry::Item(item) => {
                let (ItemKind::Type { name: owner, .. }
                | ItemKind::Declare { name: owner, .. }) = &item.kind
                else {
                    return None;
                };
                (owner, &item.doc, item.span)
            }
            Entry::Line(id) => {
                let ExprKind::Bind { doc, pattern, .. } =
                    &module.expr(*id)?.kind
                else {
                    return None;
                };
                let PatternKind::Name(owner) = &module.pattern(*pattern)?.kind
                else {
                    return None;
                };
                (owner, doc, module.expr(*id)?.span)
            }
        };
        owner
            .segments
            .last()
            .is_some_and(|part| part == name)
            .then_some(DocOwner {
                module,
                span: Some(span),
                raw: doc.as_deref(),
            })
    })
}

fn member_owner<'a>(
    module: &'a Module,
    name: &str,
    member: &str,
) -> Option<DocOwner<'a>> {
    for entry in &module.entries {
        let Entry::Item(item) = entry else { continue };
        let ItemKind::Impl {
            target, members, ..
        } = &item.kind
        else {
            continue;
        };
        let TypeKind::Named { name: owner, .. } = &module.ty(*target)?.kind
        else {
            continue;
        };
        if owner.segments.last().is_none_or(|part| part != name) {
            continue;
        }
        for entry in members {
            if let ImplMember::Named {
                name, doc, span, ..
            } = entry
            {
                if name.segments.last().is_some_and(|part| part == member) {
                    return Some(DocOwner {
                        module,
                        span: Some(*span),
                        raw: doc.as_deref(),
                    });
                }
            }
        }
    }
    None
}
