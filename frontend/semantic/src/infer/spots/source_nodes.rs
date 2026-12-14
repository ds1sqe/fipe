//! Collect expressions, patterns, types and sites reachable from source roots.

use crate::{
    ast::{Argument, ArgumentKind, ExprId},
    token::Span,
};
use alloc::vec::Vec;

#[derive(Default)]
#[doc(hidden)]
pub struct SourceNodes {
    pub expressions: alloc::collections::BTreeSet<usize>,
    pub patterns: alloc::collections::BTreeSet<usize>,
    pub types: alloc::collections::BTreeSet<usize>,
    pub sites: alloc::collections::BTreeSet<(usize, usize)>,
}
enum DefaultNode {
    Expr(ExprId),
    Pattern(crate::ast::PatternId),
    Type(crate::ast::TypeId),
}
impl SourceNodes {
    fn site(&mut self, span: Span) {
        self.sites.insert((span.start, span.end));
    }
    pub(super) fn collect(
        module: &crate::ast::Module,
        roots: impl IntoIterator<Item = ExprId>,
    ) -> Self {
        Self::from_roots(module, roots, core::iter::empty())
    }

    pub fn from_roots(
        module: &crate::ast::Module,
        expressions: impl IntoIterator<Item = ExprId>,
        patterns: impl IntoIterator<Item = crate::ast::PatternId>,
    ) -> Self {
        let mut found = Self::default();
        let mut pending: Vec<_> = expressions
            .into_iter()
            .map(DefaultNode::Expr)
            .chain(patterns.into_iter().map(DefaultNode::Pattern))
            .collect();
        while let Some(next) = pending.pop() {
            match next {
                DefaultNode::Expr(id) => {
                    if !found.expressions.insert(id.0) {
                        continue;
                    }
                    found.collect_expression(module, id, &mut pending);
                }
                DefaultNode::Pattern(id) => {
                    if !found.patterns.insert(id.0) {
                        continue;
                    }
                    found.collect_pattern(module, id, &mut pending);
                }
                DefaultNode::Type(id) => {
                    if !found.types.insert(id.0) {
                        continue;
                    }
                    found.collect_type(module, id, &mut pending);
                }
            }
        }
        found
    }

    fn collect_expression(
        &mut self,
        module: &crate::ast::Module,
        id: ExprId,
        pending: &mut Vec<DefaultNode>,
    ) {
        use crate::ast::ExprKind;
        let expr = &module.expressions[id.0];
        self.site(expr.span);
        match &expr.kind {
            ExprKind::Group(parts)
            | ExprKind::Tuple(parts)
            | ExprKind::List(parts)
            | ExprKind::Block(parts) => {
                pending.extend(parts.iter().copied().map(DefaultNode::Expr));
            }
            ExprKind::Outcome { payload, .. } => {
                pending.extend(payload.iter().copied().map(DefaultNode::Expr));
            }
            ExprKind::Instance { name, arguments } => {
                self.site(name.span);
                pending
                    .extend(arguments.iter().copied().map(DefaultNode::Type));
            }
            ExprKind::Record { name, fields } => {
                self.site(name.span);
                for field in fields {
                    self.site(field.span);
                    self.site(field.name.span);
                    pending.push(DefaultNode::Expr(field.value));
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => self.collect_call(*callee, arguments, pending),
            ExprKind::Field { value, field } => {
                self.site(field.span);
                pending.push(DefaultNode::Expr(*value));
            }
            ExprKind::Not { operator, value } => {
                self.site(*operator);
                pending.push(DefaultNode::Expr(*value));
            }
            ExprKind::Binary {
                operator,
                left,
                right,
                ..
            }
            | ExprKind::Pipe {
                operator,
                left,
                right,
                ..
            } => {
                self.site(*operator);
                pending.push(DefaultNode::Expr(*left));
                pending.push(DefaultNode::Expr(*right));
            }
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } => {
                pending.push(DefaultNode::Pattern(*pattern));
                pending
                    .extend(annotation.iter().copied().map(DefaultNode::Type));
                pending.push(DefaultNode::Expr(*value));
            }
            ExprKind::With { key, value, body } => {
                self.site(key.span);
                pending.push(DefaultNode::Expr(*value));
                pending.push(DefaultNode::Expr(*body));
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                pending.push(DefaultNode::Expr(*condition));
                pending.push(DefaultNode::Expr(*then_body));
                pending
                    .extend(else_body.iter().copied().map(DefaultNode::Expr));
            }
            ExprKind::Arms(arms) => self.collect_arms(arms, pending),
            ExprKind::Name(name) | ExprKind::Selector(name) => {
                self.site(name.span);
            }
            ExprKind::Literal(_) | ExprKind::Word(_) | ExprKind::Path(_) => {}
        }
    }

    fn collect_pattern(
        &mut self,
        module: &crate::ast::Module,
        id: crate::ast::PatternId,
        pending: &mut Vec<DefaultNode>,
    ) {
        use crate::ast::PatternKind;
        let pattern = &module.patterns[id.0];
        self.site(pattern.span);
        match &pattern.kind {
            PatternKind::Constructor { name, payload } => {
                self.site(name.span);
                pending.push(DefaultNode::Pattern(*payload));
            }
            PatternKind::Group(part) => {
                pending.push(DefaultNode::Pattern(*part));
            }
            PatternKind::Tuple(parts) | PatternKind::List(parts) => {
                pending.extend(parts.iter().copied().map(DefaultNode::Pattern));
            }
            PatternKind::Outcome { payload, .. } => pending
                .extend(payload.iter().copied().map(DefaultNode::Pattern)),
            PatternKind::Default { name, value } => {
                self.site(name.span);
                pending.push(DefaultNode::Expr(*value));
            }
            PatternKind::Record { name, fields, rest } => {
                self.site(name.span);
                if let Some(span) = rest {
                    self.site(*span);
                }
                for field in fields {
                    self.site(field.span);
                    self.site(field.name.span);
                    pending.extend(
                        field.pattern.iter().copied().map(DefaultNode::Pattern),
                    );
                }
            }
            PatternKind::Name(name) => self.site(name.span),
            PatternKind::Wildcard | PatternKind::Literal(_) => {}
        }
    }

    fn collect_type(
        &mut self,
        module: &crate::ast::Module,
        id: crate::ast::TypeId,
        pending: &mut Vec<DefaultNode>,
    ) {
        use crate::ast::{ConstraintKind, TypeKind};
        let ty = &module.types[id.0];
        self.site(ty.span);
        match &ty.kind {
            TypeKind::Named { name, arguments } => {
                self.site(name.span);
                pending
                    .extend(arguments.iter().copied().map(DefaultNode::Type));
            }
            TypeKind::Array { element, length } => {
                pending.push(DefaultNode::Type(*element));
                pending.push(DefaultNode::Type(*length));
            }
            TypeKind::Sum(parts)
            | TypeKind::Tuple(parts)
            | TypeKind::Both(parts)
            | TypeKind::Either(parts) => {
                pending.extend(parts.iter().copied().map(DefaultNode::Type));
            }
            TypeKind::Not(part) => {
                pending.push(DefaultNode::Type(*part));
            }
            TypeKind::Function { parameter, result } => {
                pending.push(DefaultNode::Type(*parameter));
                pending.push(DefaultNode::Type(*result));
            }
            TypeKind::Qualified { constraints, ty } => {
                pending.push(DefaultNode::Type(*ty));
                for constraint in constraints {
                    self.site(constraint.span);
                    match &constraint.kind {
                        ConstraintKind::Named { class, variable } => {
                            self.site(variable.span);
                            pending.push(DefaultNode::Type(*class));
                        }
                        ConstraintKind::Member { member, ty } => {
                            self.site(member.span);
                            pending.push(DefaultNode::Type(*ty));
                        }
                    }
                }
            }
            TypeKind::Labeled { name, ty, default } => {
                self.site(name.span);
                pending.push(DefaultNode::Type(*ty));
                pending.extend(default.iter().copied().map(DefaultNode::Expr));
            }
            TypeKind::Unit | TypeKind::Number(_) => {}
        }
    }

    fn collect_call(
        &mut self,
        callee: ExprId,
        arguments: &[Argument],
        pending: &mut Vec<DefaultNode>,
    ) {
        pending.push(DefaultNode::Expr(callee));
        for argument in arguments {
            self.site(argument.span);
            match &argument.kind {
                ArgumentKind::Positional(value) => {
                    pending.push(DefaultNode::Expr(*value));
                }
                ArgumentKind::Flag { value, .. } => {
                    pending
                        .extend(value.iter().copied().map(DefaultNode::Expr));
                }
            }
        }
    }

    fn collect_arms(
        &mut self,
        arms: &[crate::ast::Arm],
        pending: &mut Vec<DefaultNode>,
    ) {
        for arm in arms {
            self.site(arm.span);
            pending
                .extend(arm.patterns.iter().copied().map(DefaultNode::Pattern));
            pending.extend(arm.guard.iter().copied().map(DefaultNode::Expr));
            pending.push(DefaultNode::Expr(arm.body));
        }
    }
}
