//! The parts of a composite value: how a place splits by its shape,
//! each part read once per branch, and an irrefutable pattern bound
//! part by part.
use super::builder::Builder;
use crate::{
    ir::{Pattern, PatternKind, Type},
    mir::{Operand, Rvalue},
};
use alloc::vec::Vec;

/// How a composite value at a place splits into parts.
#[derive(Clone, Copy)]
pub(super) enum Shape {
    Tuple,
    Array,
    Record { meaning: usize, constructor: usize },
    Elements,
    Tag(usize),
}

impl<'a> Builder<'_, 'a> {
    /// The type of a place, with fixed session meanings substituted.
    pub(super) fn place_type(&self, place: Operand) -> super::Lowered<crate::value::resource::Forest> {
        Ok({
        let Operand::Local(index) = place else {
            unreachable!("a place is a local")
        };
        self.lowering.fixed(&self.locals[index].ty)?

        })
    }

    /// The type of part `index` of a value of `ty` split by `shape`.
    fn part_type(&self, ty: &Type, shape: Shape, index: usize) -> super::Lowered<Type> {
        Ok({
        match (shape, ty) {
            (Shape::Tuple, Type::Tuple(parts)) => self.lowering.copied_type(&parts[index])?,
            (Shape::Array, Type::Array { element, .. }) => self.lowering.copied_type(element)?,
            (Shape::Elements, Type::Meaning { arguments, .. }) => {
                self.lowering.copied_type(&arguments[0])?
            }
            (
                Shape::Record {
                    meaning,
                    constructor,
                },
                _,
            ) => self.lowering.field_type(
                ty,
                meaning,
                constructor,
                index,
            )?,
            (Shape::Tag(meaning), Type::Packed(members)) => members
                .iter()
                .find(|member| {
                    matches!(member, Type::Meaning { index, .. } if *index == meaning)
                })
                .map(|ty| self.lowering.copied_type(ty)).transpose()?
                .unwrap_or(Type::Meaning {
                    index: meaning,
                    arguments: Vec::new(),
                }),
            (_, other) => unreachable!("parts of {other:?}"),
        }

        })
    }

    /// Part `index` of `place`, read once per branch.
    fn part(
        &mut self,
        place: Operand,
        ty: &Type,
        shape: Shape,
        index: usize,
        read: &mut Vec<(usize, Operand)>,
        node: usize,
    ) -> super::Lowered<Operand> {
        Ok({
        if let Some((_, operand)) = read.iter().find(|(at, _)| *at == index) {
            return Ok(*operand);
        }
        let local = self.local(self.part_type(ty, shape, index)?, None)?;
        self.assign(local, Rvalue::Field(place, index), node)?;
        read.push((index, Operand::Local(local)));
        Operand::Local(local)

        })
    }

    /// The sub-tests of the parts of a pattern at `place`.
    pub(super) fn parts(
        &mut self,
        place: Operand,
        ty: &Type,
        shape: Shape,
        parts: Vec<(usize, &'a Pattern)>,
        read: &mut Vec<(usize, Operand)>,
        node: usize,
    ) -> super::Lowered<Vec<(Operand, &'a Pattern)>> {
        Ok({
        parts
            .into_iter()
            .filter(|(_, part)| !matches!(part.kind, PatternKind::Any))
            .map(|(index, part)| {
                self.part(place, ty, shape, index, read, node).map(|operand| (operand, part))
            })
            .collect::<super::Lowered<Vec<_>>>()?

        })
    }

    /// An irrefutable binding pattern: its parts into locals.
    pub(super) fn bind_pattern(
        &mut self,
        pattern: &'a Pattern,
        place: Operand,
        node: usize,
    ) -> super::Lowered<()> {
        Ok({
        let ty = self.place_type(place)?;
        let (shape, parts): (Shape, Vec<(usize, &'a Pattern)>) =
            match &pattern.kind {
                PatternKind::Any => return Ok(()),
                PatternKind::Slot(slot) => {
                    self.bind_slot(*slot, place, node)?;
                    return Ok(());
                }
                PatternKind::Tuple(parts) => {
                    (Shape::Tuple, parts.iter().enumerate().collect())
                }
                PatternKind::List(parts) => {
                    assert!(
                        matches!(&ty.0[0], Type::Array { .. }),
                        "a list binding takes an array"
                    );
                    (Shape::Array, parts.iter().enumerate().collect())
                }
                PatternKind::Constructor {
                    meaning,
                    constructor,
                    parts,
                } => (
                    Shape::Record {
                        meaning: *meaning,
                        constructor: *constructor,
                    },
                    parts.iter().enumerate().collect(),
                ),
                PatternKind::Record {
                    meaning,
                    constructor,
                    fields,
                } => (
                    Shape::Record {
                        meaning: *meaning,
                        constructor: *constructor,
                    },
                    fields.iter().map(|(index, part)| (*index, part)).collect(),
                ),
                other => unreachable!("a refutable binding pattern {other:?}"),
            };
        let mut read = Vec::new();
        for (index, part) in parts {
            if matches!(part.kind, PatternKind::Any) {
                continue;
            }
            let operand = self.part(place, &ty.0[0], shape, index, &mut read, node)?;
            self.bind_pattern(part, operand, node)?;
        }

        })
    }

    /// A pattern's slot takes a part: a line's name stores its global,
    /// any other slot its local.
    pub(super) fn bind_slot(
        &mut self,
        slot: usize,
        value: Operand,
        node: usize,
    ) -> super::Lowered<()> {
        Ok({
        if let Some(definition) = self.tables().slots[slot].definition {
            self.emit(crate::mir::Statement::Store { definition, value }, node)?;
        } else {
            let local = self.slot_local(slot)?;
            self.assign(local, Rvalue::Use(value), node)?;
        }

        })
    }
}
