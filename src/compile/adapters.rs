//! Casts, conversions, packs and entries: one value adapted in place.
use super::{
    builder::Builder,
    calls::{Arguments, Target},
};
use crate::typed::lowering::ConversionMode;
use crate::{
    hir,
    mir::{Operand, Rvalue, Statement, Terminator},
};
use alloc::{vec, vec::Vec};

impl Builder<'_, '_> {
    /// A cast, a conversion as a value, a pack or an entry; counted here.
    pub(super) fn adapter(
        &mut self,
        node: usize,
        kind: &hir::Kind,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            match kind {
                hir::Kind::Cast {
                    operation,
                    row,
                    from,
                    to,
                    value,
                } => {
                    let mut operand = self.lower(*value)?;
                    if let Some(operation) = operation {
                        operand = self.operate(*operation, operand, node)?;
                    }
                    self.count(node)?;
                    let rvalue = Rvalue::Cast {
                        row: *row,
                        from: self.lowering.copied_type(from)?,
                        to: self.lowering.copied_type(to)?,
                        value: operand,
                    };
                    self.materialize(rvalue, dest, ty, node)?
                }
                hir::Kind::Convert { .. } => {
                    let closure = self.convert_thunk(node)?;
                    self.count(node)?;
                    self.materialize(closure, dest, ty, node)?
                }
                hir::Kind::Pack { tag, value } => {
                    let value = self.lower(*value)?;
                    self.count(node)?;
                    let rvalue = Rvalue::Pack {
                        tag: self.lowering.copied_type(tag)?,
                        value,
                    };
                    self.materialize(rvalue, dest, ty, node)?
                }
                hir::Kind::Enter { entry, value } => {
                    let mut value = self.lower_to(*value, dest)?;
                    // A function entry guards the value in its local.
                    if matches!(
                        tables.entries[*entry].predicate,
                        hir::Predicate::Function { .. }
                    ) && !matches!(value, Operand::Local(_))
                    {
                        let local =
                            self.local(self.lowering.copied_type(ty)?, None)?;
                        value = self.place(value, Some(local), node)?;
                    }
                    self.lowering
                        .reach_predicate(&tables.entries[*entry].predicate)?;
                    self.count(node)?;
                    self.emit(
                        Statement::Enter {
                            entry: *entry,
                            value,
                        },
                        node,
                    )?;
                    value
                }
                other => unreachable!("an adapter of {other:?}"),
            }
        })
    }

    /// Apply a selected operation (a cast's reader or shower, a
    /// conversion's member) to one value.
    fn operate(
        &mut self,
        operation: usize,
        value: Operand,
        node: usize,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let hir::Type::Function { result, .. } =
                &tables.nodes[operation].ty
            else {
                unreachable!("an operation takes the value")
            };
            let target: Target = self.callee(operation)?;
            let out = self.local(self.lowering.copied_type(result)?, None)?;
            let arguments = Arguments {
                args: vec![value],
                receiver: Some(value),
                argument: None,
            };
            self.apply(target, arguments, out, node)?
        })
    }

    /// A conversion of `value` into `dest`: with a selected callee, its
    /// parameter limit is entered and the callee runs; then the mode's
    /// adaptation with the target's predicate.
    pub(super) fn convert(
        &mut self,
        node: usize,
        value: Operand,
        dest: usize,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let hir::Kind::Convert {
                callee,
                mode,
                from,
                parameter,
                target,
                ..
            } = &tables.nodes[node].kind
            else {
                unreachable!("a conversion")
            };
            // The machine runs the limits' tests; their bodies are reached.
            self.lowering.reach_predicate(parameter)?;
            self.lowering.reach_predicate(target)?;
            let mut value = value;
            if let Some(callee) = callee {
                if !trivial(parameter) {
                    let checked =
                        self.local(self.lowering.copied_type(from)?, None)?;
                    let rvalue = Rvalue::Convert {
                        mode: ConversionMode::Check,
                        predicate: self.lowering.copied_predicate(parameter)?,
                        value,
                    };
                    self.assign(checked, rvalue, node)?;
                    value = Operand::Local(checked);
                }
                value = self.operate(*callee, value, node)?;
            }
            let rvalue = Rvalue::Convert {
                mode: *mode,
                predicate: self.lowering.copied_predicate(target)?,
                value,
            };
            self.assign(dest, rvalue, node)?;
            Operand::Local(dest)
        })
    }

    /// A conversion as a value: a thunk of one spot.
    fn convert_thunk(&mut self, node: usize) -> super::Lowered<Rvalue> {
        Ok({
            let tables = self.tables();
            let hir::Type::Function { parameter, result } =
                &tables.nodes[node].ty
            else {
                unreachable!("a conversion takes the value")
            };
            let hidden = self.hidden.clone();
            let mut builder = Builder::new(
                self.lowering,
                node,
                self.lowering.copied_type(result)?,
                hidden,
                Vec::new(),
            )?;
            builder.count(node)?;
            builder.spot(None, builder.lowering.copied_type(parameter)?)?;
            builder.convert(node, Operand::Local(1), 0)?;
            builder.terminate(Terminator::Return, node)?;
            let body = builder.finish(None)?;
            Rvalue::Closure {
                body,
                captures: Vec::new(),
                meanings: self.inherited(),
            }
        })
    }
}

/// A predicate every value passes.
fn trivial(predicate: &hir::Predicate) -> bool {
    match predicate {
        hir::Predicate::All(parts) => parts.iter().all(trivial),
        _ => false,
    }
}
