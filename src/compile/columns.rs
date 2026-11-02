//! The tests of a decision tree: a literal column compared by its
//! recorded equality, a gate column tested by its predicate.
use super::{
    builder::Builder,
    calls::Arguments,
    patterns::{replace, Match, Row},
};
use crate::{
    ir::{self, Pattern, PatternKind, Type},
    mir::{Operand, Terminator},
};
use alloc::vec::Vec;

impl<'a> Builder<'_, 'a> {
    /// Equality with the literal at `place` by its recorded operation,
    /// then a branch on the `Bool`.
    pub(super) fn literal_column(
        &mut self,
        rows: &[Row<'a>],
        place: Operand,
        miss: Option<usize>,
        arms: &mut Match<'a>,
    ) -> super::Lowered<()> {
        Ok({
            let node = arms.node;
            let first =
                self.at(&rows[0], place)?.expect("the column's pattern");
            let PatternKind::Literal {
                value,
                equality,
                self_spot,
            } = &first.kind
            else {
                unreachable!("a literal column")
            };
            let tables = self.tables();
            let form = |pattern: &Pattern| match &pattern.kind {
                PatternKind::Literal { value, .. } => {
                    match &tables.nodes[*value].kind {
                        ir::Kind::Literal { form, .. } => Some(form),
                        _ => None,
                    }
                }
                _ => None,
            };
            let written = form(first);
            let literal = self.lower(*value)?;
            let target = self.callee(*equality)?;
            let args = if *self_spot == 0 {
                alloc::vec![place, literal]
            } else {
                alloc::vec![literal, place]
            };
            let ty = self.place_type(place)?;
            let result = &tables.nodes[*equality].ty;
            let bool = self.local(
                Type::Meaning {
                    index: self.lowering.result_meaning(result)?,
                    arguments: Vec::new(),
                },
                None,
            )?;
            let arguments = Arguments {
                args,
                receiver: Some(literal),
                argument: Some(ty),
            };
            self.apply(target, arguments, bool, node)?;
            let pass = self.open(node)?;
            let fail = self.open(node)?;
            self.switch_bool(
                Operand::Local(bool),
                self.lowering.result_meaning(result)?,
                pass,
                fail,
                node,
            )?;
            self.lowering.charge(
                0,
                rows.len()
                    .checked_mul(2)
                    .ok_or(crate::admission::RunBound::Edges)?,
                u64::try_from(rows.len()).unwrap_or(u64::MAX),
            )?;
            let mut passing = Vec::new();
            let mut failing = Vec::new();
            for row in rows {
                let original = self.at(row, place)?;
                let actual = original.and_then(form);
                if let Some(form) = actual {
                    self.literal_form(form, false)?;
                }
                if let Some(form) = written {
                    self.literal_form(form, false)?;
                }
                let same = original.is_some() && actual == written;
                if same || self.passes(row, place)? {
                    let mut copied = row.copied(self.lowering)?;
                    if same {
                        replace(
                            &mut copied.tests,
                            place,
                            Vec::new(),
                            self.lowering,
                        )?;
                    }
                    passing.push(copied);
                }
                if !same {
                    failing.push(row.copied(self.lowering)?);
                }
            }
            self.switch_to(fail);
            self.schedule(failing, miss, arms)?;
            self.switch_to(pass);
            self.schedule(passing, miss, arms)?;
        })
    }

    /// The gate at `place`: its predicate tested, the payload matched
    /// on the pass edge.
    pub(super) fn gate_column(
        &mut self,
        rows: &[Row<'a>],
        place: Operand,
        miss: Option<usize>,
        arms: &mut Match<'a>,
    ) -> super::Lowered<()> {
        Ok({
            let node = arms.node;
            let first =
                self.at(&rows[0], place)?.expect("the column's pattern");
            let PatternKind::Gate { predicate, .. } = &first.kind else {
                unreachable!("a gate column")
            };
            self.lowering.reach_predicate(predicate)?;
            let pass = self.open(node)?;
            let fail = self.open(node)?;
            self.terminate(
                Terminator::Test {
                    predicate: self.lowering.copied_predicate(predicate)?,
                    value: place,
                    pass,
                    fail,
                },
                node,
            )?;
            self.lowering.charge(
                0,
                rows.len()
                    .checked_mul(2)
                    .ok_or(crate::admission::RunBound::Edges)?,
                u64::try_from(rows.len()).unwrap_or(u64::MAX),
            )?;
            let mut passing = Vec::new();
            let mut failing = Vec::new();
            for row in rows {
                let original = self.at(row, place)?;
                let same = match original.map(|pattern| &pattern.kind) {
                    Some(PatternKind::Gate {
                        predicate: written, ..
                    }) => self.lowering.predicates_equal(written, predicate)?,
                    _ => false,
                };
                if same || self.passes(row, place)? {
                    let mut copied = row.copied(self.lowering)?;
                    if let Some(PatternKind::Gate { payload, .. }) =
                        original.map(|pattern| &pattern.kind)
                    {
                        let with = if matches!(payload.kind, PatternKind::Any) {
                            Vec::new()
                        } else {
                            self.lowering.charge(0, 1, 1)?;
                            alloc::vec![(place, &**payload)]
                        };
                        replace(&mut copied.tests, place, with, self.lowering)?;
                    }
                    passing.push(copied);
                }
                if !same {
                    failing.push(row.copied(self.lowering)?);
                }
            }
            self.switch_to(fail);
            self.schedule(failing, miss, arms)?;
            self.switch_to(pass);
            self.schedule(passing, miss, arms)?;
        })
    }
}
