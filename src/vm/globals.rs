//! The globals a step reads, so an unset one no line stores is computed
//! before the step runs.
use crate::mir::{Callee, Operand, Rvalue, Statement, Terminator, Witness};
use crate::value::Reason;

fn operands(
    operands: &[Operand],
    visit: &mut impl FnMut(&Operand) -> Result<Option<usize>, Reason>,
) -> Result<Option<usize>, Reason> {
    for operand in operands {
        if let Some(global) = visit(operand)? {
            return Ok(Some(global));
        }
    }
    Ok(None)
}

fn rvalue(
    value: &Rvalue,
    visit: &mut impl FnMut(&Operand) -> Result<Option<usize>, Reason>,
) -> Result<Option<usize>, Reason> {
    match value {
        Rvalue::Admit { values, .. } => operands(values, visit),
        Rvalue::Use(value)
        | Rvalue::Field(value, _)
        | Rvalue::Repeat { value, .. }
        | Rvalue::Wrap { value, .. }
        | Rvalue::Cast { value, .. }
        | Rvalue::Convert { value, .. }
        | Rvalue::Pack { value, .. }
        | Rvalue::Length(value) => visit(value),
        Rvalue::Construct { fields: parts, .. }
        | Rvalue::Tuple(parts)
        | Rvalue::Array(parts)
        | Rvalue::Closure {
            captures: parts, ..
        }
        | Rvalue::Native { args: parts, .. } => operands(parts, visit),
    }
}

/// Stop at the first unset global, preserving the original operand order.
pub(super) fn in_statement(
    statement: &Statement,
    visit: &mut impl FnMut(&Operand) -> Result<Option<usize>, Reason>,
) -> Result<Option<usize>, Reason> {
    match statement {
        Statement::Assign(_, value) => rvalue(value, visit),
        Statement::Store { value, .. }
        | Statement::Enter { value, .. }
        | Statement::Push { value, .. }
        | Statement::Line(value) => visit(value),
        Statement::Charge(_) | Statement::Pop => Ok(None),
    }
}

pub(super) fn in_terminator(
    terminator: &Terminator,
    visit: &mut impl FnMut(&Operand) -> Result<Option<usize>, Reason>,
) -> Result<Option<usize>, Reason> {
    match terminator {
        Terminator::Switch { value, .. } | Terminator::Test { value, .. } => {
            visit(value)
        }
        Terminator::Call { callee, args, .. } => {
            match callee {
                Callee::Value(value)
                | Callee::Dispatch {
                    witness: Witness::Value(value),
                    ..
                } => {
                    if let Some(global) = visit(value)? {
                        return Ok(Some(global));
                    }
                }
                _ => (),
            }
            operands(args, visit)
        }
        Terminator::Goto(_) | Terminator::Return | Terminator::Unreachable => {
            Ok(None)
        }
    }
}
