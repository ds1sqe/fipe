//! Documentation blocks and their resolved links.

use fipe_ast::documentation;
use fipe_semantic::{infer, typed};

use super::{
    export_site, infer_partial, member_spans, resolve, token, Analysis, Host,
    Module, Origin, Resolved, Source, Target,
};
use crate::hover::Documentation;

impl Analysis {
    pub(crate) fn documentation_at(
        &self,
        host: &Host,
        source: &Source,
        start: usize,
    ) -> Option<Documentation> {
        let (module, _) = self.source(host, source)?;
        let blocks: Vec<_> = module
            .logical_documentation_blocks()
            .into_iter()
            .filter(|block| {
                block
                    .name
                    .is_some_and(|name| (name.start..name.end).contains(&start))
                    || block
                        .parameter
                        .as_ref()
                        .and_then(|parameter| parameter.pattern)
                        .and_then(|pattern| module.pattern(pattern))
                        .is_some_and(|pattern| {
                            (pattern.span.start..pattern.span.end)
                                .contains(&start)
                        })
            })
            .collect();
        if blocks.is_empty() {
            return None;
        }
        let mut result = Documentation {
            source: source.clone(),
            text: String::new(),
            links: Vec::new(),
            parameters: Vec::new(),
        };
        for block in blocks {
            let mut body = self.documentation(host, source, &block.text)?;
            if let Some(parameter) = block.parameter {
                if let Some(name) = parameter.name.or(parameter.label) {
                    body = body.labeled(&name);
                    result.parameters.push((
                        parameter.slot,
                        name,
                        body.clone(),
                    ));
                }
            }
            result.append(&body);
        }
        Some(result)
    }

    fn documentation_resolved<'a>(
        &'a self,
        host: &Host,
        source: &Source,
        module: &Module,
    ) -> std::borrow::Cow<'a, Resolved> {
        use std::borrow::Cow;
        match source {
            Source::This => Cow::Borrowed(&self.resolved),
            Source::File(index) => Cow::Owned(self.file_resolved(host, *index)),
            Source::Host(name) => Cow::Owned(
                resolve::resolve_declared_source(
                    module,
                    &host.declarations,
                    &if name == "commands" {
                        Origin::Commands
                    } else {
                        Origin::Host(name.clone())
                    },
                )
                .0,
            ),
            Source::Prelude => Cow::Owned(
                resolve::resolve_declared_source(
                    module,
                    &host.declarations,
                    &Origin::Prelude,
                )
                .0,
            ),
        }
    }

    fn typed_documentation(
        &self,
        host: &Host,
        source: &Source,
        module: &Module,
        resolved: &Resolved,
    ) -> Vec<typed::DocumentationLink> {
        match source {
            Source::This => self.typed.documentation.clone(),
            Source::File(_) => {
                infer_partial(module, resolved, &host.declarations, &self.pairs)
                    .0
                    .documentation
            }
            Source::Host(name) => infer::infer_declared_documentation(
                &host.declarations,
                &if name == "commands" {
                    Origin::Commands
                } else {
                    Origin::Host(name.clone())
                },
            ),
            Source::Prelude => infer::infer_declared_documentation(
                &host.declarations,
                &Origin::Prelude,
            ),
        }
    }

    pub(super) fn documentation(
        &self,
        host: &Host,
        source: &Source,
        text: &documentation::Text,
    ) -> Option<Documentation> {
        let (module, _) = self.source(host, source)?;
        let resolved = self.documentation_resolved(host, source, module);
        let typed_links =
            self.typed_documentation(host, source, module, &resolved);
        let mut links: Vec<_> = resolved
            .documentation_links
            .iter()
            .filter_map(|link| {
                let span = token::Span {
                    start: text.text_offset(link.span.start)?,
                    end: text.text_offset(link.span.end)?,
                };
                if !link.errors.is_empty() {
                    return None;
                }
                let target = link.target.as_ref()?;
                let place = match target {
                    Target::Local { site } => {
                        Some((source.clone(), (site.start, site.end)))
                    }
                    Target::TypeMember { ty, member }
                        if matches!(
                            ty.as_ref(),
                            Target::Type {
                                origin: Origin::This,
                                ..
                            }
                        ) =>
                    {
                        let Target::Type { name, .. } = ty.as_ref() else {
                            return None;
                        };
                        let (_, source_text) = self.source(host, source)?;
                        member_spans(module, source_text, name, member)
                            .into_iter()
                            .next()
                            .map(|span| (source.clone(), span))
                    }
                    Target::Value {
                        origin: Origin::This,
                        ..
                    }
                    | Target::Type {
                        origin: Origin::This,
                        ..
                    }
                    | Target::Constructor {
                        origin: Origin::This,
                        ..
                    } => resolved
                        .site(target)
                        .or_else(|| export_site(&resolved, target))
                        .map(|span| (source.clone(), (span.start, span.end))),
                    Target::Module(Origin::This) => {
                        Some((source.clone(), (0, 0)))
                    }
                    Target::Members { .. } => typed_links
                        .iter()
                        .find(|checked| {
                            checked.span == link.span
                                && checked.issues.is_empty()
                        })
                        .and_then(|checked| checked.members.last())
                        .and_then(|member| member.destination.as_ref())
                        .and_then(|destination| {
                            self.documentation_destination(source, destination)
                        }),
                    _ => self.definition(host, target).into_iter().next(),
                }?;
                Some((span, place))
            })
            .collect();
        links.sort_by_key(|(span, _)| span.start);
        Some(Documentation {
            source: source.clone(),
            text: text.text.clone(),
            links,
            parameters: Vec::new(),
        })
    }
}
