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

enum Binding<'a> {
    Pattern(&'a Pattern, Operand),
    Parts {
        place: Operand,
        ty: crate::value::resource::Forest,
        shape: Shape,
        parts: alloc::vec::IntoIter<(usize, &'a Pattern)>,
        read: Vec<(usize, Operand)>,
    },
}

impl<'a> Builder<'_, 'a> {
    /// The type of a place, with fixed session meanings substituted.
    pub(super) fn place_type(
        &self,
        place: Operand,
    ) -> super::Lowered<crate::value::resource::Forest> {
        Ok({
            let Operand::Local(index) = place else {
                unreachable!("a place is a local")
            };
            self.lowering.fixed(&self.locals[index].ty)?
        })
    }

    /// The type of part `index` of a value of `ty` split by `shape`.
    fn part_type(
        &self,
        ty: &Type,
        shape: Shape,
        index: usize,
    ) -> super::Lowered<Type> {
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
            self.lowering.charge(
                0,
                0,
                u64::try_from(read.len()).unwrap_or(u64::MAX),
            )?;
            if let Some((_, operand)) = read.iter().find(|(at, _)| *at == index)
            {
                return Ok(*operand);
            }
            let local = self.local(self.part_type(ty, shape, index)?, None)?;
            self.assign(local, Rvalue::Field(place, index), node)?;
            self.lowering.charge(0, 1, 1)?;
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
            self.lowering.charge(
                0,
                parts.len(),
                u64::try_from(parts.len()).unwrap_or(u64::MAX),
            )?;
            parts
                .into_iter()
                .filter(|(_, part)| !matches!(part.kind, PatternKind::Any))
                .map(|(index, part)| {
                    self.part(place, ty, shape, index, read, node)
                        .map(|operand| (operand, part))
                })
                .collect::<super::Lowered<Vec<_>>>()?
        })
    }

    /// An irrefutable binding pattern: its parts into locals.
    #[allow(
        clippy::too_many_lines,
        reason = "one worklist lowering with an arm per pattern kind"
    )]
    pub(super) fn bind_pattern(
        &mut self,
        pattern: &'a Pattern,
        place: Operand,
        node: usize,
    ) -> super::Lowered<()> {
        self.lowering.charge(1, 1, 1)?;
        let mut pending = alloc::vec![Binding::Pattern(pattern, place)];
        while let Some(binding) = pending.pop() {
            self.lowering.charge(1, 0, 1)?;
            match binding {
                Binding::Pattern(pattern, place) => {
                    match &pattern.kind {
                        // The one literal coverage admits in a binding is
                        // the total `()`: it binds nothing.
                        PatternKind::Any | PatternKind::Literal { .. } => {
                            continue
                        }
                        PatternKind::Slot(slot) => {
                            self.bind_slot(*slot, place, node)?;
                            continue;
                        }
                        _ => {}
                    }
                    let ty = self.place_type(place)?;
                    let count = match &pattern.kind {
                        PatternKind::Tuple(parts)
                        | PatternKind::List(parts)
                        | PatternKind::Constructor { parts, .. } => parts.len(),
                        PatternKind::Record { fields, .. } => fields.len(),
                        other => {
                            unreachable!("an irrefutable composite {other:?}")
                        }
                    };
                    self.lowering.charge(
                        1,
                        count
                            .checked_add(1)
                            .ok_or(crate::admission::RunBound::Edges)?,
                        u64::try_from(count).unwrap_or(u64::MAX),
                    )?;
                    let (shape, parts): (Shape, Vec<_>) = match &pattern.kind {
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
                            fields
                                .iter()
                                .map(|(index, part)| (*index, part))
                                .collect(),
                        ),
                        _ => unreachable!(),
                    };
                    pending.push(Binding::Parts {
                        place,
                        ty,
                        shape,
                        parts: parts.into_iter(),
                        read: Vec::new(),
                    });
                }
                Binding::Parts {
                    place,
                    ty,
                    shape,
                    mut parts,
                    mut read,
                } => {
                    let mut next = None;
                    for (index, part) in parts.by_ref() {
                        self.lowering.charge(0, 0, 1)?;
                        if !matches!(part.kind, PatternKind::Any) {
                            next = Some((index, part));
                            break;
                        }
                    }
                    if let Some((index, part)) = next {
                        let operand = self.part(
                            place, &ty.0[0], shape, index, &mut read, node,
                        )?;
                        self.lowering.charge(1, 2, 2)?;
                        pending.push(Binding::Parts {
                            place,
                            ty,
                            shape,
                            parts,
                            read,
                        });
                        pending.push(Binding::Pattern(part, operand));
                    }
                }
            }
        }
        Ok(())
    }

    /// A pattern's slot takes a part: a line's name stores its global,
    /// any other slot its local.
    pub(super) fn bind_slot(
        &mut self,
        slot: usize,
        value: Operand,
        node: usize,
    ) -> super::Lowered<()> {
        let _: () = {
            if let Some(definition) = self.tables().slots[slot].definition {
                self.emit(
                    crate::mir::Statement::Store { definition, value },
                    node,
                )?;
            } else {
                let local = self.slot_local(slot)?;
                self.assign(local, Rvalue::Use(value), node)?;
            }
        };
        Ok(())
    }
}
