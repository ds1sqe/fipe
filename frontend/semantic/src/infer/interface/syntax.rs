//! Projecting syntax: expressions, patterns, written types, and the targets
//! their names resolve to.
use super::{
    invalid,
    projection::Atom,
    projector::Projector,
    written::{binding_named, written_at},
};
use crate::{
    ast::{
        self, Entry, ExprId, ExprKind, ItemKind, PatternId, PatternKind,
        TypeId, TypeKind,
    },
    meter::interface::Error,
    resolve::{Origin, Resolved, Target},
    token::Span,
    typed,
    types::{Type, Var},
};

/// The code one syntax walk reads: the module's arenas, the origin it lives
/// in, its resolution, and the checker's decisions when it was checked.
#[derive(Clone, Copy)]
pub(super) struct Syntax<'c> {
    pub(super) module: &'c ast::Module,
    pub(super) home: &'c Origin,
    pub(super) resolved: &'c Resolved,
    pub(super) typed: Option<&'c typed::Typed>,
}

impl Projector<'_> {
    fn target(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        target: &Target,
    ) -> Result<(), Error> {
        match target {
            Target::Local { site } => {
                if written_at(module, *site).is_some() {
                    self.dependency(home, *site)?;
                } else {
                    let next = self.locals.len();
                    let index = *self.locals.entry(*site).or_insert(next);
                    self.atom(Atom::Local(index))?;
                }
            }
            Target::Value { origin, name } => {
                let origin = if *origin == Origin::This {
                    home
                } else {
                    origin
                };
                if let Some(source) = self.sources.iter().find(|s| {
                    s.member.origin == *origin
                        && s.member.owner.is_none()
                        && s.member.name == *name
                }) {
                    self.dependency(origin, source.member.declaration)?;
                } else if let Some(module) = self.module(origin) {
                    if let Some((site, _)) = binding_named(module, name) {
                        self.dependency(origin, site)?;
                    } else if let Some(site) =
                        module.entries.iter().find_map(|entry| match entry {
                            Entry::Item(ast::Item {
                                kind: ItemKind::Declare { name: n, .. },
                                ..
                            }) if super::last(n) == *name => Some(n.span),
                            _ => None,
                        })
                    {
                        self.dependency(origin, site)?;
                    } else {
                        return Err(invalid(0, module.span));
                    }
                } else {
                    return Err(invalid(0, module.span));
                }
            }
            Target::Constructor { origin, ty, name } => {
                self.tag(181)?;
                self.atom(Atom::Origin(origin.clone()))?;
                self.text(ty)?;
                self.text(name)?;
            }
            Target::Type { origin, name } => {
                self.tag(182)?;
                self.atom(Atom::Origin(origin.clone()))?;
                self.text(name)?;
            }
            Target::Module(origin) => {
                self.tag(183)?;
                self.atom(Atom::Origin(origin.clone()))?;
            }
            Target::Variable(name) => {
                let index = if let Some((_, index)) =
                    self.rigids.iter().find(|(n, _)| n == name)
                {
                    *index
                } else {
                    let index = Var(super::count(
                        self.variables.len() + self.rigids.len(),
                    ));
                    self.rigids.push((name.clone(), index));
                    index
                };
                self.tag(184)?;
                self.count(index.0 as usize)?;
            }
            Target::SelfType => self.tag(185)?,
            Target::Members { head, members } => {
                self.tag(186)?;
                self.target(module, home, head)?;
                self.count(members.len())?;
                for member in members {
                    self.text(member)?;
                }
            }
            Target::TypeMember { ty, member } => {
                self.tag(187)?;
                self.target(module, home, ty)?;
                self.text(member)?;
            }
            Target::Word => self.tag(188)?,
        }
        Ok(())
    }
    pub(super) fn expr(
        &mut self,
        code: Syntax<'_>,
        id: ExprId,
    ) -> Result<(), Error> {
        self.meter.work(1)?;
        let expression = code
            .module
            .expr(id)
            .ok_or_else(|| invalid(0, code.module.span))?;
        if let Some(typed) = code.typed {
            self.expression_types(code, typed, id, expression.span)?;
        }
        self.tag(expression_tag(&expression.kind))?;
        match &expression.kind {
            ExprKind::Literal(literal) => {
                self.atom(Atom::Literal(literal.clone()))?;
            }
            ExprKind::Name(name) | ExprKind::Selector(name) => {
                self.name_expression(code, id, name)?;
            }
            ExprKind::Word(word) | ExprKind::Path(word) => {
                self.text(word)?;
            }
            ExprKind::Group(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids)
            | ExprKind::Block(ids) => {
                self.count(ids.len())?;
                for id in ids {
                    self.expr(code, *id)?;
                }
            }
            ExprKind::Outcome { good, payload } => {
                self.boolean(*good)?;
                self.optional_expr(code, *payload)?;
            }
            ExprKind::Instance { name, arguments } => {
                self.instance_expression(code, id, name, arguments)?;
            }
            ExprKind::Record { name, fields } => {
                self.record_expression(code, id, name, fields)?;
            }
            ExprKind::Call {
                callee,
                arguments,
                style,
            } => self.call_expression(code, *callee, arguments, *style)?,
            ExprKind::Field { value, field } => {
                self.expr(code, *value)?;
                self.text(&super::last(field))?;
            }
            ExprKind::Not { operator, value } => {
                self.operator_decisions(code, *operator)?;
                self.expr(code, *value)?;
            }
            ExprKind::Binary {
                op,
                operator,
                left,
                right,
            } => {
                self.atom(Atom::Binary(*op))?;
                self.operator_decisions(code, *operator)?;
                self.expr(code, *left)?;
                self.expr(code, *right)?;
            }
            ExprKind::Pipe {
                op, left, right, ..
            } => {
                self.atom(Atom::Pipe(*op))?;
                self.expr(code, *left)?;
                self.expr(code, *right)?;
            }
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } => self.bind_expression(code, *pattern, *annotation, *value)?,
            ExprKind::With { key, value, body } => {
                self.text(&super::last(key))?;
                self.expr(code, *value)?;
                self.expr(code, *body)?;
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.expr(code, *condition)?;
                self.expr(code, *then_body)?;
                self.optional_expr(code, *else_body)?;
            }
            ExprKind::Arms(arms) => self.match_arms(code, arms)?,
        }
        Ok(())
    }
    /// The checker's type for an expression, its decision tables, and the
    /// cast written at it, if any.
    fn expression_types(
        &mut self,
        code: Syntax<'_>,
        typed: &typed::Typed,
        id: ExprId,
        span: Span,
    ) -> Result<(), Error> {
        self.boolean(typed.expr(id).is_some())?;
        if let Some(ty) = typed.expr(id) {
            self.checked_type(ty, code.home)?;
        }
        self.decisions(code.module, code.home, typed, span)?;
        if let Some(cast) = typed.casts.get(id.0).and_then(Option::as_ref) {
            self.boolean(true)?;
            self.atom(Atom::Cast(cast.row))?;
            self.checked_type(&cast.from, code.home)?;
            self.checked_type(&cast.to, code.home)?;
            if let Some(operation) = &cast.operation {
                self.selected_prototype(
                    code.module,
                    code.home,
                    &operation.selected,
                    &operation.meanings,
                    Some(&operation.ty),
                )?;
                self.checked_type(&operation.ty, code.home)?;
                self.count(operation.self_slot)?;
                for meaning in &operation.meanings {
                    self.checked_type(meaning, code.home)?;
                }
            }
        } else {
            self.boolean(false)?;
        }
        Ok(())
    }
    /// A name or selector: the target it resolves to, or its segments when
    /// resolution left it unresolved.
    fn name_expression(
        &mut self,
        code: Syntax<'_>,
        id: ExprId,
        name: &ast::Name,
    ) -> Result<(), Error> {
        if let Some(target) = code.resolved.expr(id) {
            self.target(code.module, code.home, target)?;
            if *target == Target::Word {
                for part in &name.segments {
                    self.text(part)?;
                }
            }
        } else {
            self.tag(0)?;
            self.count(name.segments.len())?;
            for part in &name.segments {
                self.text(part)?;
            }
        }
        Ok(())
    }
    /// The target a written head name resolves to, or its segments as
    /// written.
    fn written_target(
        &mut self,
        code: Syntax<'_>,
        target: Option<&Target>,
        name: &ast::Name,
    ) -> Result<(), Error> {
        if let Some(target) = target {
            self.target(code.module, code.home, target)?;
        } else {
            for part in &name.segments {
                self.text(part)?;
            }
        }
        Ok(())
    }
    /// Whether an optional expression is present, then the expression.
    fn optional_expr(
        &mut self,
        code: Syntax<'_>,
        id: Option<ExprId>,
    ) -> Result<(), Error> {
        self.boolean(id.is_some())?;
        if let Some(id) = id {
            self.expr(code, id)?;
        }
        Ok(())
    }
    /// The decision tables at an operator, when the code was checked.
    fn operator_decisions(
        &mut self,
        code: Syntax<'_>,
        operator: Span,
    ) -> Result<(), Error> {
        if let Some(typed) = code.typed {
            self.decisions(code.module, code.home, typed, operator)?;
        }
        Ok(())
    }
    fn instance_expression(
        &mut self,
        code: Syntax<'_>,
        id: ExprId,
        name: &ast::Name,
        arguments: &[TypeId],
    ) -> Result<(), Error> {
        self.written_target(code, code.resolved.expr(id), name)?;
        self.count(arguments.len())?;
        for id in arguments {
            self.syntax_type(code, *id)?;
        }
        Ok(())
    }
    fn record_expression(
        &mut self,
        code: Syntax<'_>,
        id: ExprId,
        name: &ast::Name,
        fields: &[ast::FieldValue],
    ) -> Result<(), Error> {
        self.written_target(code, code.resolved.expr(id), name)?;
        self.count(fields.len())?;
        for field in fields {
            self.text(&super::last(&field.name))?;
            self.expr(code, field.value)?;
        }
        Ok(())
    }
    /// A call: its style, its callee, then each argument, positional or a
    /// flag with an optional value.
    fn call_expression(
        &mut self,
        code: Syntax<'_>,
        callee: ExprId,
        arguments: &[ast::Argument],
        style: ast::CallStyle,
    ) -> Result<(), Error> {
        self.atom(Atom::Call(style))?;
        self.expr(code, callee)?;
        self.count(arguments.len())?;
        for argument in arguments {
            match &argument.kind {
                ast::ArgumentKind::Positional(id) => {
                    self.tag(0)?;
                    self.expr(code, *id)?;
                }
                ast::ArgumentKind::Flag { name, value } => {
                    self.tag(1)?;
                    self.text(name)?;
                    self.optional_expr(code, *value)?;
                }
            }
        }
        Ok(())
    }
    fn bind_expression(
        &mut self,
        code: Syntax<'_>,
        pattern: PatternId,
        annotation: Option<TypeId>,
        value: ExprId,
    ) -> Result<(), Error> {
        self.pattern(code, pattern)?;
        self.boolean(annotation.is_some())?;
        if let Some(id) = annotation {
            self.syntax_type(code, id)?;
        }
        self.expr(code, value)
    }
    /// Match arms: each arm's patterns, its optional guard, its body.
    fn match_arms(
        &mut self,
        code: Syntax<'_>,
        arms: &[ast::Arm],
    ) -> Result<(), Error> {
        self.count(arms.len())?;
        for arm in arms {
            self.count(arm.patterns.len())?;
            for id in &arm.patterns {
                self.pattern(code, *id)?;
            }
            self.optional_expr(code, arm.guard)?;
            self.expr(code, arm.body)?;
        }
        Ok(())
    }
    fn pattern(
        &mut self,
        code: Syntax<'_>,
        id: PatternId,
    ) -> Result<(), Error> {
        let p = code
            .module
            .pattern(id)
            .ok_or_else(|| invalid(0, code.module.span))?;
        if let Some(typed) = code.typed {
            self.pattern_types(code, typed, id, p.span)?;
        }
        match &p.kind {
            PatternKind::Wildcard => self.tag(30)?,
            PatternKind::Name(name) => {
                self.tag(31)?;
                let index = self.local(name.span);
                self.count(index)?;
            }
            PatternKind::Literal(literal) => {
                self.tag(32)?;
                self.atom(Atom::Literal(literal.clone()))?;
            }
            PatternKind::Constructor { name, payload } => {
                self.tag(33)?;
                self.written_target(code, code.resolved.pattern(id), name)?;
                self.pattern(code, *payload)?;
            }
            PatternKind::Default { name, value } => {
                self.tag(34)?;
                self.expr(code, *value)?;
                let index = self.local(name.span);
                self.count(index)?;
            }
            PatternKind::Group(id) => {
                self.tag(35)?;
                self.pattern(code, *id)?;
            }
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                self.tag(if matches!(p.kind, PatternKind::Tuple(_)) {
                    36
                } else {
                    37
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.pattern(code, *id)?;
                }
            }
            PatternKind::Outcome { good, payload } => {
                self.tag(38)?;
                self.boolean(*good)?;
                self.boolean(payload.is_some())?;
                if let Some(id) = payload {
                    self.pattern(code, *id)?;
                }
            }
            PatternKind::Record { name, fields, rest } => {
                self.tag(39)?;
                self.written_target(code, code.resolved.pattern(id), name)?;
                self.boolean(rest.is_some())?;
                self.count(fields.len())?;
                for field in fields {
                    self.text(&super::last(&field.name))?;
                    self.boolean(field.pattern.is_some())?;
                    if let Some(id) = field.pattern {
                        self.pattern(code, id)?;
                    } else {
                        let index = self.local(field.name.span);
                        self.count(index)?;
                    }
                }
            }
        }
        Ok(())
    }
    /// The checker's type for a pattern, its decision tables, and the
    /// equality it compares with, if any.
    fn pattern_types(
        &mut self,
        code: Syntax<'_>,
        typed: &typed::Typed,
        id: PatternId,
        span: Span,
    ) -> Result<(), Error> {
        self.boolean(typed.pattern(id).is_some())?;
        if let Some(ty) = typed.pattern(id) {
            self.checked_type(ty, code.home)?;
        }
        self.decisions(code.module, code.home, typed, span)?;
        self.boolean(typed.pattern_equals.contains_key(&id.0))?;
        if let Some(comparison) = typed.pattern_equals.get(&id.0) {
            self.selected_prototype(
                code.module,
                code.home,
                &comparison.selected,
                &comparison.meanings,
                Some(&comparison.ty),
            )?;
            self.checked_type(&comparison.ty, code.home)?;
            self.count(comparison.self_slot)?;
            self.count(comparison.meanings.len())?;
            for ty in &comparison.meanings {
                self.checked_type(ty, code.home)?;
            }
        }
        Ok(())
    }
    /// The index of the local bound at a site, numbering a new local in
    /// order of first sight.
    fn local(&mut self, site: Span) -> usize {
        let next = self.locals.len();
        *self.locals.entry(site).or_insert(next)
    }
    fn syntax_type(
        &mut self,
        code: Syntax<'_>,
        id: TypeId,
    ) -> Result<(), Error> {
        let Syntax { module, home, .. } = code;
        let ty = module.ty(id).ok_or_else(|| invalid(0, module.span))?;
        match &ty.kind {
            TypeKind::Unit => self.tag(40)?,
            TypeKind::Named { name, arguments } => {
                self.tag(41)?;
                self.written_target(code, code.resolved.ty(id), name)?;
                self.count(arguments.len())?;
                for id in arguments {
                    self.syntax_type(code, *id)?;
                }
            }
            TypeKind::Number(number) => {
                self.tag(42)?;
                self.source_type(&Type::Number(number.clone()))?;
            }
            TypeKind::Sum(ids)
            | TypeKind::Tuple(ids)
            | TypeKind::Either(ids)
            | TypeKind::Both(ids) => {
                self.tag(match ty.kind {
                    TypeKind::Sum(_) => 43,
                    TypeKind::Tuple(_) => 44,
                    TypeKind::Either(_) => 45,
                    _ => 46,
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.syntax_type(code, *id)?;
                }
            }
            TypeKind::Not(id) => {
                self.tag(47)?;
                self.syntax_type(code, *id)?;
            }
            TypeKind::Array { element, length } => {
                self.tag(48)?;
                self.syntax_type(code, *element)?;
                self.syntax_type(code, *length)?;
            }
            TypeKind::Function { parameter, result } => {
                self.tag(49)?;
                self.syntax_type(code, *parameter)?;
                self.syntax_type(code, *result)?;
            }
            TypeKind::Qualified { constraints, ty } => {
                self.tag(50)?;
                self.count(constraints.len())?;
                for constraint in constraints {
                    match &constraint.kind {
                        ast::ConstraintKind::Named { class, variable } => {
                            self.tag(0)?;
                            self.syntax_type(code, *class)?;
                            self.target(
                                module,
                                home,
                                &Target::Variable(super::last(variable)),
                            )?;
                        }
                        ast::ConstraintKind::Member { member, ty } => {
                            self.tag(1)?;
                            self.target(
                                module,
                                home,
                                &Target::Variable(
                                    member
                                        .segments
                                        .first()
                                        .cloned()
                                        .unwrap_or_default(),
                                ),
                            )?;
                            for part in member.segments.iter().skip(1) {
                                self.text(part)?;
                            }
                            self.syntax_type(code, *ty)?;
                        }
                    }
                }
                self.syntax_type(code, *ty)?;
            }
            TypeKind::Labeled { name, ty, default } => {
                self.tag(51)?;
                self.text(&super::last(name))?;
                self.syntax_type(code, *ty)?;
                self.boolean(default.is_some())?;
                if let Some(id) = default {
                    self.expr(
                        Syntax {
                            typed: None,
                            ..code
                        },
                        *id,
                    )?;
                }
            }
        }
        Ok(())
    }
}

/// The tag that opens an expression's atoms, one per kind.
const fn expression_tag(kind: &ExprKind) -> u8 {
    match kind {
        ExprKind::Literal(_) => 1,
        ExprKind::Name(_) => 2,
        ExprKind::Selector(_) => 3,
        ExprKind::Word(_) => 4,
        ExprKind::Path(_) => 5,
        ExprKind::Group(_) => 6,
        ExprKind::Tuple(_) => 7,
        ExprKind::List(_) => 8,
        ExprKind::Block(_) => 9,
        ExprKind::Outcome { .. } => 10,
        ExprKind::Instance { .. } => 11,
        ExprKind::Record { .. } => 12,
        ExprKind::Call { .. } => 13,
        ExprKind::Field { .. } => 14,
        ExprKind::Not { .. } => 15,
        ExprKind::Binary { .. } => 16,
        ExprKind::Pipe { .. } => 17,
        ExprKind::Bind { .. } => 18,
        ExprKind::With { .. } => 19,
        ExprKind::If { .. } => 20,
        ExprKind::Arms(_) => 21,
    }
}
