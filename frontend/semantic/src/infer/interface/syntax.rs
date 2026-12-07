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
    typed,
    types::{Type, Var},
};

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
    #[expect(clippy::too_many_lines, reason = "one arm per expression kind")]
    pub(super) fn expr(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        resolved: &Resolved,
        typed: Option<&typed::Typed>,
        id: ExprId,
    ) -> Result<(), Error> {
        self.meter.work(1)?;
        let expression =
            module.expr(id).ok_or_else(|| invalid(0, module.span))?;
        if let Some(typed) = typed {
            self.boolean(typed.expr(id).is_some())?;
            if let Some(ty) = typed.expr(id) {
                self.checked_type(ty, home)?;
            }
            self.decisions(module, home, typed, expression.span)?;
            if let Some(cast) = typed.casts.get(id.0).and_then(Option::as_ref) {
                self.boolean(true)?;
                self.atom(Atom::Cast(cast.row))?;
                self.checked_type(&cast.from, home)?;
                self.checked_type(&cast.to, home)?;
                if let Some(operation) = &cast.operation {
                    self.selected_prototype(
                        module,
                        home,
                        &operation.selected,
                        &operation.meanings,
                        Some(&operation.ty),
                    )?;
                    self.checked_type(&operation.ty, home)?;
                    self.count(operation.self_slot)?;
                    for meaning in &operation.meanings {
                        self.checked_type(meaning, home)?;
                    }
                }
            } else {
                self.boolean(false)?;
            }
        }
        match &expression.kind {
            ExprKind::Literal(literal) => {
                self.tag(1)?;
                self.atom(Atom::Literal(literal.clone()))?;
            }
            ExprKind::Name(name) | ExprKind::Selector(name) => {
                self.tag(if matches!(expression.kind, ExprKind::Name(_)) {
                    2
                } else {
                    3
                })?;
                if let Some(target) = resolved.expr(id) {
                    self.target(module, home, target)?;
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
            }
            ExprKind::Word(word) | ExprKind::Path(word) => {
                self.tag(if matches!(expression.kind, ExprKind::Word(_)) {
                    4
                } else {
                    5
                })?;
                self.text(word)?;
            }
            ExprKind::Group(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids)
            | ExprKind::Block(ids) => {
                self.tag(match expression.kind {
                    ExprKind::Group(_) => 6,
                    ExprKind::Tuple(_) => 7,
                    ExprKind::List(_) => 8,
                    _ => 9,
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.expr(module, home, resolved, typed, *id)?;
                }
            }
            ExprKind::Outcome { good, payload } => {
                self.tag(10)?;
                self.boolean(*good)?;
                self.boolean(payload.is_some())?;
                if let Some(id) = payload {
                    self.expr(module, home, resolved, typed, *id)?;
                }
            }
            ExprKind::Instance { name, arguments } => {
                self.tag(11)?;
                if let Some(target) = resolved.expr(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.count(arguments.len())?;
                for id in arguments {
                    self.syntax_type(module, home, resolved, *id)?;
                }
            }
            ExprKind::Record { name, fields } => {
                self.tag(12)?;
                if let Some(target) = resolved.expr(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.count(fields.len())?;
                for field in fields {
                    self.text(&super::last(&field.name))?;
                    self.expr(module, home, resolved, typed, field.value)?;
                }
            }
            ExprKind::Call {
                callee,
                arguments,
                style,
            } => {
                self.tag(13)?;
                self.atom(Atom::Call(*style))?;
                self.expr(module, home, resolved, typed, *callee)?;
                self.count(arguments.len())?;
                for argument in arguments {
                    match &argument.kind {
                        ast::ArgumentKind::Positional(id) => {
                            self.tag(0)?;
                            self.expr(module, home, resolved, typed, *id)?;
                        }
                        ast::ArgumentKind::Flag { name, value } => {
                            self.tag(1)?;
                            self.text(name)?;
                            self.boolean(value.is_some())?;
                            if let Some(id) = value {
                                self.expr(module, home, resolved, typed, *id)?;
                            }
                        }
                    }
                }
            }
            ExprKind::Field { value, field } => {
                self.tag(14)?;
                self.expr(module, home, resolved, typed, *value)?;
                self.text(&super::last(field))?;
            }
            ExprKind::Not { operator, value } => {
                self.tag(15)?;
                if let Some(typed) = typed {
                    self.decisions(module, home, typed, *operator)?;
                }
                self.expr(module, home, resolved, typed, *value)?;
            }
            ExprKind::Binary {
                op,
                operator,
                left,
                right,
            } => {
                self.tag(16)?;
                self.atom(Atom::Binary(*op))?;
                if let Some(typed) = typed {
                    self.decisions(module, home, typed, *operator)?;
                }
                self.expr(module, home, resolved, typed, *left)?;
                self.expr(module, home, resolved, typed, *right)?;
            }
            ExprKind::Pipe {
                op, left, right, ..
            } => {
                self.tag(17)?;
                self.atom(Atom::Pipe(*op))?;
                self.expr(module, home, resolved, typed, *left)?;
                self.expr(module, home, resolved, typed, *right)?;
            }
            ExprKind::Bind {
                pattern,
                annotation,
                value,
                ..
            } => {
                self.tag(18)?;
                self.pattern(module, home, resolved, typed, *pattern)?;
                self.boolean(annotation.is_some())?;
                if let Some(id) = annotation {
                    self.syntax_type(module, home, resolved, *id)?;
                }
                self.expr(module, home, resolved, typed, *value)?;
            }
            ExprKind::With { key, value, body } => {
                self.tag(19)?;
                self.text(&super::last(key))?;
                self.expr(module, home, resolved, typed, *value)?;
                self.expr(module, home, resolved, typed, *body)?;
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.tag(20)?;
                self.expr(module, home, resolved, typed, *condition)?;
                self.expr(module, home, resolved, typed, *then_body)?;
                self.boolean(else_body.is_some())?;
                if let Some(id) = else_body {
                    self.expr(module, home, resolved, typed, *id)?;
                }
            }
            ExprKind::Arms(arms) => {
                self.tag(21)?;
                self.count(arms.len())?;
                for arm in arms {
                    self.count(arm.patterns.len())?;
                    for id in &arm.patterns {
                        self.pattern(module, home, resolved, typed, *id)?;
                    }
                    self.boolean(arm.guard.is_some())?;
                    if let Some(id) = arm.guard {
                        self.expr(module, home, resolved, typed, id)?;
                    }
                    self.expr(module, home, resolved, typed, arm.body)?;
                }
            }
        }
        Ok(())
    }
    #[expect(clippy::too_many_lines, reason = "one arm per pattern kind")]
    fn pattern(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        resolved: &Resolved,
        typed: Option<&typed::Typed>,
        id: PatternId,
    ) -> Result<(), Error> {
        let p = module.pattern(id).ok_or_else(|| invalid(0, module.span))?;
        if let Some(typed) = typed {
            self.boolean(typed.pattern(id).is_some())?;
            if let Some(ty) = typed.pattern(id) {
                self.checked_type(ty, home)?;
            }
            self.decisions(module, home, typed, p.span)?;
            self.boolean(typed.pattern_equals.contains_key(&id.0))?;
            if let Some(comparison) = typed.pattern_equals.get(&id.0) {
                self.selected_prototype(
                    module,
                    home,
                    &comparison.selected,
                    &comparison.meanings,
                    Some(&comparison.ty),
                )?;
                self.checked_type(&comparison.ty, home)?;
                self.count(comparison.self_slot)?;
                self.count(comparison.meanings.len())?;
                for ty in &comparison.meanings {
                    self.checked_type(ty, home)?;
                }
            }
        }
        match &p.kind {
            PatternKind::Wildcard => self.tag(30)?,
            PatternKind::Name(name) => {
                self.tag(31)?;
                let next = self.locals.len();
                let index = *self.locals.entry(name.span).or_insert(next);
                self.count(index)?;
            }
            PatternKind::Literal(literal) => {
                self.tag(32)?;
                self.atom(Atom::Literal(literal.clone()))?;
            }
            PatternKind::Constructor { name, payload } => {
                self.tag(33)?;
                if let Some(target) = resolved.pattern(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.pattern(module, home, resolved, typed, *payload)?;
            }
            PatternKind::Default { name, value } => {
                self.tag(34)?;
                self.expr(module, home, resolved, typed, *value)?;
                let next = self.locals.len();
                let index = *self.locals.entry(name.span).or_insert(next);
                self.count(index)?;
            }
            PatternKind::Group(id) => {
                self.tag(35)?;
                self.pattern(module, home, resolved, typed, *id)?;
            }
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                self.tag(if matches!(p.kind, PatternKind::Tuple(_)) {
                    36
                } else {
                    37
                })?;
                self.count(ids.len())?;
                for id in ids {
                    self.pattern(module, home, resolved, typed, *id)?;
                }
            }
            PatternKind::Outcome { good, payload } => {
                self.tag(38)?;
                self.boolean(*good)?;
                self.boolean(payload.is_some())?;
                if let Some(id) = payload {
                    self.pattern(module, home, resolved, typed, *id)?;
                }
            }
            PatternKind::Record { name, fields, rest } => {
                self.tag(39)?;
                if let Some(target) = resolved.pattern(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.boolean(rest.is_some())?;
                self.count(fields.len())?;
                for field in fields {
                    self.text(&super::last(&field.name))?;
                    self.boolean(field.pattern.is_some())?;
                    if let Some(id) = field.pattern {
                        self.pattern(module, home, resolved, typed, id)?;
                    } else {
                        let next = self.locals.len();
                        let index =
                            *self.locals.entry(field.name.span).or_insert(next);
                        self.count(index)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn syntax_type(
        &mut self,
        module: &ast::Module,
        home: &Origin,
        resolved: &Resolved,
        id: TypeId,
    ) -> Result<(), Error> {
        let ty = module.ty(id).ok_or_else(|| invalid(0, module.span))?;
        match &ty.kind {
            TypeKind::Unit => self.tag(40)?,
            TypeKind::Named { name, arguments } => {
                self.tag(41)?;
                if let Some(target) = resolved.ty(id) {
                    self.target(module, home, target)?;
                } else {
                    for part in &name.segments {
                        self.text(part)?;
                    }
                }
                self.count(arguments.len())?;
                for id in arguments {
                    self.syntax_type(module, home, resolved, *id)?;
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
                    self.syntax_type(module, home, resolved, *id)?;
                }
            }
            TypeKind::Not(id) => {
                self.tag(47)?;
                self.syntax_type(module, home, resolved, *id)?;
            }
            TypeKind::Array { element, length } => {
                self.tag(48)?;
                self.syntax_type(module, home, resolved, *element)?;
                self.syntax_type(module, home, resolved, *length)?;
            }
            TypeKind::Function { parameter, result } => {
                self.tag(49)?;
                self.syntax_type(module, home, resolved, *parameter)?;
                self.syntax_type(module, home, resolved, *result)?;
            }
            TypeKind::Qualified { constraints, ty } => {
                self.tag(50)?;
                self.count(constraints.len())?;
                for constraint in constraints {
                    match &constraint.kind {
                        ast::ConstraintKind::Named { class, variable } => {
                            self.tag(0)?;
                            self.syntax_type(module, home, resolved, *class)?;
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
                            self.syntax_type(module, home, resolved, *ty)?;
                        }
                    }
                }
                self.syntax_type(module, home, resolved, *ty)?;
            }
            TypeKind::Labeled { name, ty, default } => {
                self.tag(51)?;
                self.text(&super::last(name))?;
                self.syntax_type(module, home, resolved, *ty)?;
                self.boolean(default.is_some())?;
                if let Some(id) = default {
                    self.expr(module, home, resolved, None, *id)?;
                }
            }
        }
        Ok(())
    }
}
