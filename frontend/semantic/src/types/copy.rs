//! Metered copying and comparison of types and substitutions.

use super::{SourceTypes, Subst, Type, Var};
use crate::hir::sum::{normalize_sum, TypeLimit, TypeWork};
use crate::resolve::Origin;
use alloc::{boxed::Box, vec::Vec};

enum Job<'a> {
    Read(&'a Type),
    Build(&'a Type, usize),
}

pub(super) fn copy_type<'a>(
    root: &'a Type,
    subst: Option<&'a Subst>,
    erase_limits: bool,
    work: &mut TypeWork<'_>,
) -> Result<SourceTypes, TypeLimit> {
    work.reserve(2, 1, 1)?;
    let mut pending = alloc::vec![Job::Read(root)];
    let mut done = SourceTypes::default();
    while let Some(job) = pending.pop() {
        work.reserve(1, 1, 1)?;
        match job {
            Job::Read(ty) => {
                read_type(
                    ty,
                    subst,
                    erase_limits,
                    &mut pending,
                    &mut done,
                    work,
                )?;
            }
            Job::Build(ty, count) => {
                build_type(
                    ty,
                    count,
                    subst.is_some() || erase_limits,
                    &mut done,
                    work,
                )?;
            }
        }
    }
    Ok(done)
}

fn read_type<'a>(
    ty: &'a Type,
    subst: Option<&'a Subst>,
    erase_limits: bool,
    pending: &mut Vec<Job<'a>>,
    done: &mut SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<(), TypeLimit> {
    match ty {
        Type::Var(var) => {
            if let Some(bound) = subst.and_then(|subst| subst.get(*var)) {
                pending.push(Job::Read(bound));
            } else {
                done.0.push(Type::Var(*var));
            }
            return Ok(());
        }
        Type::Unit => {
            done.0.push(Type::Unit);
            return Ok(());
        }
        Type::Number(number) => {
            let limbs = number.bit_length().div_ceil(64);
            work.extent(1, limbs, limbs)?;
            done.0.push(Type::Number(number.clone()));
            return Ok(());
        }
        Type::Rigid(name) => {
            work.extent(1, name.len(), name.len())?;
            done.0.push(Type::Rigid(name.clone()));
            return Ok(());
        }
        Type::Limited { meaning, .. } if erase_limits => {
            work.reserve(0, 1, 1)?;
            pending.push(Job::Read(meaning));
            return Ok(());
        }
        _ => (),
    }
    let children = ty.children();
    let count = children.size_hint().0;
    let extent = count.checked_add(1).ok_or(TypeLimit)?;
    work.extent(0, extent, extent)?;
    pending.push(Job::Build(ty, count));
    pending.extend(children.rev().map(Job::Read));
    Ok(())
}

fn build_type(
    ty: &Type,
    count: usize,
    normalize: bool,
    done: &mut SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<(), TypeLimit> {
    work.extent(1, count.checked_add(1).ok_or(TypeLimit)?, count)?;
    // Charge identity copies before children leave their cleanup owner.
    if let Type::Named { name, .. } = ty {
        let origin = match &name.origin {
            Origin::Host(name) | Origin::File(name) => name.len(),
            _ => 0,
        };
        let extent = name.name.len().checked_add(origin).ok_or(TypeLimit)?;
        work.extent(2, extent, extent)?;
    }
    let mut parts = SourceTypes(done.0.split_off(done.0.len() - count));
    let built = match ty {
        Type::Named { name, .. } => Type::Named {
            name: name.clone(),
            arguments: core::mem::take(&mut parts.0),
        },
        Type::Sum(_) if normalize => {
            let mut normalized = normalize_sum(parts, work)?;
            done.0.append(&mut normalized.0);
            return Ok(());
        }
        Type::Sum(_) => Type::Sum(core::mem::take(&mut parts.0)),
        Type::Tuple(_) => Type::Tuple(core::mem::take(&mut parts.0)),
        Type::Either(_) => Type::Either(core::mem::take(&mut parts.0)),
        Type::Both(_) => Type::Both(core::mem::take(&mut parts.0)),
        Type::Not(_) => Type::Not(Box::new(parts.0.pop().expect("one child"))),
        Type::Function { .. } | Type::Array { .. } | Type::Limited { .. } => {
            let second = Box::new(parts.0.pop().expect("second child"));
            let first = Box::new(parts.0.pop().expect("first child"));
            match ty {
                Type::Function { .. } => Type::Function {
                    parameter: first,
                    result: second,
                },
                Type::Array { .. } => Type::Array {
                    element: first,
                    length: second,
                },
                _ => Type::Limited {
                    name: first,
                    meaning: second,
                },
            }
        }
        _ => unreachable!("constructed source type"),
    };
    done.0.push(built);
    Ok(())
}

pub(super) fn contains_type(
    root: &Type,
    var: Var,
    work: &mut TypeWork<'_>,
) -> Result<bool, TypeLimit> {
    work.reserve(1, 1, 1)?;
    let mut pending = alloc::vec![root];
    while let Some(ty) = pending.pop() {
        work.reserve(0, 0, 1)?;
        if matches!(ty,Type::Var(found) if *found==var) {
            return Ok(true);
        }
        if let Type::Limited { name, .. } = ty {
            work.reserve(0, 1, 1)?;
            pending.push(name);
            continue;
        }
        let children = ty.children();
        let count = children.size_hint().0;
        work.extent(0, count, count)?;
        pending.extend(children.rev());
    }
    Ok(false)
}

pub(super) fn equal_types(
    left: &Type,
    right: &Type,
    work: &mut TypeWork<'_>,
) -> Result<bool, TypeLimit> {
    work.reserve(1, 1, 1)?;
    let mut pending = alloc::vec![(left, right)];
    while let Some((left, right)) = pending.pop() {
        work.reserve(0, 0, 1)?;
        if core::mem::discriminant(left) != core::mem::discriminant(right) {
            return Ok(false);
        }
        match (left, right) {
            (Type::Var(a), Type::Var(b)) if a != b => return Ok(false),
            (Type::Number(a), Type::Number(b)) => {
                let limbs = a.bit_length().max(b.bit_length()).div_ceil(64);
                work.extent(0, 0, limbs)?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Rigid(a), Type::Rigid(b)) => {
                work.extent(0, 0, a.len().max(b.len()))?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Named { name: a, .. }, Type::Named { name: b, .. }) => {
                let origin = |origin: &Origin| match origin {
                    Origin::Host(name) | Origin::File(name) => name.len(),
                    _ => 0,
                };
                let extent = a
                    .name
                    .len()
                    .max(b.name.len())
                    .checked_add(origin(&a.origin).max(origin(&b.origin)))
                    .ok_or(TypeLimit)?;
                work.extent(0, 0, extent)?;
                if a != b {
                    return Ok(false);
                }
            }
            _ => (),
        }
        let a = left.children();
        let b = right.children();
        let count = a.size_hint().0;
        if count != b.size_hint().0 {
            return Ok(false);
        }
        work.extent(0, count, count)?;
        pending.extend(a.zip(b));
    }
    Ok(true)
}

impl Subst {
    #[doc(hidden)]
    pub fn copied_using(
        &self,
        work: &mut TypeWork<'_>,
    ) -> Result<Self, TypeLimit> {
        work.extent(3, self.bindings.len(), self.bindings.len())?;
        let mut copied = Self::default();
        for binding in &self.bindings {
            let value = if let Some(ty) = binding {
                copy_type(ty, None, false, work)?.0.pop()
            } else {
                None
            };
            copied.bindings.push(value);
        }
        work.extent(1, self.lengths.0.len(), self.lengths.0.len())?;
        for (left, right) in &self.lengths.0 {
            let mut left = copy_type(left, None, false, work)?;
            let mut right = copy_type(right, None, false, work)?;
            copied.lengths.0.push((
                left.0.pop().expect("left equation"),
                right.0.pop().expect("right equation"),
            ));
        }
        Ok(copied)
    }
}
