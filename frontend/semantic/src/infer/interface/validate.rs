//! Validating a module's arenas: every id in range, every `use` name well
//! formed, charged before it is read.
use super::{cost::charge_module, invalid};
use crate::{
    ast::{
        self, Entry, ExprId, ExprKind, ItemKind, PatternId, PatternKind,
        TypeId, TypeKind,
    },
    meter::declarations::{DeclarationMeter, Error},
};

pub(super) fn validate(
    module: &ast::Module,
    index: usize,
    meter: &mut DeclarationMeter,
) -> Result<(), Error> {
    meter.nodes(
        module.expressions.len()
            + module.patterns.len()
            + module.types.len()
            + module.entries.len(),
    )?;
    charge_module(module, meter).map_err(|error| match error {
        Error::InvalidContract { site, .. } => invalid(index, site),
        other => other,
    })?;
    if !module.malformed.is_empty() || !module.errors.is_empty() {
        return Err(invalid(index, module.span));
    }
    meter.work(module.span.end as u64)?;
    let ids = ModuleIds { module, index };
    meter.work(module.expressions.len() as u64)?;
    for expression in &module.expressions {
        ids.expression_ids(expression, meter)?;
    }
    meter.work(module.patterns.len() as u64)?;
    for p in &module.patterns {
        ids.pattern_ids(p, meter)?;
    }
    meter.work(module.types.len() as u64)?;
    for t in &module.types {
        ids.type_ids(t, meter)?;
    }
    meter.work(module.entries.len() as u64)?;
    for entry in &module.entries {
        ids.entry_ids(entry, meter)?;
    }
    Ok(())
}

/// The module whose ids are checked against its own arenas, and the
/// index its refusals name.
struct ModuleIds<'a> {
    module: &'a ast::Module,
    index: usize,
}

impl ModuleIds<'_> {
    /// The expression id is in its arena, else the module's refusal.
    fn expr(&self, id: ExprId) -> Result<(), Error> {
        self.module
            .expr(id)
            .map(|_| ())
            .ok_or_else(|| invalid(self.index, self.module.span))
    }

    /// The pattern id is in its arena, else the module's refusal.
    fn pattern(&self, id: PatternId) -> Result<(), Error> {
        self.module
            .pattern(id)
            .map(|_| ())
            .ok_or_else(|| invalid(self.index, self.module.span))
    }

    /// The type id is in its arena, else the module's refusal.
    fn ty(&self, id: TypeId) -> Result<(), Error> {
        self.module
            .ty(id)
            .map(|_| ())
            .ok_or_else(|| invalid(self.index, self.module.span))
    }

    /// The ids one expression holds, each list charged before it is read.
    fn expression_ids(
        &self,
        expression: &ast::Expr,
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        match &expression.kind {
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids) => {
                meter.work(ids.len() as u64)?;
                for id in ids {
                    self.expr(*id)?;
                }
            }
            ExprKind::Outcome {
                payload: Some(id), ..
            } => {
                self.expr(*id)?;
            }
            ExprKind::Instance { arguments, .. } => {
                meter.work(arguments.len() as u64)?;
                for id in arguments {
                    self.ty(*id)?;
                }
            }
            ExprKind::Record { fields, .. } => {
                meter.work(fields.len() as u64)?;
                for field in fields {
                    self.expr(field.value)?;
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => {
                self.expr(*callee)?;
                meter.work(arguments.len() as u64)?;
                for arg in arguments {
                    match arg.kind {
                        ast::ArgumentKind::Positional(id)
                        | ast::ArgumentKind::Flag {
                            value: Some(id), ..
                        } => self.expr(id)?,
                        ast::ArgumentKind::Flag { .. } => {}
                    }
                }
            }
            ExprKind::Field { value, .. } | ExprKind::Not { value, .. } => {
                self.expr(*value)?;
            }
            ExprKind::Binary { left, right, .. }
            | ExprKind::Pipe { left, right, .. } => {
                self.expr(*left)?;
                self.expr(*right)?;
            }
            ExprKind::Bind {
                pattern: p,
                annotation,
                value,
                ..
            } => {
                self.pattern(*p)?;
                if let Some(id) = annotation {
                    self.ty(*id)?;
                }
                self.expr(*value)?;
            }
            ExprKind::With { value, body, .. } => {
                self.expr(*value)?;
                self.expr(*body)?;
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                self.expr(*condition)?;
                self.expr(*then_body)?;
                if let Some(id) = else_body {
                    self.expr(*id)?;
                }
            }
            ExprKind::Arms(arms) => {
                meter.work(arms.len() as u64)?;
                for arm in arms {
                    self.arm_ids(arm, meter)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The ids one pattern holds, each list charged before it is read.
    fn pattern_ids(
        &self,
        pattern: &ast::Pattern,
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        match &pattern.kind {
            PatternKind::Constructor { payload, .. }
            | PatternKind::Group(payload) => self.pattern(*payload)?,
            PatternKind::Default { value, .. } => self.expr(*value)?,
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                meter.work(ids.len() as u64)?;
                for id in ids {
                    self.pattern(*id)?;
                }
            }
            PatternKind::Outcome {
                payload: Some(id), ..
            } => self.pattern(*id)?,
            PatternKind::Record { fields, .. } => {
                meter.work(fields.len() as u64)?;
                for field in fields {
                    if let Some(id) = field.pattern {
                        self.pattern(id)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The ids one written type holds, each list charged before it is
    /// read.
    fn type_ids(
        &self,
        ty: &ast::Type,
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        match &ty.kind {
            TypeKind::Named { arguments, .. }
            | TypeKind::Sum(arguments)
            | TypeKind::Tuple(arguments)
            | TypeKind::Both(arguments)
            | TypeKind::Either(arguments) => {
                meter.work(arguments.len() as u64)?;
                for id in arguments {
                    self.ty(*id)?;
                }
            }
            TypeKind::Array { element, length } => {
                self.ty(*element)?;
                self.ty(*length)?;
            }
            TypeKind::Not(id) => self.ty(*id)?,
            TypeKind::Function { parameter, result } => {
                self.ty(*parameter)?;
                self.ty(*result)?;
            }
            TypeKind::Qualified {
                constraints,
                ty: id,
            } => {
                self.ty(*id)?;
                meter.work(constraints.len() as u64)?;
                for c in constraints {
                    match c.kind {
                        ast::ConstraintKind::Named { class, .. } => {
                            self.ty(class)?;
                        }
                        ast::ConstraintKind::Member { ty: id, .. } => {
                            self.ty(id)?;
                        }
                    }
                }
            }
            TypeKind::Labeled {
                ty: id, default, ..
            } => {
                self.ty(*id)?;
                if let Some(id) = default {
                    self.expr(*id)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// One entry: a line's expression, a `use`'s names, a `declare`'s
    /// type, or a type or impl item's ids.
    fn entry_ids(
        &self,
        entry: &Entry,
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        match entry {
            Entry::Line(id) => self.expr(*id)?,
            Entry::Item(item) => match &item.kind {
                ItemKind::Use { names } => {
                    meter.work(names.len() as u64)?;
                    for name in names {
                        if name.segments.is_empty()
                            || name.parts.len() != name.segments.len()
                        {
                            return Err(invalid(self.index, item.span));
                        }
                    }
                }
                ItemKind::Declare { ty: id, .. } => self.ty(*id)?,
                ItemKind::Type {
                    parameters,
                    base,
                    members,
                    limits,
                    ..
                } => {
                    self.type_item_ids(
                        parameters,
                        *base,
                        members.as_deref(),
                        limits,
                        meter,
                    )?;
                }
                ItemKind::Impl {
                    target,
                    claim,
                    members,
                } => {
                    self.impl_item_ids(*target, *claim, members, meter)?;
                }
            },
        }
        Ok(())
    }

    /// A type item's parameter bounds and defaults, base, members and
    /// limits, each list charged before it is read.
    fn type_item_ids(
        &self,
        parameters: &[ast::TypeParameter],
        base: Option<TypeId>,
        members: Option<&[ast::Member]>,
        limits: &[ast::Limit],
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        meter.work(parameters.len() as u64)?;
        for p in parameters {
            if let Some(id) = p.bound {
                self.ty(id)?;
            }
            if let Some(id) = p.default {
                self.ty(id)?;
            }
        }
        if let Some(id) = base {
            self.ty(id)?;
        }
        meter.work(members.map_or(0, <[ast::Member]>::len) as u64)?;
        for member in members.into_iter().flatten() {
            match member {
                ast::Member::Field(field) => self.field_ids(field)?,
                ast::Member::Constructor { fields, .. } => {
                    meter.work(fields.len() as u64)?;
                    for field in fields {
                        self.field_ids(field)?;
                    }
                }
            }
        }
        meter.work(limits.len() as u64)?;
        for limit in limits {
            match limit {
                ast::Limit::Test(id) => self.expr(*id)?,
                ast::Limit::Member { ty: id, .. } => self.ty(*id)?,
            }
        }
        Ok(())
    }

    /// An impl's target, claim and members, the members charged before
    /// they are read.
    fn impl_item_ids(
        &self,
        target: TypeId,
        claim: Option<TypeId>,
        members: &[ast::ImplMember],
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        self.ty(target)?;
        if let Some(id) = claim {
            self.ty(id)?;
        }
        meter.work(members.len() as u64)?;
        for member in members {
            match member {
                ast::ImplMember::Named {
                    annotation, value, ..
                } => {
                    if let Some(id) = annotation {
                        self.ty(*id)?;
                    }
                    if let Some(id) = value {
                        self.expr(*id)?;
                    }
                }
                ast::ImplMember::Constructor { arm, .. } => {
                    self.arm_ids(arm, meter)?;
                }
            }
        }
        Ok(())
    }

    /// An arm's patterns, charged before they are read, then its guard
    /// and body.
    fn arm_ids(
        &self,
        arm: &ast::Arm,
        meter: &mut DeclarationMeter,
    ) -> Result<(), Error> {
        meter.work(arm.patterns.len() as u64)?;
        for id in &arm.patterns {
            self.pattern(*id)?;
        }
        if let Some(id) = arm.guard {
            self.expr(id)?;
        }
        self.expr(arm.body)?;
        Ok(())
    }

    /// A field's type and default.
    fn field_ids(&self, field: &ast::Field) -> Result<(), Error> {
        self.ty(field.ty)?;
        if let Some(id) = field.default {
            self.expr(id)?;
        }
        Ok(())
    }
}
