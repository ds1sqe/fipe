//! Lowering checked types to HIR types on a worklist
//! with optional preparation charges.
use super::{hir, Index, Origin, Parameter, Source, Type, TypeInput, Vec};
use crate::{
    hir::owned::Forest,
    meter::{Charges, RunBound, RunMeter},
};

enum Shape {
    Meaning(usize),
    Function,
    Array,
    Tuple,
    Packed,
    Sum,
    All,
    Not,
}

enum Job<'a> {
    Read(TypeInput<'a>),
    Finish(Shape, usize),
}

impl Index {
    fn parameter(&mut self, home: &Origin, parameter: Parameter) -> usize {
        let next = self.parameters.len();
        *self
            .parameters
            .entry((home.clone(), parameter))
            .or_insert(next)
    }

    pub fn ty(&mut self, home: &Origin, ty: &Type) -> hir::Type {
        self.type_in(home, home, ty)
    }

    pub fn source_ty(&mut self, source: &Source<'_>, ty: &Type) -> hir::Type {
        self.type_in(&source.type_home, &source.parameters_home, ty)
    }

    pub(super) fn type_in(
        &mut self,
        home: &Origin,
        parameters_home: &Origin,
        ty: &Type,
    ) -> hir::Type {
        self.type_input(TypeInput {
            ty,
            home,
            parameters_home,
            bindings: &[],
        })
    }

    pub(super) fn type_input(&mut self, input: TypeInput<'_>) -> hir::Type {
        self.type_input_with(input, None)
            .expect("unlimited source type lowering")
    }

    pub(super) fn type_input_with(
        &mut self,
        input: TypeInput<'_>,
        meter: Option<&crate::meter::RunMeter>,
    ) -> Result<hir::Type, crate::meter::RunBound> {
        charge(meter, 1, 1, 1)?;
        let mut pending = alloc::vec![Job::Read(input)];
        let mut done = Forest::default();
        while let Some(job) = pending.pop() {
            match job {
                Job::Read(input) => {
                    charge(meter, 1, 1, 1)?;
                    charge(
                        meter,
                        0,
                        0,
                        u64::try_from(input.bindings.len())
                            .map_err(|_| RunBound::Work)?,
                    )?;
                    if let Some(actual) = input.bound() {
                        pending.push(Job::Read(actual));
                        continue;
                    }
                    self.charge_type_identity(input, meter)?;
                    self.read_unbound_type(
                        input,
                        meter,
                        &mut pending,
                        &mut done,
                    )?;
                }
                Job::Finish(shape, count) => {
                    charge(
                        meter,
                        1,
                        count.checked_add(1).ok_or(RunBound::Edges)?,
                        u64::try_from(count).map_err(|_| RunBound::Work)?,
                    )?;
                    let parts = done.0.split_off(done.0.len() - count);
                    done.0.push(finish_type(&shape, parts));
                }
            }
        }
        Ok(done.0.pop().expect("one lowered source type"))
    }

    /// Charge for copying and comparing variable, rigid
    /// and named type identities.
    fn charge_type_identity(
        &self,
        input: TypeInput<'_>,
        meter: Option<&RunMeter>,
    ) -> Result<(), RunBound> {
        let TypeInput {
            ty,
            home,
            parameters_home,
            ..
        } = input;
        if meter.is_some()
            && matches!(ty, Type::Var(_) | Type::Rigid(_) | Type::Named { .. })
        {
            let origin_size = |origin: &Origin| match origin {
                Origin::Host(name) | Origin::File(name) => name.len(),
                _ => 1,
            };
            let mut bytes = origin_size(home)
                .checked_add(origin_size(parameters_home))
                .ok_or(RunBound::Work)?;
            bytes = bytes
                .checked_add(match ty {
                    Type::Rigid(name) => name.len(),
                    Type::Named { name, .. } => name
                        .name
                        .len()
                        .checked_add(origin_size(&name.origin))
                        .ok_or(RunBound::Work)?,
                    _ => 0,
                })
                .ok_or(RunBound::Work)?;
            let entries = self
                .parameters
                .len()
                .checked_add(self.meanings.len())
                .and_then(|n| n.checked_add(self.namespaces.len()))
                .and_then(|n| n.checked_add(self.session_variables.len()))
                .and_then(|n| n.checked_add(self.weak_before.len()))
                .and_then(|n| n.checked_add(1))
                .ok_or(RunBound::Work)?;
            let copies = bytes.checked_mul(3).ok_or(RunBound::Edges)?;
            let comparisons =
                copies.checked_mul(entries).ok_or(RunBound::Work)?;
            charge(
                meter,
                1,
                copies,
                u64::try_from(comparisons).map_err(|_| RunBound::Work)?,
            )?;
        }
        Ok(())
    }

    /// Lower a leaf immediately or schedule
    /// a composite's children and completion.
    fn read_unbound_type<'a>(
        &mut self,
        input: TypeInput<'a>,
        meter: Option<&RunMeter>,
        pending: &mut Vec<Job<'a>>,
        done: &mut Forest,
    ) -> Result<(), RunBound> {
        let TypeInput {
            ty,
            home,
            parameters_home,
            ..
        } = input;
        match ty {
            Type::Unit => {
                done.0.push(hir::Type::Unit);
            }
            Type::Number(number) => {
                let limbs = number.bit_length().div_ceil(64);
                charge(
                    meter,
                    1,
                    limbs,
                    u64::try_from(limbs).map_err(|_| RunBound::Work)?,
                )?;
                done.0.push(hir::Type::Number(number.clone()));
            }
            Type::Var(var) => {
                done.0.push(self.variable_type(parameters_home, *var));
            }
            Type::Rigid(name) => {
                charge(
                    meter,
                    1,
                    name.len(),
                    u64::try_from(name.len()).map_err(|_| RunBound::Work)?,
                )?;
                done.0.push(hir::Type::Parameter(self.parameter(
                    parameters_home,
                    Parameter::Rigid(name.clone()),
                )));
            }
            Type::Named { name, arguments } => {
                let shape = Shape::Meaning(self.meaning(home, name));
                queue_type_parts(input, shape, arguments, meter, pending)?;
            }
            Type::Limited { meaning, .. } => {
                pending.push(Job::Read(input.child(meaning)));
            }
            Type::Function { parameter, result } => {
                charge(meter, 1, 3, 3)?;
                pending.push(Job::Finish(Shape::Function, 2));
                pending.push(Job::Read(input.child(result)));
                pending.push(Job::Read(input.child(parameter)));
            }
            Type::Array { element, length } => {
                charge(meter, 1, 3, 3)?;
                pending.push(Job::Finish(Shape::Array, 2));
                pending.push(Job::Read(input.child(length)));
                pending.push(Job::Read(input.child(element)));
            }
            Type::Tuple(parts) => {
                queue_type_parts(input, Shape::Tuple, parts, meter, pending)?;
            }
            Type::Either(parts) => {
                queue_type_parts(input, Shape::Packed, parts, meter, pending)?;
            }
            Type::Sum(parts) => {
                queue_type_parts(input, Shape::Sum, parts, meter, pending)?;
            }
            Type::Both(parts) => {
                queue_type_parts(input, Shape::All, parts, meter, pending)?;
            }
            Type::Not(inner) => {
                charge(meter, 1, 2, 2)?;
                pending.push(Job::Finish(Shape::Not, 1));
                pending.push(Job::Read(input.child(inner)));
            }
        }
        Ok(())
    }

    /// Resolve a session variable before allocating a type parameter.
    fn variable_type(
        &mut self,
        parameters_home: &Origin,
        var: crate::types::Var,
    ) -> hir::Type {
        self.session_variables
            .get(&(parameters_home.clone(), var.0))
            .copied()
            .or_else(|| {
                let before = *self.weak_before.get(parameters_home)?;
                ((var.0 as usize) < before)
                    .then(|| self.weak_slots[var.0 as usize])
            })
            .map_or_else(
                || {
                    hir::Type::Parameter(
                        self.parameter(
                            parameters_home,
                            Parameter::Variable(var.0),
                        ),
                    )
                },
                hir::Type::Session,
            )
    }
}

/// Reserve type lowering work when a preparation meter is present.
fn charge(
    meter: Option<&RunMeter>,
    nodes: usize,
    edges: usize,
    work: u64,
) -> Result<(), RunBound> {
    meter.map_or(Ok(()), |meter| {
        meter.reserve(Charges {
            nodes,
            edges,
            work,
            members: 0,
        })
    })
}

/// Schedule a composite and its parts so that the first part is read first.
fn queue_type_parts<'a>(
    input: TypeInput<'a>,
    shape: Shape,
    parts: &'a [Type],
    meter: Option<&RunMeter>,
    pending: &mut Vec<Job<'a>>,
) -> Result<(), RunBound> {
    let count = parts.len().checked_add(1).ok_or(RunBound::Edges)?;
    charge(
        meter,
        1,
        count,
        u64::try_from(count).map_err(|_| RunBound::Work)?,
    )?;
    pending.push(Job::Finish(shape, parts.len()));
    pending.extend(parts.iter().rev().map(|ty| Job::Read(input.child(ty))));
    Ok(())
}

/// Build a composite from its lowered parts in source order.
fn finish_type(shape: &Shape, parts: Vec<hir::Type>) -> hir::Type {
    match shape {
        Shape::Meaning(index) => hir::Type::Meaning {
            index: *index,
            arguments: parts,
        },
        Shape::Tuple => hir::Type::Tuple(parts),
        Shape::Packed => hir::Type::Packed(parts),
        Shape::Sum => hir::Type::Sum(parts),
        Shape::All => hir::Type::All(parts),
        Shape::Function | Shape::Array => {
            let mut parts = parts.into_iter();
            let first =
                alloc::boxed::Box::new(parts.next().expect("first child"));
            let second =
                alloc::boxed::Box::new(parts.next().expect("second child"));
            if matches!(shape, Shape::Function) {
                hir::Type::Function {
                    parameter: first,
                    result: second,
                }
            } else {
                hir::Type::Array {
                    element: first,
                    length: second,
                }
            }
        }
        Shape::Not => hir::Type::Not(alloc::boxed::Box::new(
            parts.into_iter().next().expect("one child"),
        )),
    }
}
