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
#[expect(
    clippy::too_many_lines,
    reason = "one search over the declaration scopes of a code site"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
pub(super) fn code_scope(
    module: &ast::Module,
    value: ExprId,
) -> (Vec<(String, Span)>, Option<String>) {
    fn signature(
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
    if let Some(scope) = resolve::declared_pattern_scope(module, value) {
        return (scope, None);
    }
    for entry in &module.entries {
        if let Entry::Line(id) = entry {
            if let Some(ast::Expr {
                kind:
                    ExprKind::Bind {
                        annotation: Some(ty),
                        ..
                    },
                ..
            }) = module.expr(*id)
            {
                if let Some(scope) = signature(module, *ty, value) {
                    return (scope, None);
                }
            }
        }
        if let Entry::Item(item) = entry {
            match &item.kind {
                ItemKind::Declare { ty, .. } => {
                    if let Some(scope) = signature(module, *ty, value) {
                        return (scope, None);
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
                            if let Some(scope) = signature(module, *ty, value) {
                                return (
                                    scope,
                                    super::lower::named(module, *target),
                                );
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
                    if limits
                        .iter()
                        .any(|l| matches!(l,ast::Limit::Test(id) if *id==value))
                    {
                        return (
                            vec![(String::from("self"), name.span)],
                            Some(super::last(name)),
                        );
                    }
                    let mut earlier = Vec::new();
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                if field.default == Some(value) {
                                    return (earlier, Some(super::last(name)));
                                }
                                earlier.push((
                                    super::last(&field.name),
                                    field.name.span,
                                ));
                            }
                            ast::Member::Constructor { fields, .. } => {
                                let mut earlier = Vec::new();
                                for field in fields {
                                    if field.default == Some(value) {
                                        return (
                                            earlier,
                                            Some(super::last(name)),
                                        );
                                    }
                                    earlier.push((
                                        super::last(&field.name),
                                        field.name.span,
                                    ));
                                }
                            }
                        }
                    }
                }
                ItemKind::Use { .. } => {}
            }
        }
    }
    (Vec::new(), None)
}

pub(super) fn is_written_body(module: &ast::Module, value: ExprId) -> bool {
    module.entries.iter().any(|entry|match entry{Entry::Line(id)=>matches!(module.expr(*id).map(|e|&e.kind),Some(ExprKind::Bind{value:body,..}) if *body==value),Entry::Item(ast::Item{kind:ItemKind::Impl{members,..},..})=>members.iter().any(|m|matches!(m,ast::ImplMember::Named{value:Some(body),..} if *body==value)),Entry::Item(_)=>false})
}
