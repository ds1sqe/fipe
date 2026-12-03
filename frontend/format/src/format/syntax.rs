//! Compare parsed syntax without source coordinates when layout moves line breaks.
use crate::ast::{self, ExprKind, ItemKind, Member, PatternKind, TypeKind};
use crate::token::Span;

pub(super) fn shape(module: ast::Module) -> ast::Module {
    normalize(module, true)
}

pub(super) fn code_shape(module: ast::Module) -> ast::Module {
    normalize(module, false)
}

fn normalize(mut module: ast::Module, docs: bool) -> ast::Module {
    module.span = Span::default();
    module.comments.clear();
    doc(&mut module.doc, docs);
    for entry in &mut module.entries {
        let ast::Entry::Item(item) = entry else {
            continue;
        };
        item_shape(item, docs);
    }
    for expression in &mut module.expressions {
        expression.span = Span::default();
        expression_shape(&mut expression.kind, docs);
    }
    for pattern in &mut module.patterns {
        pattern.span = Span::default();
        match &mut pattern.kind {
            PatternKind::Name(found)
            | PatternKind::Constructor { name: found, .. }
            | PatternKind::Default { name: found, .. } => name(found),
            PatternKind::Record {
                name: record,
                fields,
                rest,
            } => {
                name(record);
                if let Some(rest) = rest {
                    *rest = Span::default();
                }
                for field in fields {
                    name(&mut field.name);
                    field.span = Span::default();
                }
            }
            PatternKind::Wildcard
            | PatternKind::Literal(_)
            | PatternKind::Group(_)
            | PatternKind::Tuple(_)
            | PatternKind::List(_)
            | PatternKind::Outcome { .. } => {}
        }
    }
    for ty in &mut module.types {
        ty.span = Span::default();
        match &mut ty.kind {
            TypeKind::Named { name: found, .. }
            | TypeKind::Labeled { name: found, .. } => name(found),
            TypeKind::Qualified { constraints, .. } => {
                for constraint in constraints {
                    constraint.span = Span::default();
                    match &mut constraint.kind {
                        ast::ConstraintKind::Named { variable, .. } => {
                            name(variable);
                        }
                        ast::ConstraintKind::Member { member, .. } => {
                            name(member);
                        }
                    }
                }
            }
            TypeKind::Unit
            | TypeKind::Array { .. }
            | TypeKind::Number(_)
            | TypeKind::Sum(_)
            | TypeKind::Tuple(_)
            | TypeKind::Both(_)
            | TypeKind::Either(_)
            | TypeKind::Not(_)
            | TypeKind::Function { .. } => {}
        }
    }
    module
}

fn item_shape(item: &mut ast::Item, docs: bool) {
    item.span = Span::default();
    doc(&mut item.doc, docs);
    match &mut item.kind {
        ItemKind::Use { names } => {
            for imported in names {
                imported.span = Span::default();
                imported.parts.fill(Span::default());
                if let Some(alias) = &mut imported.alias {
                    name(alias);
                }
            }
        }
        ItemKind::Declare { name: declared, .. } => name(declared),
        ItemKind::Type {
            name: declared,
            parameters,
            members,
            limits,
            ..
        } => {
            name(declared);
            for parameter in parameters {
                name(&mut parameter.name);
                parameter.span = Span::default();
            }
            for member in members.iter_mut().flatten() {
                match member {
                    Member::Field(declared) => field(declared, docs),
                    Member::Constructor {
                        name: declared,
                        fields,
                        span,
                        doc: text,
                        ..
                    } => {
                        name(declared);
                        doc(text, docs);
                        *span = Span::default();
                        for declared in fields {
                            field(declared, docs);
                        }
                    }
                }
            }
            for limit in limits {
                if let ast::Limit::Member {
                    name: member, span, ..
                } = limit
                {
                    name(member);
                    *span = Span::default();
                }
            }
        }
        ItemKind::Impl { members, .. } => {
            for member in members {
                match member {
                    ast::ImplMember::Named {
                        name: declared,
                        span,
                        doc: text,
                        ..
                    } => {
                        name(declared);
                        doc(text, docs);
                        *span = Span::default();
                    }
                    ast::ImplMember::Constructor {
                        arm: constructor,
                        doc: text,
                    } => {
                        doc(text, docs);
                        arm(constructor, docs);
                    }
                }
            }
        }
    }
}

fn expression_shape(kind: &mut ExprKind, docs: bool) {
    match kind {
        ExprKind::Name(found)
        | ExprKind::Selector(found)
        | ExprKind::Instance { name: found, .. }
        | ExprKind::Field { field: found, .. }
        | ExprKind::With { key: found, .. } => name(found),
        ExprKind::Record {
            name: record,
            fields,
        } => {
            name(record);
            for field in fields {
                name(&mut field.name);
                field.span = Span::default();
            }
        }
        ExprKind::Call { arguments, .. } => {
            for argument in arguments {
                argument.span = Span::default();
            }
        }
        ExprKind::Not { operator, .. }
        | ExprKind::Binary { operator, .. }
        | ExprKind::Pipe { operator, .. } => *operator = Span::default(),
        ExprKind::Arms(arms) => {
            for branch in arms {
                arm(branch, docs);
            }
        }
        ExprKind::Bind { doc: text, .. } => doc(text, docs),
        ExprKind::Literal(_)
        | ExprKind::Word(_)
        | ExprKind::Path(_)
        | ExprKind::Group(_)
        | ExprKind::Tuple(_)
        | ExprKind::List(_)
        | ExprKind::Outcome { .. }
        | ExprKind::If { .. }
        | ExprKind::Block(_) => {}
    }
}

fn name(name: &mut ast::Name) {
    name.span = Span::default();
}
fn arm(arm: &mut ast::Arm, docs: bool) {
    arm.span = Span::default();
    if !docs {
        arm.documentation.clear();
    }
    for documentation in &mut arm.documentation {
        documentation.span = Span::default();
        documentation.text.lines.clear();
    }
}
fn field(field: &mut ast::Field, docs: bool) {
    doc(&mut field.doc, docs);
    name(&mut field.name);
    field.span = Span::default();
}

fn doc(doc: &mut Option<crate::documentation::Text>, keep: bool) {
    if !keep {
        *doc = None;
    }
    if let Some(doc) = doc {
        doc.lines.clear();
    }
}
