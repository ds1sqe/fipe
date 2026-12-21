use super::{signature, Error, Kind, Reason};
use crate::{
    ast::{Entry, ImplMember, ItemKind, Module, TypeId},
    token::Span,
};
use alloc::{string::String, vec::Vec};

pub fn check(module: &Module, errors: &mut Vec<Error>) {
    for entry in &module.entries {
        if let Entry::Line(id) = entry {
            if let Some(expression) = module.expr(*id) {
                if let crate::ast::ExprKind::Bind {
                    doc,
                    annotation: Some(ty),
                    pattern,
                    ..
                } = &expression.kind
                {
                    spots(
                        module,
                        doc.as_deref(),
                        *ty,
                        module
                            .pattern(*pattern)
                            .map_or(expression.span, |pattern| pattern.span),
                        errors,
                    );
                }
            }
        }
        let Entry::Item(item) = entry else { continue };
        match &item.kind {
            ItemKind::Declare { name, ty } => {
                spots(module, item.doc.as_deref(), *ty, name.span, errors);
            }
            ItemKind::Impl { members, .. } => {
                for member in members {
                    if let ImplMember::Named {
                        doc,
                        name,
                        annotation: Some(ty),
                        ..
                    } = member
                    {
                        spots(module, doc.as_deref(), *ty, name.span, errors);
                    }
                }
            }
            ItemKind::Type { .. } | ItemKind::Use { .. } => {}
        }
    }
    let headers: alloc::collections::BTreeSet<_> = module
        .logical_documentation_blocks()
        .into_iter()
        .filter(|block| {
            block.parameter.as_ref().is_some_and(|parameter| {
                parameter.style != crate::documentation::ParameterStyle::Entries
            })
        })
        .filter_map(|block| {
            block.text.lines.first().map(|line| line.source.start)
        })
        .collect();
    for issue in module.documentation_issues() {
        if !headers.contains(&issue.span.start) {
            continue;
        }
        #[deny(clippy::wildcard_enum_match_arm)]
        let name = match issue.reason {
            crate::documentation::IssueReason::UnknownParameter(name)
            | crate::documentation::IssueReason::AmbiguousParameter(name) => {
                name
            }
            crate::documentation::IssueReason::MissingParameter(depth) => {
                alloc::format!("guide depth {depth}")
            }
            crate::documentation::IssueReason::DuplicateParameter
            | crate::documentation::IssueReason::DecreasingDepth => continue,
        };
        errors.push(Error {
            span: issue.span,
            reason: Reason::UnknownDocSpot { name },
        });
    }
}

fn spots(
    module: &Module,
    doc: Option<&str>,
    ty: TypeId,
    span: Span,
    errors: &mut Vec<Error>,
) {
    let Some(doc) = doc else { return };
    let kind = signature(module, ty);
    for entry in crate::documentation::parse(doc).entries {
        let crate::documentation::Kind::Parameter(name) = entry.kind else {
            continue;
        };
        let exists = matches!(&kind, Kind::Function { spots, .. }
            if spots.iter().any(|spot| spot.name.as_deref() == Some(name)));
        if !exists {
            errors.push(Error {
                span,
                reason: Reason::UnknownDocSpot {
                    name: String::from(name),
                },
            });
        }
    }
}
