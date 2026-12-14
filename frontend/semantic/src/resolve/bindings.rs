//! Pattern traversal shared by lexical resolution and dependency discovery.
use super::last;
use crate::{
    ast::{Arm, Entry, ExprId, ExprKind, Module, Name, PatternId, PatternKind},
    token::Span,
};
use alloc::{string::String, vec::Vec};

pub(super) enum Site<'a> {
    Pattern(PatternId),
    Shorthand(&'a Name),
}

pub(super) fn walk<'a>(
    module: &'a Module,
    id: PatternId,
    visit: &mut impl FnMut(Site<'a>),
) {
    visit(Site::Pattern(id));
    match &module.patterns[id.0].kind {
        PatternKind::Group(inner)
        | PatternKind::Constructor { payload: inner, .. } => {
            walk(module, *inner, visit);
        }
        PatternKind::Tuple(items) | PatternKind::List(items) => {
            for item in items {
                walk(module, *item, visit);
            }
        }
        PatternKind::Outcome {
            payload: Some(inner),
            ..
        } => walk(module, *inner, visit),
        PatternKind::Record { fields, .. } => {
            for field in fields {
                if let Some(pattern) = field.pattern {
                    walk(module, pattern, visit);
                } else {
                    visit(Site::Shorthand(&field.name));
                }
            }
        }
        _ => {}
    }
}

fn binding_name<'a>(
    module: &'a Module,
    site: &Site<'a>,
) -> Option<(&'a Name, Option<ExprId>)> {
    match site {
        Site::Shorthand(name) => Some((*name, None)),
        Site::Pattern(id) => match &module.patterns[id.0].kind {
            PatternKind::Name(name) if !name.is_uppercase() => {
                Some((name, None))
            }
            PatternKind::Default { name, value, .. } => {
                Some((name, Some(*value)))
            }
            _ => None,
        },
    }
}

/// Bindings before a default in its actual lambda head, including destructuring.
pub fn declared_pattern_scope(
    module: &Module,
    value: ExprId,
) -> Option<Vec<(String, Span)>> {
    for expression in &module.expressions {
        let ExprKind::Arms(arms) = &expression.kind else {
            continue;
        };
        for arm in arms {
            if let Some(scope) = arm_default_scope(module, arm, value) {
                return Some(scope);
            }
        }
    }
    None
}

fn arm_default_scope(
    module: &Module,
    arm: &Arm,
    value: ExprId,
) -> Option<Vec<(String, Span)>> {
    let mut earlier = Vec::new();
    let mut found = None;
    for pattern in &arm.patterns {
        walk(module, *pattern, &mut |site| {
            let Some((name, default)) = binding_name(module, &site) else {
                return;
            };
            if default == Some(value) {
                found = Some(earlier.clone());
            }
            earlier.push((last(name), name.span));
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Each file-level pattern binding: its name, visibility and exact site,
/// in written order.
pub(super) fn top_bindings(
    module: &Module,
) -> impl Iterator<Item = (String, bool, Span)> + '_ {
    module.entries.iter().flat_map(|entry| {
        let mut names = Vec::new();
        let Entry::Line(id) = entry else { return names };
        let ExprKind::Bind {
            public, pattern, ..
        } = &module.expressions[id.0].kind
        else {
            return names;
        };
        walk(module, *pattern, &mut |site| {
            if let Some((name, _)) = binding_name(module, &site) {
                names.push((last(name), *public, name.span));
            }
        });
        names
    })
}
