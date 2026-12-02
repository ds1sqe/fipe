//! Outcomes, fallbacks and orderings: switches on a side or a `Bool`.
use super::{
    builder::Builder,
    meanings::{bool_cases, meaning_of, sides},
};
use crate::typed::lowering::{Mode, Rebuild};
use crate::{
    hir,
    mir::{Callee, Operand, Rvalue, Statement, Terminator},
};
use alloc::{vec, vec::Vec};

impl<'a> Builder<'_, 'a> {
    /// An outcome operation or a comparison, or an adapter. A branching
    /// node is counted once on each path, in the branch, so every
    /// evaluation pays it once.
    pub(super) fn outcome(
        &mut self,
        node: usize,
        kind: &'a hir::Kind,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            match kind {
                hir::Kind::Marked {
                    good,
                    left,
                    stage,
                    rebuild,
                } => self.marked(node, *good, *left, *stage, *rebuild, dest)?,
                hir::Kind::Lift { .. } => self.lift(node, dest, false)?,
                hir::Kind::Or { mode, left, right } => {
                    self.fallback(node, *mode, *left, *right, dest)?
                }
                hir::Kind::And {
                    mode,
                    rebuild,
                    left,
                    right,
                } => {
                    self.sequencing(node, *mode, *rebuild, *left, *right, dest)?
                }
                hir::Kind::Ordering { value, accepted } => {
                    self.ordering(node, *value, accepted, dest)?
                }
                hir::Kind::Cast { .. }
                | hir::Kind::Convert { .. }
                | hir::Kind::Pack { .. }
                | hir::Kind::Enter { .. } => self.adapter(node, kind, dest)?,
                other => unreachable!("an outcome of {other:?}"),
            }
        })
    }

    /// A marked pipe: the inactive side keeps its value; the marked side's
    /// payload goes through the stage and the result is rebuilt.
    fn marked(
        &mut self,
        node: usize,
        good: bool,
        left: usize,
        stage: usize,
        rebuild: Rebuild,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let ty = &self.tables().nodes[node].ty;
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let value = self.lower(left)?;
            let (good_side, bad_side) =
                sides(self.tables(), &self.tables().nodes[left].ty);
            let (side, other) = if good {
                (good_side, bad_side)
            } else {
                (bad_side, good_side)
            };
            let marked = self.open(node)?;
            let kept = self.open(node)?;
            let join = self.open(node)?;
            self.terminate(
                Terminator::Switch {
                    value,
                    cases: vec![(side, marked), (other, kept)],
                    otherwise: None,
                },
                node,
            )?;
            self.switch_to(kept);
            self.count(node)?;
            self.assign(dest, Rvalue::Use(value), node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(marked);
            let result = self.stage(left, value, side, stage)?;
            self.count(node)?;
            self.rebuild(rebuild, side, ty, result, dest, node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(join);
            Operand::Local(dest)
        })
    }

    /// The marked side's stage: a value when the side has no payload, a
    /// call whose supply of the left reads the payload instead, or a
    /// function applied to the payload. The payload read is the stage's.
    fn stage(
        &mut self,
        left: usize,
        value: Operand,
        side: usize,
        stage: usize,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let outcome = &tables.nodes[left].ty;
            let meaning = meaning_of(tables, outcome);
            let Some(field) =
                tables.meanings[meaning].constructors[side].fields.first()
            else {
                return self.lower(stage);
            };
            let payload_ty = self.lowering.instantiate(
                &field.ty,
                &tables.meanings[meaning].parameters,
                outcome,
            )?;
            let payload = self.local(payload_ty, None)?;
            self.assign(payload, Rvalue::Field(value, 0), stage)?;
            let supplied = supplied_stage(tables, stage, left);
            if supplied {
                self.substituted.insert(left, Operand::Local(payload));
                let result = self.lower(stage)?;
                self.substituted.remove(&left);
                return Ok(result);
            }
            let function = self.lower(stage)?;
            let hir::Type::Function { result, .. } = &tables.nodes[stage].ty
            else {
                unreachable!("a stage takes the payload")
            };
            let dest = self.local(self.lowering.copied_type(result)?, None)?;
            let target = self.open(stage)?;
            self.terminate(
                Terminator::Call {
                    callee: Callee::Value(function),
                    args: vec![Operand::Local(payload)],
                    meanings: Vec::new(),
                    dest,
                    target,
                },
                stage,
            )?;
            self.switch_to(target);
            Operand::Local(dest)
        })
    }

    /// A stage's result into the outcome `ty` by the recorded rebuild.
    fn rebuild(
        &mut self,
        rebuild: Rebuild,
        side: usize,
        ty: &hir::Type,
        result: Operand,
        dest: usize,
        node: usize,
    ) -> super::Lowered<()> {
        let rvalue = match rebuild {
            Rebuild::Direct => Rvalue::Use(result),
            Rebuild::Wrap => Rvalue::Wrap {
                meaning: meaning_of(self.tables(), ty),
                constructor: side,
                value: result,
            },
            Rebuild::Discard => Rvalue::Construct {
                meaning: meaning_of(self.tables(), ty),
                constructor: sides(self.tables(), ty).1,
                fields: Vec::new(),
            },
        };
        self.assign(dest, rvalue, node)?;
        Ok(())
    }

    /// The main's lines in order into `dest`, each expression line's
    /// value kept by a `Line` statement; a lift's lines are main lines
    /// too, kept when the hit runs them.
    pub(super) fn main_lines(
        &mut self,
        node: usize,
        lines: &[usize],
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let Some(last) = lines.last() else {
                return self.sequence(node, lines, dest);
            };
            let mut result = None;
            for line in lines {
                let dest = (line == last).then_some(dest).flatten();
                let tables = self.tables();
                let substituted = self.substituted.contains_key(line)
                    || tables.prepared.contains_key(line);
                let value = match &tables.nodes[*line].kind {
                    hir::Kind::Lift { .. } if !substituted => {
                        self.lift(*line, dest, true)?
                    }
                    hir::Kind::Bind { .. } => self.lower_to(*line, dest)?,
                    _ => {
                        let value = self.lower_to(*line, dest)?;
                        self.emit(Statement::Line(value), *line)?;
                        value
                    }
                };
                result = Some(value);
            }
            result.expect("a line")
        })
    }

    /// A pattern binding on an outcome: the hit binds the payload and
    /// runs the rest of the body; a miss ends the body with the value.
    /// In the main, the rest of the body is main lines.
    fn lift(
        &mut self,
        node: usize,
        dest: Option<usize>,
        main: bool,
    ) -> super::Lowered<Operand> {
        Ok({
            let hir::Kind::Lift {
                pattern,
                value,
                body,
                rebuild,
            } = &self.tables().nodes[node].kind
            else {
                unreachable!("a lift node")
            };
            let (value, body, rebuild) = (*value, *body, *rebuild);
            let ty = &self.tables().nodes[node].ty;
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let outcome = self.lower(value)?;
            // Rebuild sites retain the original binding span; good-side patterns
            // lower to Side or bundled Prelude Just/Ok's single payload field.
            // A compound payload stays inside that field.
            let (constructor, payload) = match &pattern.kind {
            hir::PatternKind::Side { good, payload } => {
                let (good_side, bad_side) =
                    sides(self.tables(), &self.tables().nodes[value].ty);
                (if *good { good_side } else { bad_side }, payload.as_deref())
            }
            hir::PatternKind::Constructor {
                constructor, parts, ..
            } => match parts.as_slice() {
                [] => (*constructor, None),
                [part] => (*constructor, Some(part)),
                _ => unreachable!("checked lift constructor has at most one payload field"),
            },
            other => unreachable!("checked lift is an outcome side or Prelude Just/Ok constructor: {other:?}"),
        };
            let hit = self.open(node)?;
            let miss = self.open(node)?;
            let join = self.open(node)?;
            self.terminate(
                Terminator::Switch {
                    value: outcome,
                    cases: vec![(constructor, hit)],
                    otherwise: Some(miss),
                },
                node,
            )?;
            self.switch_to(miss);
            self.count(node)?;
            self.assign(dest, Rvalue::Use(outcome), node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(hit);
            match payload.map(|payload| &payload.kind) {
                None | Some(hir::PatternKind::Any) => (),
                Some(hir::PatternKind::Slot(slot))
                    if self.tables().slots[*slot].definition.is_none() =>
                {
                    let local = self.slot_local(*slot)?;
                    self.assign(local, Rvalue::Field(outcome, 0), node)?;
                }
                Some(_) => {
                    let payload = payload.expect("a payload pattern");
                    let tables = self.tables();
                    let outcome_ty = &tables.nodes[value].ty;
                    let meaning = meaning_of(tables, outcome_ty);
                    let field = &tables.meanings[meaning].constructors
                        [constructor]
                        .fields[0];
                    let payload_ty = self.lowering.instantiate(
                        &field.ty,
                        &tables.meanings[meaning].parameters,
                        outcome_ty,
                    )?;
                    let local = self.local(payload_ty, None)?;
                    self.assign(local, Rvalue::Field(outcome, 0), node)?;
                    self.bind_pattern(payload, Operand::Local(local), node)?;
                }
            }
            let result = match &self.tables().nodes[body].kind {
                hir::Kind::Block(lines) if main => {
                    self.count(body)?;
                    self.main_lines(body, lines, None)?
                }
                _ => self.lower(body)?,
            };
            self.count(node)?;
            self.rebuild(rebuild, constructor, ty, result, dest, node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(join);
            Operand::Local(dest)
        })
    }

    /// `||`: a true or good left is kept (its payload in payload mode);
    /// otherwise the right runs. A skipped right is an edge not taken.
    fn fallback(
        &mut self,
        node: usize,
        mode: Mode,
        left: usize,
        right: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let value = self.lower(left)?;
            let (keep, take) = match mode {
                Mode::Bool => bool_cases(tables, &tables.nodes[left].ty),
                Mode::Family | Mode::Payload => {
                    sides(tables, &tables.nodes[left].ty)
                }
            };
            let kept = self.open(node)?;
            let taken = self.open(node)?;
            let join = self.open(node)?;
            self.terminate(
                Terminator::Switch {
                    value,
                    cases: vec![(keep, kept), (take, taken)],
                    otherwise: None,
                },
                node,
            )?;
            self.switch_to(kept);
            self.count(node)?;
            let rvalue = match mode {
                Mode::Payload => Rvalue::Field(value, 0),
                Mode::Bool | Mode::Family => Rvalue::Use(value),
            };
            self.assign(dest, rvalue, node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(taken);
            // The right's value is the node's result on this side too, so a
            // stepped run sees the node write it, whichever side ran.
            let result = self.lower(right)?;
            self.count(node)?;
            self.assign(dest, Rvalue::Use(result), node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(join);
            Operand::Local(dest)
        })
    }

    /// `&&`: a false or bad left is kept; otherwise the right runs and is
    /// rebuilt into the outcome.
    fn sequencing(
        &mut self,
        node: usize,
        mode: Mode,
        rebuild: Option<Rebuild>,
        left: usize,
        right: usize,
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let value = self.lower(left)?;
            let (take, keep) = match mode {
                Mode::Bool => bool_cases(tables, &tables.nodes[left].ty),
                Mode::Family | Mode::Payload => {
                    sides(tables, &tables.nodes[left].ty)
                }
            };
            let taken = self.open(node)?;
            let kept = self.open(node)?;
            let join = self.open(node)?;
            self.terminate(
                Terminator::Switch {
                    value,
                    cases: vec![(take, taken), (keep, kept)],
                    otherwise: None,
                },
                node,
            )?;
            self.switch_to(kept);
            self.count(node)?;
            self.assign(dest, Rvalue::Use(value), node)?;
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(taken);
            match rebuild {
                None => {
                    let result = self.lower(right)?;
                    self.count(node)?;
                    self.assign(dest, Rvalue::Use(result), node)?;
                }
                Some(rebuild) => {
                    let result = self.lower(right)?;
                    self.count(node)?;
                    self.rebuild(rebuild, take, ty, result, dest, node)?;
                }
            }
            self.terminate(Terminator::Goto(join), node)?;
            self.switch_to(join);
            Operand::Local(dest)
        })
    }

    /// A comparison: the `Ordering` switched to `True` on an accepted
    /// constructor, else `False`.
    fn ordering(
        &mut self,
        node: usize,
        value: usize,
        accepted: &[usize],
        dest: Option<usize>,
    ) -> super::Lowered<Operand> {
        Ok({
            let tables = self.tables();
            let ty = &tables.nodes[node].ty;
            let bool = meaning_of(tables, ty);
            let (yes, no) = bool_cases(tables, ty);
            let dest = dest.map_or_else(
                || self.local(self.lowering.copied_type(ty)?, None),
                Ok,
            )?;
            let ordering = self.lower(value)?;
            let accepted_block = self.open(node)?;
            let refused = self.open(node)?;
            let join = self.open(node)?;
            self.terminate(
                Terminator::Switch {
                    value: ordering,
                    cases: accepted
                        .iter()
                        .map(|constructor| (*constructor, accepted_block))
                        .collect(),
                    otherwise: Some(refused),
                },
                node,
            )?;
            for (block, constructor) in [(accepted_block, yes), (refused, no)] {
                self.switch_to(block);
                self.count(node)?;
                let rvalue = Rvalue::Construct {
                    meaning: bool,
                    constructor,
                    fields: Vec::new(),
                };
                self.assign(dest, rvalue, node)?;
                self.terminate(Terminator::Goto(join), node)?;
            }
            self.switch_to(join);
            Operand::Local(dest)
        })
    }
}

// A checked payload conversion belongs to the selected branch, not the outcome.
fn supplied_payload(
    tables: &hir::Tables,
    mut node: usize,
    left: usize,
) -> bool {
    loop {
        if node == left {
            return true;
        }
        node = match &tables.nodes[node].kind {
            hir::Kind::Cast { value, .. }
            | hir::Kind::Pack { value, .. }
            | hir::Kind::Enter { value, .. } => *value,
            hir::Kind::Block(parts) if parts.len() == 1 => parts[0],
            _ => return false,
        };
    }
}

fn supplied_stage(tables: &hir::Tables, mut stage: usize, left: usize) -> bool {
    loop {
        stage = match &tables.nodes[stage].kind {
            hir::Kind::Call {
                callee, supplies, ..
            } => {
                if supplies
                    .iter()
                    .any(|s| supplied_payload(tables, s.value, left))
                {
                    return true;
                }
                *callee
            }
            hir::Kind::Cast { value, .. }
            | hir::Kind::Pack { value, .. }
            | hir::Kind::Enter { value, .. } => *value,
            _ => return false,
        };
    }
}

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
pub(super) fn supplied_target(
    tables: &hir::Tables,
    mut stage: usize,
    target: usize,
    left: usize,
) -> bool {
    loop {
        stage = match &tables.nodes[stage].kind {
            hir::Kind::Call {
                callee, supplies, ..
            } => {
                for supply in supplies {
                    let mut value = supply.value;
                    let mut found = false;
                    loop {
                        if value == left {
                            if found {
                                return true;
                            }
                            break;
                        }
                        found |= value == target;
                        value = match &tables.nodes[value].kind {
                            hir::Kind::Cast { value, .. }
                            | hir::Kind::Pack { value, .. }
                            | hir::Kind::Enter { value, .. } => *value,
                            hir::Kind::Block(parts) if parts.len() == 1 => {
                                parts[0]
                            }
                            _ => break,
                        };
                    }
                }
                *callee
            }
            hir::Kind::Cast { value, .. }
            | hir::Kind::Pack { value, .. }
            | hir::Kind::Enter { value, .. } => *value,
            hir::Kind::Block(parts) if parts.len() == 1 => parts[0],
            _ => return false,
        };
    }
}

pub(super) fn context_type(
    lowering: &super::Lowering<'_>,
    node: usize,
    contexts: &[usize],
) -> super::Lowered<hir::Type> {
    lowering.charge(3, 5, u64::try_from(contexts.len()).unwrap_or(u64::MAX))?;
    let mut target = crate::hir::owned::Forest(alloc::vec![
        lowering.copied_type(&lowering.tables.nodes[node].ty)?
    ]);
    for context in contexts.iter().rev() {
        let hir::Kind::Marked { left, good, .. } =
            lowering.tables.nodes[*context].kind
        else {
            unreachable!("marked context")
        };
        if left != node {
            continue;
        }
        if let Some(ty) = context_payload(lowering, left, good)? {
            drop(crate::hir::owned::Forest(alloc::vec![core::mem::replace(
                &mut target.0[0],
                ty
            )]));
        }
        break;
    }
    Ok(hir::Type::Sum(vec![
        hir::Type::Tuple(Vec::new()),
        hir::Type::Tuple(vec![target.0.pop().expect("context target")]),
    ]))
}
fn context_payload(
    lowering: &super::Lowering<'_>,
    left: usize,
    good: bool,
) -> super::Lowered<Option<hir::Type>> {
    let outcome = lowering.fixed(&lowering.tables.nodes[left].ty)?;
    let meaning = meaning_of(lowering.tables, &outcome.0[0]);
    let (yes, no) = sides(lowering.tables, &outcome.0[0]);
    let Some(field) = lowering.tables.meanings[meaning].constructors
        [if good { yes } else { no }]
    .fields
    .first() else {
        return Ok(None);
    };
    lowering
        .instantiate(
            &field.ty,
            &lowering.tables.meanings[meaning].parameters,
            &outcome.0[0],
        )
        .map(Some)
}

impl Builder<'_, '_> {
    pub(super) fn contextual_target(
        &mut self,
        node: usize,
        contexts: &[usize],
        result_type: &hir::Type,
    ) -> super::Lowered<Operand> {
        Ok({
            let dest =
                self.local(self.lowering.copied_type(result_type)?, None)?;
            let Some((&context, nested)) = contexts.split_first() else {
                let value = self.lower(node)?;
                self.assign(dest, Rvalue::Tuple(vec![value]), node)?;
                return Ok(Operand::Local(dest));
            };
            let hir::Kind::Marked { left, good, .. } =
                self.tables().nodes[context].kind
            else {
                unreachable!("marked context")
            };
            let value = self.lower(left)?;
            let (yes, no) = sides(self.tables(), &self.tables().nodes[left].ty);
            let (side, other) = if good { (yes, no) } else { (no, yes) };
            let active = self.open(context)?;
            let inactive = self.open(context)?;
            let join = self.open(context)?;
            self.terminate(
                Terminator::Switch {
                    value,
                    cases: vec![(side, active), (other, inactive)],
                    otherwise: None,
                },
                context,
            )?;
            self.switch_to(inactive);
            self.count(context)?;
            self.assign(dest, Rvalue::Tuple(Vec::new()), context)?;
            self.terminate(Terminator::Goto(join), context)?;
            self.switch_to(active);
            let mut substituted = false;
            let previous = match context_payload(self.lowering, left, good)? {
                None => None,
                Some(ty) => {
                    let payload = self.local(ty, None)?;
                    self.assign(payload, Rvalue::Field(value, 0), context)?;
                    substituted = true;
                    self.substituted.insert(left, Operand::Local(payload))
                }
            };
            let result = self.contextual_target(node, nested, result_type)?;
            if substituted {
                if let Some(previous) = previous {
                    self.substituted.insert(left, previous);
                } else {
                    self.substituted.remove(&left);
                }
            }
            self.count(context)?;
            self.assign(dest, Rvalue::Use(result), context)?;
            self.terminate(Terminator::Goto(join), context)?;
            self.switch_to(join);
            Operand::Local(dest)
        })
    }
}
