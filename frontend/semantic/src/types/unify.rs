//! Unification of type equations and settlement of delayed lengths.

use super::copy::{contains_type, copy_type, equal_types};
use super::{
    number_order, LengthState, Mismatch, SourceTypes, Subst, Type, Var,
};
use crate::hir::sum::{normalize_sum, TypeLimit, TypeWork};
use crate::resolve::Origin;
use alloc::boxed::Box;

#[derive(Debug)]
enum SolveFailure {
    Limit(TypeLimit),
    Mismatch(Box<Mismatch>),
}
impl From<TypeLimit> for SolveFailure {
    fn from(limit: TypeLimit) -> Self {
        Self::Limit(limit)
    }
}

fn different(
    expected: &Type,
    actual: &Type,
    work: &mut TypeWork<'_>,
) -> Result<(), SolveFailure> {
    let mut expected = copy_type(expected, None, false, work)?;
    let mut actual = copy_type(actual, None, false, work)?;
    work.reserve(1, 0, 1)?;
    Err(SolveFailure::Mismatch(Box::new(Mismatch::Different {
        expected: expected.0.pop().expect("expected type"),
        actual: actual.0.pop().expect("actual type"),
    })))
}
fn occurs(
    var: Var,
    mut ty: SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<(), SolveFailure> {
    work.reserve(1, 0, 1)?;
    Err(SolveFailure::Mismatch(Box::new(Mismatch::Occurs {
        variable: var,
        ty: ty.0.pop().expect("occurring type"),
    })))
}
fn discard_mismatch(mismatch: &mut Mismatch) {
    match mismatch {
        Mismatch::Different { expected, actual } => {
            SourceTypes::drain(expected);
            SourceTypes::drain(actual);
        }
        Mismatch::Occurs { ty, .. } => SourceTypes::drain(ty),
        Mismatch::DepthLimit => (),
    }
}

fn take_children(owner: &mut SourceTypes) {
    match owner.0.pop().expect("parent type") {
        Type::Named { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Either(arguments) => owner.0 = arguments,
        Type::Function { parameter, result } => {
            owner.0.extend([*parameter, *result]);
        }
        Type::Array { element, length } => owner.0.extend([*element, *length]),
        _ => unreachable!("matched structural source type"),
    }
}

fn magnitude_work(
    left: &crate::token::Magnitude,
    right: &crate::token::Magnitude,
    work: &mut TypeWork<'_>,
) -> Result<(), TypeLimit> {
    if work.charge.is_some() {
        let limbs = left
            .bit_length()
            .max(right.bit_length())
            .div_ceil(64)
            .checked_add(1)
            .ok_or(TypeLimit)?;
        work.extent(1, limbs, limbs.checked_mul(4).ok_or(TypeLimit)?)?;
    }
    Ok(())
}
fn sum_terms(
    root: &Type,
    work: &mut TypeWork<'_>,
) -> Result<(SourceTypes, crate::token::Magnitude), TypeLimit> {
    let mut pending = copy_type(root, None, false, work)?;
    if matches!(pending.0.first(), Some(Type::Sum(_))) {
        let Type::Sum(parts) = pending.0.pop().expect("sum root") else {
            unreachable!()
        };
        pending.0 = parts;
    }
    work.reserve(1, 0, 0)?;
    let mut names = SourceTypes::default();
    let mut constant = crate::token::Magnitude::default();
    // Original terms are processed in source/canonical order, not stack order.
    work.extent(0, 0, pending.0.len())?;
    pending.0.reverse();
    while let Some(part) = pending.0.last() {
        work.reserve(0, 0, 1)?;
        let added = if let Type::Number(number) = part {
            magnitude_work(&constant, number, work)?;
            Some(constant.add(number))
        } else {
            work.reserve(0, 1, 1)?;
            None
        };
        match pending.0.pop().expect("sum term") {
            Type::Number(_) => constant = added.expect("constant term"),
            other => names.0.push(other),
        }
    }
    Ok((names, constant))
}

fn queue_structural_pairs(
    expected: &mut SourceTypes,
    actual: &mut SourceTypes,
    pending: &mut SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<(), SolveFailure> {
    let left = &expected.0[0];
    let right = &actual.0[0];
    let count = match (left, right) {
        (Type::Tuple(a), Type::Tuple(b))
        | (Type::Either(a), Type::Either(b))
            if a.len() == b.len() =>
        {
            a.len()
        }
        (
            Type::Named {
                name: a,
                arguments: x,
            },
            Type::Named {
                name: b,
                arguments: y,
            },
        ) => {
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
            if a != b || x.len() != y.len() {
                return different(left, right, work);
            }
            x.len()
        }
        (Type::Array { .. }, Type::Array { .. })
        | (Type::Function { .. }, Type::Function { .. }) => 2,
        _ => return different(left, right, work),
    };
    let array = matches!(left, Type::Array { .. });
    let slots = count.checked_mul(4).ok_or(TypeLimit)?;
    work.extent(2, slots, slots)?;
    take_children(expected);
    take_children(actual);
    if array {
        expected.0.reverse();
        actual.0.reverse();
    }
    while let (Some(left), Some(right)) = (expected.0.pop(), actual.0.pop()) {
        pending.0.push(left);
        pending.0.push(right);
    }
    Ok(())
}

fn cancel_sum_terms(
    l: &mut SourceTypes,
    r: &mut SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<(SourceTypes, SourceTypes), TypeLimit> {
    work.reserve(2, 0, 0)?;
    let mut left = SourceTypes::default();
    let mut right = SourceTypes::default();
    work.extent(0, 0, l.0.len().checked_add(r.0.len()).ok_or(TypeLimit)?)?;
    l.0.reverse();
    r.0.reverse();
    while let (Some(a), Some(b)) = (l.0.last(), r.0.last()) {
        let width = match (a, b) {
            (Type::Rigid(a), Type::Rigid(b)) => a.len().max(b.len()),
            _ => 1,
        };
        work.extent(0, 0, width)?;
        match number_order(a, b) {
            core::cmp::Ordering::Equal => {
                work.reserve(1, 2, 2)?;
                drop(SourceTypes(alloc::vec![
                    l.0.pop().expect("left canceled term"),
                    r.0.pop().expect("right canceled term")
                ]));
            }
            core::cmp::Ordering::Less => {
                work.reserve(0, 1, 1)?;
                left.0.push(l.0.pop().expect("left term"));
            }
            core::cmp::Ordering::Greater => {
                work.reserve(0, 1, 1)?;
                right.0.push(r.0.pop().expect("right term"));
            }
        }
    }
    let remaining = l.0.len().checked_add(r.0.len()).ok_or(TypeLimit)?;
    work.extent(0, remaining, remaining.checked_mul(2).ok_or(TypeLimit)?)?;
    l.0.reverse();
    r.0.reverse();
    left.0.append(&mut l.0);
    right.0.append(&mut r.0);
    Ok((left, right))
}

impl Subst {
    fn bind_using(
        &mut self,
        var: Var,
        value: &mut SourceTypes,
        work: &mut TypeWork<'_>,
    ) -> Result<(), TypeLimit> {
        assert!(
            self.get(var).is_none(),
            "unification fills only unsolved slots"
        );
        if self.marks > 0 {
            work.reserve(0, 1, 1)?;
        }
        self.bind(var, value.0.pop().expect("binding type"));
        Ok(())
    }

    /// Add an equation; delayed lengths still require `settle_using` before proof.
    #[doc(hidden)]
    pub fn unify_using(
        &mut self,
        expected: &Type,
        actual: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<bool, TypeLimit> {
        match self.unify_operation(expected, actual, work) {
            Ok(()) => Ok(true),
            Err(SolveFailure::Limit(limit)) => Err(limit),
            Err(SolveFailure::Mismatch(mut mismatch)) => {
                discard_mismatch(&mut mismatch);
                Ok(false)
            }
        }
    }

    fn unify_operation(
        &mut self,
        expected: &Type,
        actual: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<(), SolveFailure> {
        work.reserve(1, 0, 1)?;
        let mut pending = SourceTypes::default();
        let mut first = Some((expected, actual));
        loop {
            let mut pair = first.take();
            if pair.is_none() {
                if pending.0.is_empty() {
                    break;
                }
                let count = pending.0.len();
                pair = Some((&pending.0[count - 2], &pending.0[count - 1]));
            }
            let (left, right) = pair.expect("equation");
            work.reserve(0, 0, 1)?;
            if work.charge.is_none()
                && (self.too_deep(left) || self.too_deep(right))
            {
                return Err(SolveFailure::Mismatch(Box::new(
                    Mismatch::DepthLimit,
                )));
            }
            let mut expected = copy_type(left, Some(self), false, work)?;
            let mut actual = copy_type(right, Some(self), false, work)?;
            if !pending.0.is_empty() {
                work.reserve(1, 2, 2)?;
                let right = pending.0.pop().expect("actual equation");
                let left = pending.0.pop().expect("expected equation");
                drop(SourceTypes(alloc::vec![left, right]));
            }
            let left = &expected.0[0];
            let right = &actual.0[0];
            if equal_types(left, right, work)? {
                continue;
            }
            if matches!(left, Type::Sum(_)) || matches!(right, Type::Sum(_)) {
                self.unify_sum_operation(left, right, work)?;
                continue;
            }
            match (left, right) {
                (Type::Var(_), _) | (_, Type::Var(_)) => {
                    self.bind_variable(left, right, work)?;
                    continue;
                }
                (Type::Limited { .. }, _) => {
                    work.reserve(0, 3, 3)?;
                    let Type::Limited { name, meaning } =
                        expected.0.pop().expect("limited expected")
                    else {
                        unreachable!()
                    };
                    expected.0.push(*name);
                    pending.0.push(*meaning);
                    pending.0.push(actual.0.pop().expect("actual type"));
                    continue;
                }
                (_, Type::Limited { .. }) => {
                    work.reserve(0, 3, 3)?;
                    let Type::Limited { name, meaning } =
                        actual.0.pop().expect("limited actual")
                    else {
                        unreachable!()
                    };
                    actual.0.push(*name);
                    pending.0.push(*meaning);
                    pending.0.push(expected.0.pop().expect("expected type"));
                    continue;
                }
                _ => (),
            }
            queue_structural_pairs(
                &mut expected,
                &mut actual,
                &mut pending,
                work,
            )?;
        }
        Ok(())
    }

    fn bind_variable(
        &mut self,
        left: &Type,
        right: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<(), SolveFailure> {
        match (left, right) {
            (Type::Var(a), Type::Var(b)) => {
                work.reserve(1, 1, 1)?;
                let mut value =
                    SourceTypes(alloc::vec![Type::Var(*core::cmp::min(a, b))]);
                self.bind_using(*core::cmp::max(a, b), &mut value, work)?;
            }
            (Type::Var(var), other) | (other, Type::Var(var)) => {
                if contains_type(other, *var, work)? {
                    return occurs(
                        *var,
                        copy_type(other, None, false, work)?,
                        work,
                    );
                }
                let mut value = copy_type(other, None, true, work)?;
                self.bind_using(*var, &mut value, work)?;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn unify_sum_operation(
        &mut self,
        expected: &Type,
        actual: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<(), SolveFailure> {
        let (mut l, a) = sum_terms(expected, work)?;
        let (mut r, b) = sum_terms(actual, work)?;
        let (left, right) = cancel_sum_terms(&mut l, &mut r, work)?;
        for (names, others, constant, other_constant) in
            [(&left, &right, &a, &b), (&right, &left, &b, &a)]
        {
            if let [Type::Var(var)] = names.0.as_slice() {
                magnitude_work(other_constant, constant, work)?;
                if let Some(difference) = other_constant.checked_sub(constant) {
                    let extent =
                        others.0.len().checked_add(1).ok_or(TypeLimit)?;
                    work.extent(1, extent, extent)?;
                    let mut parts = SourceTypes::default();
                    for ty in &others.0 {
                        let mut copied = copy_type(ty, None, false, work)?;
                        parts.0.append(&mut copied.0);
                    }
                    work.reserve(1, 0, 1)?;
                    parts.0.push(Type::Number(difference));
                    let mut ty = normalize_sum(parts, work)?;
                    if contains_type(&ty.0[0], *var, work)? {
                        return occurs(*var, ty, work);
                    }
                    self.bind_using(*var, &mut ty, work)?;
                    return Ok(());
                }
                if others.0.is_empty() {
                    return different(expected, actual, work);
                }
            }
        }
        work.extent(
            0,
            0,
            left.0.len().checked_add(right.0.len()).ok_or(TypeLimit)?,
        )?;
        let unknown = left
            .0
            .iter()
            .chain(&right.0)
            .any(|ty| matches!(ty, Type::Var(_)));
        if unknown {
            for (left, right) in &self.lengths.0 {
                work.reserve(0, 0, 1)?;
                if equal_types(left, expected, work)?
                    && equal_types(right, actual, work)?
                {
                    return Ok(());
                }
            }
            let mut left = copy_type(expected, None, false, work)?;
            let mut right = copy_type(actual, None, false, work)?;
            work.reserve(1, 1, 1)?;
            self.lengths.0.push((
                left.0.pop().expect("left length"),
                right.0.pop().expect("right length"),
            ));
            Ok(())
        } else {
            magnitude_work(&a, &b, work)?;
            if left.0.is_empty() && right.0.is_empty() && a == b {
                Ok(())
            } else {
                different(expected, actual, work)
            }
        }
    }

    /// Retry delayed length equations after their operands have been fixed.
    /// Returns whether any length is still ambiguous.
    ///
    /// # Errors
    /// A now-known equation has no nonnegative solution.
    pub fn settle_lengths(&mut self) -> Result<bool, Box<Mismatch>> {
        match self.settle_operation(&mut TypeWork::ordinary()) {
            Ok(ambiguous) => Ok(ambiguous),
            Err(SolveFailure::Mismatch(mismatch)) => Err(mismatch),
            Err(SolveFailure::Limit(_)) => {
                unreachable!("ordinary type operations have no quota")
            }
        }
    }
    #[doc(hidden)]
    pub fn settle_using(
        &mut self,
        work: &mut TypeWork<'_>,
    ) -> Result<LengthState, TypeLimit> {
        match self.settle_operation(work) {
            Ok(false) => Ok(LengthState::Settled),
            Ok(true) => Ok(LengthState::Ambiguous),
            Err(SolveFailure::Limit(limit)) => Err(limit),
            Err(SolveFailure::Mismatch(mut mismatch)) => {
                discard_mismatch(&mut mismatch);
                Ok(LengthState::Inconsistent)
            }
        }
    }
    fn settle_operation(
        &mut self,
        work: &mut TypeWork<'_>,
    ) -> Result<bool, SolveFailure> {
        if self.lengths.0.is_empty() {
            return Ok(false);
        }
        loop {
            work.extent(0, 0, self.bindings.len())?;
            let before = self
                .bindings
                .iter()
                .filter(|binding| binding.is_some())
                .count();
            let mut pending = core::mem::take(&mut self.lengths);
            work.extent(0, 0, pending.0.len())?;
            pending.0.reverse();
            while let Some((a, b)) = pending.0.last() {
                self.unify_operation(a, b, work)?;
                work.reserve(1, 2, 2)?;
                let (a, b) = pending.0.pop().expect("retried length");
                drop(SourceTypes(alloc::vec![a, b]));
            }
            work.extent(0, 0, self.bindings.len())?;
            let after = self
                .bindings
                .iter()
                .filter(|binding| binding.is_some())
                .count();
            // Unification fills only unsolved slots; no deep snapshot is needed.
            if after == before {
                return Ok(!self.lengths.0.is_empty());
            }
        }
    }

    /// Make `expected` and `actual` equal, binding variables; nominal
    /// names must match by declaration identity, rigid variables only
    /// themselves.
    ///
    /// # Errors
    /// The first pair that cannot be made equal, after substitution.
    pub fn unify(
        &mut self,
        expected: &Type,
        actual: &Type,
    ) -> Result<(), Box<Mismatch>> {
        match self.unify_operation(expected, actual, &mut TypeWork::ordinary())
        {
            Ok(()) => Ok(()),
            Err(SolveFailure::Mismatch(mismatch)) => Err(mismatch),
            Err(SolveFailure::Limit(_)) => {
                unreachable!("ordinary type operations have no quota")
            }
        }
    }
}

impl Subst {
    pub(crate) fn too_deep(&self, ty: &Type) -> bool {
        let mut stack = alloc::vec![(ty, 0)];
        while let Some((ty, depth)) = stack.pop() {
            if depth > crate::parse::MAX_NESTING {
                return true;
            }
            match ty {
                Type::Var(var) => {
                    if let Some(bound) = self.get(*var) {
                        stack.push((bound, depth));
                    }
                }
                Type::Named { arguments, .. }
                | Type::Sum(arguments)
                | Type::Tuple(arguments)
                | Type::Either(arguments)
                | Type::Both(arguments) => {
                    stack.extend(arguments.iter().map(|ty| (ty, depth + 1)));
                }
                Type::Function { parameter, result } => {
                    stack.push((parameter, depth + 1));
                    stack.push((result, depth + 1));
                }
                Type::Not(inner) => stack.push((inner, depth + 1)),
                Type::Limited { name, meaning } => {
                    stack.push((name, depth + 1));
                    stack.push((meaning, depth + 1));
                }
                Type::Array { element, length } => {
                    stack.push((element, depth + 1));
                    stack.push((length, depth + 1));
                }
                Type::Unit | Type::Number(_) | Type::Rigid(_) => {}
            }
        }
        false
    }
}
