//! Documentation queries discard both solver state and cache effects.

use super::{Infer, LexicalFacts};
use crate::{
    ast::Member,
    decl::Declarations,
    limits::meanings::meaning,
    resolve::{Origin, Target},
    token::Span,
    typed::files::FileCache,
    typed::{
        DocumentationIssue, DocumentationLink, DocumentationMember, Selected,
    },
    types::Type,
};
use alloc::vec::Vec;

impl Infer<'_> {
    pub(super) fn documentation(&self) -> Vec<DocumentationLink> {
        self.resolved
            .documentation_links
            .iter()
            .filter_map(|link| {
                let Target::Members { members, .. } = link.target.as_ref()?
                else {
                    return None;
                };
                let cache = self.file_cache.documentation_fork();
                let mut query = Infer::new(
                    self.module,
                    self.resolved,
                    self.declarations,
                    self.files,
                    self.frame,
                    &self.visiting,
                    &cache,
                );
                LexicalFacts::capture(&self.state).install(&mut query.state);
                query.state.subst = self.state.subst.clone();
                query.state.status.clone_from(&self.state.status);
                query.items.clone_from(&self.items);
                query.groups.clone_from(&self.groups);
                query.self_type.clone_from(&self.self_type);
                query.declared_home.clone_from(&self.declared_home);
                query
                    .checked_file_scope
                    .clone_from(&self.checked_file_scope);
                query.state.accesses.clear();
                query.target(link.target.as_ref().unwrap(), link.name_span);
                query.dots();
                let key = (link.name_span.start, link.name_span.end);
                let steps = query.state.accesses.get(&key);
                let mut end = link.name_span.end;
                let mut spans = Vec::new();
                for member in members.iter().rev() {
                    let start = end - member.len();
                    spans.push(Span { start, end });
                    end = start.saturating_sub(1);
                }
                spans.reverse();
                let mut issues: Vec<_> = query
                    .state
                    .errors
                    .iter()
                    .cloned()
                    .map(DocumentationIssue::Inference)
                    .collect();
                let members = spans
                    .into_iter()
                    .enumerate()
                    .map(|(index, span)| {
                        let destination = steps
                            .and_then(|steps| steps.get(index))
                            .and_then(|step| {
                                query.documentation_destination(
                                    &step.selected.applied(&query.state.subst),
                                )
                            });
                        if destination.is_none() {
                            issues.push(DocumentationIssue::NoWrittenProvider(
                                span,
                            ));
                        }
                        DocumentationMember { span, destination }
                    })
                    .collect();
                Some(DocumentationLink {
                    span: link.span,
                    members,
                    issues,
                })
            })
            .collect()
    }

    fn documentation_destination(
        &self,
        selected: &Selected,
    ) -> Option<(Origin, Span)> {
        match selected {
            Selected::Field { head, index } => {
                let Type::Named { name, .. } = meaning(head) else {
                    return None;
                };
                let (_, members) =
                    self.type_item(self.owner(&name.origin)?, &name.name)?;
                let field = members?
                    .iter()
                    .filter_map(|member| match member {
                        Member::Field(field) => Some(field),
                        Member::Constructor { .. } => None,
                    })
                    .nth(*index)?;
                Some((name.origin.clone(), field.name.span))
            }
            Selected::Value { origin, site }
            | Selected::Declared { origin, site } => Some((
                if *origin == Origin::This {
                    self.declared_home.as_ref().unwrap_or(origin).clone()
                } else {
                    origin.clone()
                },
                *site,
            )),
            _ => None,
        }
    }
}

/// Check value-member documentation in an admitted namespace's actual home.
/// This performs no evaluation and owns a disposable inference/cache context.
#[must_use]
pub fn infer_declared_documentation(
    declarations: &Declarations,
    home: &Origin,
) -> Vec<DocumentationLink> {
    let namespace = match home {
        Origin::Prelude => Some(&declarations.prelude),
        Origin::Commands => declarations.commands.as_ref(),
        Origin::Host(name) => declarations.get_module(name),
        _ => None,
    };
    let Some(namespace) = namespace else {
        return Vec::new();
    };
    let module = &namespace.module;
    let (resolved, _) =
        crate::resolve::resolve_declared_source(module, declarations, home);
    let cache = FileCache::new();
    let mut infer =
        Infer::new(module, &resolved, declarations, &[], None, &[], &cache);
    infer.declared_home = Some(home.clone());
    infer.declare();
    infer.declare_source_bindings();
    infer.documentation()
}
