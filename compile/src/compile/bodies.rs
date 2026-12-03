//! The expression walk: one IR node to statements and blocks.
use super::{builder::Builder, patterns::build_function};
use crate::{
    hir,
    mir::{self, Operand, Rvalue, Statement, Terminator},
};
use alloc::vec::Vec;

impl<'a> Builder<'_, 'a> {
    pub(super) fn lower(&mut self, node: usize) -> super::Lowered<Operand> {
        self.lower_to(node, None)
    }

    /// Lower a node; with `dest`, its value is left in that local.
    ///
    /// This sits on the recursive path of every nested expression, so it
    /// only dispatches: non-recursive work lives in `#[inline(never)]`
    /// helpers to keep its debug frame small under `parse::MAX_DEPTH`.
    pub(super) fn lower_to(
        &mut self,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        if let Some(operand) = self.lower_ready(node, dest)? {
            return Ok(operand);
        }
        let kind = &self.tables().nodes[node].kind;
        match kind {
            hir::Kind::Timing { value, .. } => {
                self.count(node)?;
                self.lower_to(*value, dest)
            }
            hir::Kind::Call {
                callee,
                slots,
                supplies,
                defaults,
                open,
            } => {
                let site = super::calls::Site {
                    node,
                    callee: *callee,
                    slots,
                    supplies,
                    defaults,
                    open,
                };
                self.call(&site, dest)
            }
            hir::Kind::Literal { .. }
            | hir::Kind::Local { .. }
            | hir::Kind::Capture { .. }
            | hir::Kind::Definition { .. }
            | hir::Kind::Dispatch { .. }
            | hir::Kind::Declared(_)
            | hir::Kind::Constructor { .. }
            | hir::Kind::Derived { .. }
            | hir::Kind::Construct { .. }
            | hir::Kind::Field { .. }
            | hir::Kind::Tuple(_)
            | hir::Kind::Array(_)
            | hir::Kind::Repeat { .. }
            | hir::Kind::Function { .. } => self.lower_leaf(node, dest),
            _ => self.control(node, kind, dest),
        }
    }

    /// A node already substituted or evaluated at compile time, placed.
    #[inline(never)]
    fn lower_ready(
        &mut self,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Option<Operand>> {
        // The node was evaluated before the switch; this read is not an
        // evaluation, so it charges nothing.
        if let Some(operand) = self.substituted.get(&node).copied() {
            return Ok(Some(self.place(operand, dest, node)?));
        }
        let tables = self.tables();
        // The compile phase evaluated the node; its value is a constant.
        if let Some(constant) = tables.prepared.get(&node) {
            self.count(node)?;
            let constant = self.lowering.constant(super::constant_value(
                constant,
                self.lowering.admission_meter.as_ref(),
            )?)?;
            return Ok(Some(self.place(
                Operand::Const(constant),
                dest,
                node,
            )?));
        }
        Ok(None)
    }

    /// The kinds `lower_to` does not recurse through directly: literals,
    /// names, thunks, containers and functions.
    #[inline(never)]
    fn lower_leaf(
        &mut self,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        let tables = self.tables();
        let hir::Node { ty, kind, .. } = &tables.nodes[node];
        Ok({
            match kind {
                hir::Kind::Literal { form, reader } => {
                    self.count(node)?;
                    self.literal(node, form, *reader, dest)?
                }
                // A generic local lambda is re-created at each use with the
                // use's witnesses after the frame's own.
                hir::Kind::Local { slot, meanings }
                | hir::Kind::Capture { slot, meanings }
                    if !meanings.is_empty()
                        && self.lowering.local_functions.contains_key(slot) =>
                {
                    self.generic_local(*slot, meanings, ty, node, dest)?
                }
                hir::Kind::Local { slot, .. }
                | hir::Kind::Capture { slot, .. } => {
                    self.count(node)?;
                    let operand = self.operand_of_slot(*slot);
                    self.place(operand, dest, node)?
                }
                hir::Kind::Definition { index, meanings } => {
                    self.definition(*index, meanings, ty, node, dest)?
                }
                hir::Kind::Dispatch {
                    receiver: hir::Receiver::Value(value),
                    member,
                } => self.member(node, *member, *value, dest)?,
                hir::Kind::Declared(_)
                | hir::Kind::Constructor { .. }
                | hir::Kind::Derived { .. }
                | hir::Kind::Dispatch { .. } => {
                    self.count(node)?;
                    if let Some(value) = self.nullary(node, dest)? {
                        return Ok(value);
                    }
                    let closure = self.thunk_of(node)?;
                    self.materialize(closure, dest, ty, node)?
                }
                hir::Kind::Construct { .. }
                | hir::Kind::Field { .. }
                | hir::Kind::Tuple(_)
                | hir::Kind::Array(_)
                | hir::Kind::Repeat { .. } => {
                    let rvalue = self.container(kind)?;
                    self.count(node)?;
                    self.materialize(rvalue, dest, ty, node)?
                }
                hir::Kind::Function {
                    hidden,
                    captures,
                    arms,
                    ..
                } => {
                    self.count(node)?;
                    let binding = dest.and_then(|dest| self.locals[dest].slot);
                    let closure =
                        self.function(node, hidden, captures, arms, binding)?;
                    self.materialize(closure, dest, ty, node)?
                }
                other => unreachable!("a leaf of {other:?}"),
            }
        })
    }

    /// Control: branches, sequences, bindings, environments, pipes.
    fn control(
        &mut self,
        node: usize,
        kind: &'a hir::Kind,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            match kind {
                hir::Kind::If {
                    condition,
                    then_body,
                    else_body,
                } => self.conditional(
                    node, *condition, *then_body, *else_body, dest,
                )?,
                hir::Kind::Block(parts) => {
                    self.count(node)?;
                    self.sequence(node, parts, dest)?
                }
                hir::Kind::Bind { pattern, value } => {
                    self.bind(node, pattern, *value)?;
                    self.count(node)?;
                    let unit =
                        self.lowering.constant(crate::value::Value::Unit)?;
                    self.place(Operand::Const(unit), dest, node)?
                }
                hir::Kind::With { key, value, body } => {
                    let value = self.lower(*value)?;
                    self.count(node)?;
                    self.emit(Statement::Push { key: *key, value }, node)?;
                    let result = self.lower_to(*body, dest)?;
                    self.emit(Statement::Pop, node)?;
                    result
                }
                hir::Kind::Pipe { stage, .. } => {
                    self.count(node)?;
                    self.lower_to(*stage, dest)?
                }
                hir::Kind::Ordering { .. }
                | hir::Kind::Lift { .. }
                | hir::Kind::Marked { .. }
                | hir::Kind::Or { .. }
                | hir::Kind::And { .. }
                | hir::Kind::Cast { .. }
                | hir::Kind::Pack { .. }
                | hir::Kind::Enter { .. }
                | hir::Kind::Convert { .. } => {
                    self.outcome(node, kind, dest)?
                }
                other => unreachable!("a value of {other:?}"),
            }
        })
    }

    /// A value built from parts: its parts in order, then the rvalue.
    fn container(&mut self, kind: &hir::Kind) -> super::Lowered<Rvalue> {
        Ok({
            match kind {
                hir::Kind::Construct {
                    meaning,
                    constructor,
                    fields,
                } => Rvalue::Construct {
                    meaning: *meaning,
                    constructor: *constructor,
                    fields: fields
                        .iter()
                        .map(|field| self.lower(*field))
                        .collect::<super::Lowered<Vec<_>>>()?,
                },
                hir::Kind::Field { value, index } => {
                    Rvalue::Field(self.lower(*value)?, *index)
                }
                hir::Kind::Tuple(parts) => Rvalue::Tuple(
                    parts
                        .iter()
                        .map(|part| self.lower(*part))
                        .collect::<super::Lowered<Vec<_>>>()?,
                ),
                hir::Kind::Array(parts) => Rvalue::Array(
                    parts
                        .iter()
                        .map(|part| self.lower(*part))
                        .collect::<super::Lowered<Vec<_>>>()?,
                ),
                hir::Kind::Repeat { value, length } => {
                    let length = match length {
                        hir::Type::Number(number) => mir::Length::Fixed(
                            number.to_u64().expect("checked array length"),
                        ),
                        hir::Type::Parameter(parameter) => mir::Length::Hidden(
                            self.hidden_position(*parameter),
                        ),
                        other => unreachable!("array length {other:?}"),
                    };
                    Rvalue::Repeat {
                        value: self.lower(*value)?,
                        length,
                    }
                }
                other => unreachable!("a container of {other:?}"),
            }
        })
    }

    /// A use of a generic local lambda: its closure made again with
    /// the use's witnesses after the frame's.
    fn generic_local(
        &mut self,
        slot: usize,
        meanings: &[hir::Type],
        ty: &hir::Type,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            self.count(node)?;
            let (body, captured) = self.lowering.local_functions[&slot].clone();
            let source =
                &self.tables().nodes[self.lowering.bodies[body].node].kind;
            if matches!(source, hir::Kind::Function { hidden, captures, .. }
            if captures.contains(&slot) && hidden.iter().all(|parameter| self.hidden.contains(parameter)))
            {
                // Self and its nested helpers already carry the current witnesses.
                return self.place(self.operand_of_slot(slot), dest, node);
            }
            let mut witnesses = self.inherited();
            witnesses.extend(meanings.iter().cloned());
            let closure = Rvalue::Closure {
                body,
                captures: captured
                    .iter()
                    .map(|slot| self.operand_of_slot(*slot))
                    .collect(),
                meanings: witnesses,
            };
            self.materialize(closure, dest, ty, node)?
        })
    }

    /// A local slot bound to a generic lambda: its body and captures,
    /// for the uses that re-create the closure with their witnesses.
    fn remember_generic(&mut self, slot: usize, value: usize) {
        let tables = self.tables();
        if tables.slots[slot].hidden.is_empty() {
            return;
        }
        let mut node = value;
        while let hir::Kind::Block(parts) = &tables.nodes[node].kind {
            let [part] = parts.as_slice() else { break };
            node = *part;
        }
        let hir::Kind::Function {
            hidden, captures, ..
        } = &tables.nodes[node].kind
        else {
            return;
        };
        if hidden.is_empty() {
            return;
        }
        let captures = captures
            .iter()
            .copied()
            .filter(|capture| *capture != slot)
            .collect();
        let body = self.lowering.reserve(node);
        self.lowering.local_functions.insert(slot, (body, captures));
    }

    /// A plain lambda: one arm of slot patterns and no guard. A generic
    /// local lambda's own hidden parameters follow the frame's; the
    /// closure made here leaves them open, and each use re-creates it
    /// with its witnesses (`Lowering::local_functions`).
    fn function(
        &mut self,
        node: usize,
        hidden: &[usize],
        captures: &[usize],
        arms: &'a [hir::Arm],
        binding: Option<usize>,
    ) -> super::Lowered<Rvalue> {
        Ok({
            let recursive = binding.filter(|slot| captures.contains(slot));
            let captures: Vec<_> = captures
                .iter()
                .copied()
                .filter(|capture| Some(*capture) != recursive)
                .collect();
            let mut all = self.hidden.clone();
            all.extend(hidden.iter().copied());
            let mut reserved = binding.and_then(|slot| {
                self.lowering
                    .local_functions
                    .get(&slot)
                    .map(|(body, _)| *body)
            });
            if reserved.is_none() && recursive.is_some() {
                reserved = Some(self.lowering.reserve(node));
            }
            let body = build_function(
                self.lowering,
                node,
                &all,
                &captures,
                arms,
                reserved,
                recursive,
            )?;
            let mut meanings = self.inherited();
            meanings.extend(hidden.iter().copied().map(hir::Type::Parameter));
            Rvalue::Closure {
                body,
                captures: captures
                    .iter()
                    .map(|slot| self.operand_of_slot(*slot))
                    .collect(),
                meanings,
            }
        })
    }

    /// A definition as a value: a closure of its body with the given
    /// witnesses, or its global.
    fn definition(
        &mut self,
        index: usize,
        meanings: &[hir::Type],
        ty: &hir::Type,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            self.count(node)?;
            if let Some(body) = self.lowering.function_body(index)? {
                let closure = Rvalue::Closure {
                    body,
                    captures: Vec::new(),
                    meanings: meanings.to_vec(),
                };
                return self.materialize(closure, dest, ty, node);
            }
            if self.lowering.generic(index) {
                return self.generic_value(index, meanings, ty, node, dest);
            }
            self.lowering.reach_global(index);
            self.place(Operand::Global(index), dest, node)?
        })
    }

    /// A generic value definition at one use: its body run with the
    /// use's witnesses, never a stored global.
    pub(super) fn generic_value(
        &mut self,
        index: usize,
        meanings: &[hir::Type],
        ty: &hir::Type,
        node: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let body = self.lowering.generic_body(index)?;
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let target = self.open(node)?;
            self.terminate(
                Terminator::Call {
                    callee: mir::Callee::Body(body),
                    args: Vec::new(),
                    meanings: meanings.to_vec(),
                    dest,
                    target,
                },
                node,
            )?;
            self.switch_to(target);
            Operand::Local(dest)
        })
    }

    fn conditional(
        &mut self,
        node: usize,
        condition: usize,
        then_body: usize,
        else_body: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let hir::Type::Meaning { index: bool, .. } =
                &tables.nodes[condition].ty
            else {
                unreachable!("a condition is a Bool")
            };
            let (yes, no) = super::patterns::true_false(tables, *bool);
            let value = self.lower(condition)?;
            self.count(node)?;
            let dest = dest.map_or_else(
                || {
                    self.local(
                        self.lowering.copied_type(&tables.nodes[node].ty)?,
                        None,
                    )
                },
                Ok,
            )?;
            let then_block = self.open(node)?;
            let else_block = self.open(node)?;
            let join = self.open(node)?;
            self.terminate(
                Terminator::Switch {
                    value,
                    cases: alloc::vec![(yes, then_block), (no, else_block)],
                    otherwise: None,
                },
                node,
            )?;
            for (block, body) in
                [(then_block, then_body), (else_block, else_body)]
            {
                self.switch_to(block);
                self.lower_to(body, Some(dest))?;
                self.terminate(Terminator::Goto(join), node)?;
            }
            self.switch_to(join);
            Operand::Local(dest)
        })
    }

    /// A block's parts in order; its value is the last part's.
    pub(super) fn sequence(
        &mut self,
        node: usize,
        parts: &[usize],
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let Some((last, earlier)) = parts.split_last() else {
                let unit = self.lowering.constant(crate::value::Value::Unit)?;
                return self.place(Operand::Const(unit), dest, node);
            };
            for part in earlier {
                self.lower(*part)?;
            }
            self.lower_to(*last, dest)?
        })
    }

    fn bind(
        &mut self,
        node: usize,
        pattern: &'a hir::Pattern,
        value: usize,
    ) -> super::Lowered<()> {
        let _: () = {
            match &pattern.kind {
                hir::PatternKind::Any => {
                    self.lower(value)?;
                }
                hir::PatternKind::Slot(slot) => {
                    if let Some(definition) =
                        self.tables().slots[*slot].definition
                    {
                        // A function definition's body is lowered on reference,
                        // a generic value's runs at each use with its
                        // witnesses; any other value definition's is computed
                        // here, once.
                        if self.lowering.function_body(definition)?.is_none()
                            && !self.lowering.generic(definition)
                        {
                            let value = self.lower(value)?;
                            self.emit(
                                Statement::Store { definition, value },
                                node,
                            )?;
                        }
                    } else {
                        let local = self.slot_local(*slot)?;
                        self.remember_generic(*slot, value);
                        self.lower_to(value, Some(local))?;
                    }
                }
                _ => {
                    // A pattern's parts are read from a local: a global, a
                    // capture or a constant is copied into one first.
                    let place = match self.lower(value)? {
                        place @ Operand::Local(_) => place,
                        other => {
                            let ty = &self.tables().nodes[value].ty;
                            self.materialize(
                                Rvalue::Use(other),
                                None,
                                ty,
                                node,
                            )?
                        }
                    };
                    self.bind_pattern(pattern, place, node)?;
                }
            }
        };
        Ok(())
    }
}
