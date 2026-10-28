//! Pattern traversal shared by lexical resolution and dependency discovery.
use crate::ast::{Module, Name, PatternId, PatternKind};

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
