use super::{
    Error, ExprId, ExprKind, Module, Origin, Pass, Span, Target, Type,
    TypeReason,
};
use crate::ast::{ArgumentKind, Entry, ItemKind, TypeId, TypeKind};
use crate::typed::{known::Known, plan::Phase};
use alloc::format;
use alloc::vec::Vec;

impl Pass<'_> {
    pub(super) fn expression_phase(&self, id: ExprId) -> Phase {
        let get = |id: ExprId| self.typed.known[id.0].phase;
        let expression = &self.module.expressions[id.0];
        let latest = |ids: &[ExprId]| {
            ids.iter()
                .map(|id| get(*id))
                .max()
                .unwrap_or(Phase::Compile)
        };
        match &expression.kind {
            ExprKind::Literal(_) => {
                if self.pure_expression(id) {
                    Phase::Compile
                } else {
                    self.site_phase(expression.span)
                }
            }
            ExprKind::Word(_)
            | ExprKind::Path(_)
            | ExprKind::Selector(_)
            | ExprKind::Arms(_) => Phase::Compile,
            ExprKind::Name(_) | ExprKind::Instance { .. } => {
                self.target_phase(self.resolved.expr(id), expression.span)
            }
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::Tuple(ids) => latest(ids),
            ExprKind::List(ids) => {
                latest(ids).max(if self.pure_expression(id) {
                    Phase::Compile
                } else {
                    self.site_phase(expression.span)
                })
            }
            ExprKind::Bind { value, .. } | ExprKind::Not { value, .. } => {
                get(*value)
            }
            ExprKind::Field { value, .. } => {
                get(*value).max(if self.pure_expression(id) {
                    Phase::Compile
                } else {
                    self.site_phase(expression.span)
                })
            }
            ExprKind::Outcome { payload, .. } => {
                payload.map_or(Phase::Compile, get)
            }
            ExprKind::Record { fields, .. } => fields
                .iter()
                .map(|f| get(f.value))
                .max()
                .unwrap_or(Phase::Compile),
            ExprKind::With { value, body, .. } => get(*value)
                .max(get(*body))
                .max(self.site_phase(expression.span)),
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => get(*condition)
                .max(get(*then_body))
                .max(else_body.map_or(Phase::Compile, get)),
            ExprKind::Binary { left, right, .. }
            | ExprKind::Pipe { left, right, .. } => get(*left)
                .max(get(*right))
                .max(if self.pure_expression(id) {
                    Phase::Compile
                } else {
                    self.site_phase(expression.span)
                }),
            ExprKind::Call {
                callee, arguments, ..
            } => {
                let phase = arguments
                    .iter()
                    .filter_map(|a| match a.kind {
                        ArgumentKind::Positional(id)
                        | ArgumentKind::Flag {
                            value: Some(id), ..
                        } => Some(get(id)),
                        ArgumentKind::Flag { value: None, .. } => None,
                    })
                    .max()
                    .unwrap_or(Phase::Compile);
                phase
                    .max(
                        if crate::resolve::timing(self.resolved.expr(*callee))
                            .is_some()
                        {
                            Phase::Compile
                        } else {
                            get(*callee)
                        },
                    )
                    .max(if self.pure_expression(id) {
                        Phase::Compile
                    } else {
                        self.site_phase(expression.span)
                    })
            }
        }
    }

    pub(super) fn site_phase(&self, span: Span) -> Phase {
        self.contexts
            .get(&span.start)
            .map_or(Phase::Eval, |context| context.0)
    }

    fn target_phase(&self, target: Option<&Target>, span: Span) -> Phase {
        match target {
            Some(
                Target::Local { .. }
                | Target::Value {
                    origin: Origin::File(_),
                    ..
                },
            ) => self.target(target, None).phase,
            Some(Target::Value { origin, name })
                if matches!(origin, Origin::Host(_) | Origin::Commands) =>
            {
                if self
                    .owner(origin)
                    .and_then(|m| self.bindings_of(m).name(name))
                    .is_some()
                {
                    Phase::Compile
                } else {
                    self.site_phase(span)
                }
            }
            Some(Target::Members { head, .. }) => self
                .target_phase(Some(head), span)
                .max(if self.pure_target(target, &mut Vec::new()) {
                    Phase::Compile
                } else {
                    self.site_phase(span)
                }),
            Some(Target::TypeMember { .. } | Target::Constructor { .. }) => {
                if self.pure_target(target, &mut Vec::new()) {
                    Phase::Compile
                } else {
                    self.site_phase(span)
                }
            }
            Some(_) => Phase::Compile,
            None => Phase::Eval,
        }
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(super) fn demands(&mut self) {
        for (index, expression) in self.module.expressions.iter().enumerate() {
            if let ExprKind::Call {
                callee, arguments, ..
            } = &expression.kind
            {
                if let Some(demand) =
                    crate::resolve::timing(self.resolved.expr(*callee))
                {
                    if self.module.entries.iter().any(|e| matches!(e, Entry::Item(item) if matches!(item.kind, ItemKind::Type { .. }) && item.span.start <= expression.span.start && expression.span.end <= item.span.end)) { continue; }
                    if let [crate::ast::Argument {
                        kind: ArgumentKind::Positional(value),
                        ..
                    }] = arguments.as_slice()
                    {
                        self.demand(*value, demand, expression.span);
                        if demand == Phase::Compile {
                            self.typed.known[index].demanded = true;
                        }
                    }
                }
            }
            if let ExprKind::Bind {
                annotation: Some(annotation),
                value,
                ..
            } = expression.kind
            {
                for (demand, span) in self.type_timings(
                    self.module,
                    &Origin::This,
                    annotation,
                    &mut Vec::new(),
                ) {
                    self.demand(value, demand, span);
                    if demand == Phase::Compile {
                        self.typed.known[value.0].demanded = true;
                    }
                }
            }
        }
    }

    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn demand(&mut self, value: ExprId, demand: Phase, _span: Span) {
        let phase = self.typed.known[value.0].phase;
        if demand == Phase::Compile && phase == Phase::Compile {
            let source = self.module.expressions[value.0].span;
            for (index, expression) in
                self.module.expressions.iter().enumerate()
            {
                if source.start <= expression.span.start
                    && expression.span.end <= source.end
                    && !self.module.expressions.iter().any(|arm| {
                        matches!(arm.kind, ExprKind::Arms(_))
                            && source.start <= arm.span.start
                            && arm.span.start <= expression.span.start
                            && expression.span.end <= arm.span.end
                            && expression.span != arm.span
                    })
                {
                    self.typed.known[index].demanded = true;
                }
            }
        }
        if phase > demand {
            let source = self.module.expressions[value.0].span;
            let latest = self.module.expressions.iter().enumerate().find_map(
                |(i, e)| {
                    if source.start <= e.span.start && e.span.end <= source.end
                    {
                        if let ExprKind::Name(name) = &e.kind {
                            if self.typed.known[i].phase == phase
                                || !self.typed.known[i].pure
                            {
                                return Some((
                                    name.segments.join("."),
                                    e.span,
                                    self.typed.known[i].phase < phase,
                                ));
                            }
                        }
                    }
                    if source.start <= e.span.start
                        && e.span.end <= source.end
                        && !self.typed.known[i].pure
                    {
                        let name = match &e.kind {
                            ExprKind::Field { field, .. } => Some(field),
                            _ => super::call_head(self.module, ExprId(i))
                                .and_then(|callee| {
                                    match &self.module.expressions[callee.0]
                                        .kind
                                    {
                                        ExprKind::Name(name) => Some(name),
                                        _ => None,
                                    }
                                }),
                        };
                        if let Some(name) = name {
                            return Some((
                                name.segments.join("."),
                                name.span,
                                true,
                            ));
                        }
                    }
                    None
                },
            );
            let (latest, at, impure) = latest.unwrap_or_else(|| {
                (
                    alloc::string::String::from("expression"),
                    source,
                    !self.typed.known[value.0].pure,
                )
            });
            let message = if impure {
                format!(
                    "timing requires {demand}; input `{latest}` is not pure"
                )
            } else {
                format!("timing requires {demand}; latest input `{latest}` is known at {phase}")
            };
            self.errors.push(Error {
                span: at,
                reason: TypeReason::Limit { message },
            });
        }
    }

    pub(super) fn type_timings(
        &self,
        module: &Module,
        origin: &Origin,
        id: TypeId,
        visited: &mut Vec<crate::types::TypeName>,
    ) -> Vec<(Phase, Span)> {
        match &module.types[id.0].kind {
            TypeKind::Both(parts) => parts
                .iter()
                .flat_map(|id| self.type_timings(module, origin, *id, visited))
                .collect(),
            TypeKind::Named { .. } => {
                let Some(name) = self.type_name(module, origin, id) else {
                    return Vec::new();
                };
                if name.origin == Origin::Prelude {
                    if name.name == "Compile" {
                        return alloc::vec![(
                            Phase::Compile,
                            module.types[id.0].span
                        )];
                    }
                    if name.name == "Init" {
                        return alloc::vec![(
                            Phase::Init,
                            module.types[id.0].span
                        )];
                    }
                }
                if visited.contains(&name) {
                    return Vec::new();
                }
                visited.push(name.clone());
                self.declaration(&name)
                    .and_then(|(m, b, _)| {
                        b.map(|id| {
                            self.type_timings(m, &name.origin, id, visited)
                        })
                    })
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }
}

impl Pass<'_> {
    pub(super) fn target_in(
        &self,
        module: &Module,
        origin: &Origin,
        id: ExprId,
    ) -> Option<Target> {
        if core::ptr::eq(module, self.module) {
            return self.resolved.expr(id).cloned();
        }
        let target = match origin {
            Origin::Line(i) => self
                .frame
                .and_then(|f| f.lines()[*i].resolved.expr(id))
                .cloned(),
            Origin::File(stem) => self
                .cache
                .files
                .borrow()
                .get(stem)
                .and_then(|c| c.resolved.expr(id))
                .cloned(),
            _ => None,
        };
        target.or_else(|| {
            let ExprKind::Name(n) = &module.expressions[id.0].kind else {
                return None;
            };
            if n.segments.len() == 1
                && matches!(n.segments[0].as_str(), "Compile" | "Init")
            {
                Some(Target::Type {
                    origin: Origin::Prelude,
                    name: n.segments[0].clone(),
                })
            } else if n.segments.len() == 2
                && self.declarations.get_module(&n.segments[0]).is_some()
            {
                Some(Target::Value {
                    origin: Origin::Host(n.segments[0].clone()),
                    name: n.segments[1].clone(),
                })
            } else {
                None
            }
        })
    }
    pub(super) fn timed_test(
        &self,
        module: &Module,
        origin: &Origin,
        id: ExprId,
    ) -> Option<(Phase, ExprId)> {
        if let ExprKind::Group(ids) = &module.expressions[id.0].kind {
            return ids
                .last()
                .and_then(|id| self.timed_test(module, origin, *id));
        }
        let ExprKind::Call {
            callee, arguments, ..
        } = &module.expressions[id.0].kind
        else {
            return None;
        };
        let phase = crate::resolve::timing(
            self.target_in(module, origin, *callee).as_ref(),
        )?;
        let [crate::ast::Argument {
            kind: ArgumentKind::Positional(value),
            ..
        }] = arguments.as_slice()
        else {
            return None;
        };
        Some((phase, *value))
    }
    pub(super) fn test_value(
        &self,
        module: &Module,
        origin: &Origin,
        id: ExprId,
        known: &Known,
    ) -> Known {
        if let Some((_, value)) = self.timed_test(module, origin, id) {
            return self.test_value(module, origin, value, known);
        }
        match &module.expressions[id.0].kind {
            ExprKind::Name(n)
                if n.segments.first().is_none_or(|n| n != "self") =>
            {
                self.target(self.target_in(module, origin, id).as_ref(), None)
            }
            ExprKind::Binary {
                op, left, right, ..
            } => super::test_binary(
                *op,
                &self.test_value(module, origin, *left, known),
                &self.test_value(module, origin, *right, known),
            ),
            ExprKind::Pipe {
                op, left, right, ..
            } if matches!(
                op,
                crate::ast::PipeOp::And | crate::ast::PipeOp::Or
            ) =>
            {
                super::bool_op(
                    *op,
                    &self.test_value(module, origin, *left, known),
                    &self.test_value(module, origin, *right, known),
                )
            }
            ExprKind::Not { value, .. } => {
                let mut result = self.test_value(module, origin, *value, known);
                result.boolean = result.boolean.map(|b| !b);
                result
            }
            ExprKind::Group(ids) => {
                ids.last().map_or_else(Known::default, |id| {
                    self.test_value(module, origin, *id, known)
                })
            }
            _ => super::test(module, id, known),
        }
    }
}

impl Pass<'_> {
    pub(super) fn timing_places(&mut self) {
        let module = self.module;
        let mut allowed = Vec::new();
        for expression in &module.expressions {
            if let ExprKind::Bind {
                annotation: Some(id),
                ..
            } = expression.kind
            {
                timing_parts(module, id, &mut allowed);
            }
        }
        for entry in &module.entries {
            if let Entry::Item(item) = entry {
                if let ItemKind::Type { base: Some(id), .. } = item.kind {
                    timing_parts(module, id, &mut allowed);
                }
            }
        }
        for (index, syntax) in module.types.iter().enumerate() {
            if let TypeKind::Not(inner) = syntax.kind {
                let ty = self.syntax_type(module, &Origin::This, inner);
                if self.has_timed_test(&ty, &mut Vec::new()) {
                    self.errors.push(Error {
                        span: syntax.span,
                        reason: TypeReason::Limit {
                            message: alloc::string::String::from(
                                "negation of a type with a timed test",
                            ),
                        },
                    });
                }
            }
            if matches!(syntax.kind, TypeKind::Named { .. })
                && !allowed.contains(&TypeId(index))
                && !self
                    .type_timings(
                        module,
                        &Origin::This,
                        TypeId(index),
                        &mut Vec::new(),
                    )
                    .is_empty()
            {
                self.errors.push(Error {
                    span: syntax.span,
                    reason: TypeReason::Limit {
                        message: alloc::string::String::from(
                            "a timing limits only a binding annotation",
                        ),
                    },
                });
            }
        }
    }
    fn has_timed_test(
        &self,
        ty: &super::Type,
        visited: &mut Vec<crate::types::TypeName>,
    ) -> bool {
        match ty {
            super::Type::Named { name, .. } => {
                if visited.contains(name) {
                    return false;
                }
                visited.push(name.clone());
                self.declaration(name).is_some_and(|(m,b,limits)| limits.iter().any(|l| matches!(l, crate::ast::Limit::Test(id) if self.timed_test(m, &name.origin, *id).is_some())) || b.is_some_and(|id| self.has_timed_test(&self.syntax_type(m, &name.origin, id), visited)))
            }
            super::Type::Both(parts) | super::Type::Either(parts) => {
                parts.iter().any(|p| self.has_timed_test(p, visited))
            }
            super::Type::Not(inner)
            | super::Type::Limited { name: inner, .. } => {
                self.has_timed_test(inner, visited)
            }
            _ => false,
        }
    }
}
fn timing_parts(module: &Module, id: TypeId, allowed: &mut Vec<TypeId>) {
    allowed.push(id);
    if let TypeKind::Both(parts) = &module.types[id.0].kind {
        for part in parts {
            timing_parts(module, *part, allowed);
        }
    }
}

pub(super) fn first_argument(ty: &Type) -> Option<&Type> {
    if let Type::Named { arguments, .. } = ty {
        arguments.first()
    } else {
        None
    }
}

pub(super) fn type_head(ty: &super::Type) -> Option<&crate::types::TypeName> {
    match ty {
        super::Type::Named { name, .. } => Some(name),
        super::Type::Limited { meaning, .. } => type_head(meaning),
        _ => None,
    }
}
pub(super) const fn operator_member(op: crate::ast::BinaryOp) -> &'static str {
    use crate::ast::BinaryOp as B;
    match op {
        B::Add => "add",
        B::Subtract => "sub",
        B::Multiply => "mul",
        B::Divide => "div",
        B::Remainder => "rem",
        B::Concat => "concat",
        B::Equal | B::NotEqual => "eq",
        B::Less | B::LessEqual | B::Greater | B::GreaterEqual => "cmp",
    }
}

#[cfg(test)]
#[path = "phase_tests.rs"]
mod grouped_field_tests;
