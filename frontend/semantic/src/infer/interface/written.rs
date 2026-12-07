//! Lookups in a parsed module: the binding written at a site or under a name,
//! whether an expression is a written body, the names in scope at code.
use crate::{
    ast::{
        self, Entry, ExprId, ExprKind, ItemKind, PatternKind, TypeId, TypeKind,
    },
    resolve,
    token::Span,
};
use alloc::{string::String, vec, vec::Vec};

pub(super) fn written_at(
    module: &ast::Module,
    site: Span,
) -> Option<(String, ExprId)> {
    module.entries.iter().find_map(|entry| match entry {
        Entry::Line(id) => match &module.expr(*id)?.kind {
            ExprKind::Bind { pattern, value, .. }
                if module.pattern(*pattern)?.span == site =>
            {
                match &module.pattern(*pattern)?.kind {
                    PatternKind::Name(name) => {
                        Some((super::last(name), *value))
                    }
                    _ => None,
                }
            }
            _ => None,
        },
        Entry::Item(ast::Item {
            kind: ItemKind::Impl { members, .. },
            ..
        }) => members.iter().find_map(|m| match m {
            ast::ImplMember::Named {
                name,
                value: Some(value),
                ..
            } if name.span == site => Some((super::last(name), *value)),
            _ => None,
        }),
        Entry::Item(_) => None,
    })
}
pub(super) fn binding_named(
    module: &ast::Module,
    name: &str,
) -> Option<(Span, ExprId)> {
    module.entries.iter().find_map(|entry| {
        let Entry::Line(id) = entry else { return None };
        let ExprKind::Bind { pattern, value, .. } = module.expr(*id)?.kind
        else {
            return None;
        };
        let p = module.pattern(pattern)?;
        let PatternKind::Name(n) = &p.kind else {
            return None;
        };
        (super::last(n) == name).then_some((p.span, value))
    })
}
pub(super) fn code_scope(
    module: &ast::Module,
    value: ExprId,
) -> (Vec<(String, Span)>, Option<String>) {
    if let Some(scope) = resolve::declared_pattern_scope(module, value) {
        return (scope, None);
    }
    for entry in &module.entries {
        match entry {
            Entry::Line(id) => {
                if let Some(ast::Expr {
                    kind:
                        ExprKind::Bind {
                            annotation: Some(ty),
                            ..
                        },
                    ..
                }) = module.expr(*id)
                {
                    if let Some(scope) = parameters_before(module, *ty, value) {
                        return (scope, None);
                    }
                }
            }
            Entry::Item(item) => {
                if let Some(found) = item_scope(module, item, value) {
                    return found;
                }
            }
        }
    }
    (Vec::new(), None)
}
/// The names in scope at a code site, with the owner's name if it has one.
type Scope = (Vec<(String, Span)>, Option<String>);
/// The labeled parameters written before the one whose default is `value`,
/// walking a signature's parameters in order; `None` if no parameter has it.
fn parameters_before(
    module: &ast::Module,
    id: TypeId,
    value: ExprId,
) -> Option<Vec<(String, Span)>> {
    let mut earlier = Vec::new();
    let mut id = id;
    loop {
        match &module.ty(id)?.kind {
            TypeKind::Qualified { ty, .. } => id = *ty,
            TypeKind::Function { parameter, result } => {
                if let TypeKind::Labeled { name, default, .. } =
                    &module.ty(*parameter)?.kind
                {
                    if *default == Some(value) {
                        return Some(earlier);
                    }
                    earlier.push((super::last(name), name.span));
                }
                id = *result;
            }
            _ => return None,
        }
    }
}
/// The scope at `value` inside one item, with the owner's name for an impl or
/// a type.
fn item_scope(
    module: &ast::Module,
    item: &ast::Item,
    value: ExprId,
) -> Option<Scope> {
    match &item.kind {
        ItemKind::Declare { ty, .. } => {
            if let Some(scope) = parameters_before(module, *ty, value) {
                return Some((scope, None));
            }
        }
        ItemKind::Impl {
            target, members, ..
        } => {
            for member in members {
                if let ast::ImplMember::Named {
                    annotation: Some(ty),
                    ..
                } = member
                {
                    if let Some(scope) = parameters_before(module, *ty, value) {
                        return Some((
                            scope,
                            super::lower::named(module, *target),
                        ));
                    }
                }
            }
        }
        ItemKind::Type {
            name,
            members,
            limits,
            ..
        } => {
            return type_scope(name, members.as_deref(), limits, value);
        }
        ItemKind::Use { .. } => {}
    }
    None
}
/// A type's scope at `value`: `self` in a test limit, else the fields before
/// a field default (the record's fields in order across the type, each
/// constructor's fields on their own).
fn type_scope(
    name: &ast::Name,
    members: Option<&[ast::Member]>,
    limits: &[ast::Limit],
    value: ExprId,
) -> Option<Scope> {
    if limits
        .iter()
        .any(|l| matches!(l,ast::Limit::Test(id) if *id==value))
    {
        return Some((
            vec![(String::from("self"), name.span)],
            Some(super::last(name)),
        ));
    }
    let mut earlier = Vec::new();
    for member in members.into_iter().flatten() {
        match member {
            ast::Member::Field(field) => {
                if field.default == Some(value) {
                    return Some((earlier, Some(super::last(name))));
                }
                earlier.push((super::last(&field.name), field.name.span));
            }
            ast::Member::Constructor { fields, .. } => {
                if let Some(earlier) = fields_before(fields, value) {
                    return Some((earlier, Some(super::last(name))));
                }
            }
        }
    }
    None
}
/// A constructor's fields written before the one whose default is `value`.
fn fields_before(
    fields: &[ast::Field],
    value: ExprId,
) -> Option<Vec<(String, Span)>> {
    let mut earlier = Vec::new();
    for field in fields {
        if field.default == Some(value) {
            return Some(earlier);
        }
        earlier.push((super::last(&field.name), field.name.span));
    }
    None
}

pub(super) fn is_written_body(module: &ast::Module, value: ExprId) -> bool {
    module.entries.iter().any(|entry|match entry{Entry::Line(id)=>matches!(module.expr(*id).map(|e|&e.kind),Some(ExprKind::Bind{value:body,..}) if *body==value),Entry::Item(ast::Item{kind:ItemKind::Impl{members,..},..})=>members.iter().any(|m|matches!(m,ast::ImplMember::Named{value:Some(body),..} if *body==value)),Entry::Item(_)=>false})
}
