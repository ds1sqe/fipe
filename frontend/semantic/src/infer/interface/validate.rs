//! Validating a module's arenas: every id in range, every `use` name well
//! formed, charged before it is read.
use super::{cost::charge_module, invalid};
use crate::{
    ast::{
        self, Entry, ExprId, ExprKind, ItemKind, PatternId, PatternKind,
        TypeId, TypeKind,
    },
    meter::interface::{Error, InterfaceMeter},
};
use alloc::vec::Vec;

#[expect(
    clippy::too_many_lines,
    reason = "one structural walk over every arena of a module"
)]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
pub(super) fn validate(
    module: &ast::Module,
    index: usize,
    meter: &mut InterfaceMeter,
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
    let expr = |id: ExprId| {
        module
            .expr(id)
            .map(|_| ())
            .ok_or_else(|| invalid(index, module.span))
    };
    let pattern = |id: PatternId| {
        module
            .pattern(id)
            .map(|_| ())
            .ok_or_else(|| invalid(index, module.span))
    };
    let ty = |id: TypeId| {
        module
            .ty(id)
            .map(|_| ())
            .ok_or_else(|| invalid(index, module.span))
    };
    meter.work(module.expressions.len() as u64)?;
    for expression in &module.expressions {
        match &expression.kind {
            ExprKind::Group(ids)
            | ExprKind::Block(ids)
            | ExprKind::Tuple(ids)
            | ExprKind::List(ids) => {
                meter.work(ids.len() as u64)?;
                for id in ids {
                    expr(*id)?;
                }
            }
            ExprKind::Outcome {
                payload: Some(id), ..
            } => {
                expr(*id)?;
            }
            ExprKind::Instance { arguments, .. } => {
                meter.work(arguments.len() as u64)?;
                for id in arguments {
                    ty(*id)?;
                }
            }
            ExprKind::Record { fields, .. } => {
                meter.work(fields.len() as u64)?;
                for field in fields {
                    expr(field.value)?;
                }
            }
            ExprKind::Call {
                callee, arguments, ..
            } => {
                expr(*callee)?;
                meter.work(arguments.len() as u64)?;
                for arg in arguments {
                    match arg.kind {
                        ast::ArgumentKind::Positional(id)
                        | ast::ArgumentKind::Flag {
                            value: Some(id), ..
                        } => expr(id)?,
                        ast::ArgumentKind::Flag { .. } => {}
                    }
                }
            }
            ExprKind::Field { value, .. } | ExprKind::Not { value, .. } => {
                expr(*value)?;
            }
            ExprKind::Binary { left, right, .. }
            | ExprKind::Pipe { left, right, .. } => {
                expr(*left)?;
                expr(*right)?;
            }
            ExprKind::Bind {
                pattern: p,
                annotation,
                value,
                ..
            } => {
                pattern(*p)?;
                if let Some(id) = annotation {
                    ty(*id)?;
                }
                expr(*value)?;
            }
            ExprKind::With { value, body, .. } => {
                expr(*value)?;
                expr(*body)?;
            }
            ExprKind::If {
                condition,
                then_body,
                else_body,
            } => {
                expr(*condition)?;
                expr(*then_body)?;
                if let Some(id) = else_body {
                    expr(*id)?;
                }
            }
            ExprKind::Arms(arms) => {
                meter.work(arms.len() as u64)?;
                for arm in arms {
                    meter.work(arm.patterns.len() as u64)?;
                    for id in &arm.patterns {
                        pattern(*id)?;
                    }
                    if let Some(id) = arm.guard {
                        expr(id)?;
                    }
                    expr(arm.body)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.patterns.len() as u64)?;
    for p in &module.patterns {
        match &p.kind {
            PatternKind::Constructor { payload, .. }
            | PatternKind::Group(payload) => pattern(*payload)?,
            PatternKind::Default { value, .. } => expr(*value)?,
            PatternKind::Tuple(ids) | PatternKind::List(ids) => {
                meter.work(ids.len() as u64)?;
                for id in ids {
                    pattern(*id)?;
                }
            }
            PatternKind::Outcome {
                payload: Some(id), ..
            } => pattern(*id)?,
            PatternKind::Record { fields, .. } => {
                meter.work(fields.len() as u64)?;
                for field in fields {
                    if let Some(id) = field.pattern {
                        pattern(id)?;
                    }
                }
            }
            _ => {}
        }
    }
    meter.work(module.types.len() as u64)?;
    for t in &module.types {
        match &t.kind {
            TypeKind::Named { arguments, .. }
            | TypeKind::Sum(arguments)
            | TypeKind::Tuple(arguments)
            | TypeKind::Both(arguments)
            | TypeKind::Either(arguments) => {
                meter.work(arguments.len() as u64)?;
                for id in arguments {
                    ty(*id)?;
                }
            }
            TypeKind::Array { element, length } => {
                ty(*element)?;
                ty(*length)?;
            }
            TypeKind::Not(id) => ty(*id)?,
            TypeKind::Function { parameter, result } => {
                ty(*parameter)?;
                ty(*result)?;
            }
            TypeKind::Qualified {
                constraints,
                ty: id,
            } => {
                ty(*id)?;
                meter.work(constraints.len() as u64)?;
                for c in constraints {
                    match c.kind {
                        ast::ConstraintKind::Named { class, .. } => ty(class)?,
                        ast::ConstraintKind::Member { ty: id, .. } => ty(id)?,
                    }
                }
            }
            TypeKind::Labeled {
                ty: id, default, ..
            } => {
                ty(*id)?;
                if let Some(id) = default {
                    expr(*id)?;
                }
            }
            _ => {}
        }
    }
    meter.work(module.entries.len() as u64)?;
    for entry in &module.entries {
        match entry {
            Entry::Line(id) => expr(*id)?,
            Entry::Item(item) => match &item.kind {
                ItemKind::Use { names } => {
                    meter.work(names.len() as u64)?;
                    for name in names {
                        if name.segments.is_empty()
                            || name.parts.len() != name.segments.len()
                        {
                            return Err(invalid(index, item.span));
                        }
                    }
                }
                ItemKind::Declare { ty: id, .. } => ty(*id)?,
                ItemKind::Type {
                    parameters,
                    base,
                    members,
                    limits,
                    ..
                } => {
                    meter.work(parameters.len() as u64)?;
                    for p in parameters {
                        if let Some(id) = p.bound {
                            ty(id)?;
                        }
                        if let Some(id) = p.default {
                            ty(id)?;
                        }
                    }
                    if let Some(id) = base {
                        ty(*id)?;
                    }
                    meter.work(members.as_ref().map_or(0, Vec::len) as u64)?;
                    for member in members.iter().flatten() {
                        match member {
                            ast::Member::Field(field) => {
                                ty(field.ty)?;
                                if let Some(id) = field.default {
                                    expr(id)?;
                                }
                            }
                            ast::Member::Constructor { fields, .. } => {
                                meter.work(fields.len() as u64)?;
                                for field in fields {
                                    ty(field.ty)?;
                                    if let Some(id) = field.default {
                                        expr(id)?;
                                    }
                                }
                            }
                        }
                    }
                    meter.work(limits.len() as u64)?;
                    for limit in limits {
                        match limit {
                            ast::Limit::Test(id) => expr(*id)?,
                            ast::Limit::Member { ty: id, .. } => ty(*id)?,
                        }
                    }
                }
                ItemKind::Impl {
                    target,
                    claim,
                    members,
                } => {
                    ty(*target)?;
                    if let Some(id) = claim {
                        ty(*id)?;
                    }
                    meter.work(members.len() as u64)?;
                    for member in members {
                        match member {
                            ast::ImplMember::Named {
                                annotation,
                                value,
                                ..
                            } => {
                                if let Some(id) = annotation {
                                    ty(*id)?;
                                }
                                if let Some(id) = value {
                                    expr(*id)?;
                                }
                            }
                            ast::ImplMember::Constructor { arm, .. } => {
                                meter.work(arm.patterns.len() as u64)?;
                                for id in &arm.patterns {
                                    pattern(*id)?;
                                }
                                if let Some(id) = arm.guard {
                                    expr(id)?;
                                }
                                expr(arm.body)?;
                            }
                        }
                    }
                }
            },
        }
    }
    Ok(())
}
