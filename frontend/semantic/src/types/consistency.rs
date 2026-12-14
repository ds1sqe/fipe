//! Enumeration of trial substitutions for numeric consistency checks.

use super::{LengthState, SourceTypes, Subst, Type, Var};
use crate::hir::sum::{normalize_sum, TypeLimit, TypeWork};
use alloc::{string::String, vec::Vec};

impl Subst {
    fn numeric_atoms(
        mut pending: SourceTypes,
        atoms: &mut Vec<String>,
        work: &mut TypeWork<'_>,
    ) -> Result<(), TypeLimit> {
        while let Some(term) = pending.0.last() {
            work.reserve(0, 0, 1)?;
            match term {
                Type::Sum(parts) => work.extent(0, parts.len(), parts.len())?,
                Type::Rigid(name) => {
                    for prior in atoms.iter() {
                        work.extent(
                            0,
                            0,
                            name.len()
                                .checked_add(prior.len())
                                .ok_or(TypeLimit)?,
                        )?;
                    }
                    work.reserve(0, 1, 1)?;
                }
                Type::Var(_) | Type::Number(_) => (),
                _ => return Err(TypeLimit),
            }
            match pending.0.pop().expect("numeric term") {
                Type::Sum(parts) => pending.0.extend(parts),
                Type::Rigid(name) if !atoms.contains(&name) => {
                    atoms.push(name);
                }
                _ => (),
            }
        }
        Ok(())
    }

    /// Existential consistency of numeric constraints, separate from inference.
    /// Trial substitutions never escape; check must validate physical obligations.
    /// Runtime admission drives `consistency_step_using` itself; this loop is
    /// the whole-enumeration driver the tests use.
    #[cfg(test)]
    pub(crate) fn consistent_using(
        &self,
        numeric: &[Var],
        rigids: &[&str],
        work: &mut TypeWork<'_>,
        mut check: impl FnMut(&Self, &mut TypeWork<'_>) -> Result<bool, TypeLimit>,
    ) -> Result<LengthState, TypeLimit> {
        let mut position = 0u64;
        loop {
            if let Some(result) = self.consistency_step_using(
                numeric, rigids, position, work, &mut check,
            )? {
                return Ok(result);
            }
            position = position.checked_add(1).ok_or(TypeLimit)?;
        }
    }

    /// One finite enumeration position. None yields without claiming refusal.
    /// Replayed positions use the same immutable problem and pure physical check.
    #[doc(hidden)]
    pub fn consistency_step_using(
        &self,
        numeric: &[Var],
        rigids: &[&str],
        position: u64,
        work: &mut TypeWork<'_>,
        mut check: impl FnMut(&Self, &mut TypeWork<'_>) -> Result<bool, TypeLimit>,
    ) -> Result<Option<LengthState>, TypeLimit> {
        let mut base = self.copied_using(work)?;
        let state = base.settle_using(work)?;
        if state == LengthState::Inconsistent {
            return Ok(Some(state));
        }
        if position == 0 && state == LengthState::Settled && check(&base, work)?
        {
            return Ok(Some(state));
        }
        let (variables, atoms) =
            base.enumeration_inputs(numeric, rigids, work)?;
        if variables.is_empty() {
            return Ok(Some(
                if state == LengthState::Settled && atoms.is_empty() {
                    LengthState::Inconsistent
                } else {
                    LengthState::Ambiguous
                },
            ));
        }
        if position == 0 {
            return Ok(None);
        }
        let mut remaining = position - 1;
        let stride = atoms.len().checked_add(2).ok_or(TypeLimit)?;
        let width = variables.len().checked_mul(stride).ok_or(TypeLimit)?;
        work.extent(1, width, width)?;
        let mut digits = alloc::vec![0usize;width];
        let mut shell = 0usize;
        loop {
            work.extent(0, 0, width)?;
            let candidate = on_shell_candidate(&digits, stride, shell);
            if remaining == 0 && candidate {
                let mut trial = base.copied_using(work)?;
                let valid = trial.unify_assignment(
                    &variables, &atoms, &digits, stride, work,
                )?;
                if valid
                    && trial.settle_using(work)? == LengthState::Settled
                    && check(&trial, work)?
                {
                    return Ok(Some(LengthState::Settled));
                }
            }
            if remaining == 0 {
                return Ok(None);
            }
            remaining -= 1;
            let carry = advance_digits(&mut digits, stride, shell, work)?;
            if carry {
                shell = shell.checked_add(1).ok_or(TypeLimit)?;
            }
        }
    }

    fn enumeration_inputs(
        &self,
        numeric: &[Var],
        rigids: &[&str],
        work: &mut TypeWork<'_>,
    ) -> Result<(Vec<Var>, Vec<String>), TypeLimit> {
        work.reserve(2, 0, 0)?;
        let mut variables = Vec::new();
        let mut atoms: Vec<String> = Vec::new();
        for atom in rigids {
            work.reserve(0, 0, 1)?;
            for prior in &atoms {
                work.extent(
                    0,
                    0,
                    atom.len().checked_add(prior.len()).ok_or(TypeLimit)?,
                )?;
            }
            if !atoms.iter().any(|prior| prior.as_str() == *atom) {
                let extent = atom.len().checked_add(1).ok_or(TypeLimit)?;
                work.extent(1, extent, extent)?;
                atoms.push(String::from(*atom));
            }
        }
        for var in numeric {
            work.extent(
                0,
                0,
                variables.len().checked_add(1).ok_or(TypeLimit)?,
            )?;
            if var.0 as usize >= self.bindings.len() {
                return Err(TypeLimit);
            }
            let applied = self.apply_using(&Type::Var(*var), work)?;
            if let [Type::Var(var)] = applied.0.as_slice() {
                if !variables.contains(var) {
                    work.reserve(0, 1, 1)?;
                    variables.push(*var);
                }
            }
            Self::numeric_atoms(applied, &mut atoms, work)?;
        }
        for (left, right) in &self.lengths.0 {
            for root in [left, right] {
                Self::numeric_atoms(
                    self.apply_using(root, work)?,
                    &mut atoms,
                    work,
                )?;
            }
        }
        Ok((variables, atoms))
    }

    fn unify_assignment(
        &mut self,
        variables: &[Var],
        atoms: &[String],
        digits: &[usize],
        stride: usize,
        work: &mut TypeWork<'_>,
    ) -> Result<bool, TypeLimit> {
        for (var, row) in variables.iter().zip(digits.chunks_exact(stride)) {
            work.reserve(0, 0, 1)?;
            if row[0] == 0 {
                continue;
            }
            let candidate = assignment_sum(row, atoms, work)?;
            if !self.unify_using(&Type::Var(*var), &candidate.0[0], work)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

fn assignment_sum(
    row: &[usize],
    atoms: &[String],
    work: &mut TypeWork<'_>,
) -> Result<SourceTypes, TypeLimit> {
    work.reserve(1, 0, 0)?;
    let mut terms = SourceTypes::default();
    if row[1] != 0 {
        work.reserve(1, 1, 1)?;
        terms.0.push(Type::Number(
            u64::try_from(row[1]).map_err(|_| TypeLimit)?.into(),
        ));
    }
    for (atom, count) in atoms.iter().zip(&row[2..]) {
        work.reserve(0, 0, 1)?;
        for _ in 0..*count {
            let extent = atom.len().checked_add(1).ok_or(TypeLimit)?;
            work.extent(1, extent, extent)?;
            terms.0.push(Type::Rigid(atom.clone()));
        }
    }
    normalize_sum(terms, work)
}

fn on_shell_candidate(digits: &[usize], stride: usize, shell: usize) -> bool {
    let mut canonical = true;
    let mut assigned = false;
    let mut on_shell = shell == 0;
    for row in digits.chunks_exact(stride) {
        if row[0] == 0 {
            if row[1..].iter().any(|digit| *digit != 0) {
                canonical = false;
                break;
            }
        } else {
            assigned = true;
            on_shell |= row[1..].contains(&shell);
        }
    }
    canonical && assigned && on_shell
}

fn advance_digits(
    digits: &mut [usize],
    stride: usize,
    shell: usize,
    work: &mut TypeWork<'_>,
) -> Result<bool, TypeLimit> {
    let mut carry = true;
    // Each shell visits every partial assignment with coefficients at
    // most shell, then advances; no variable or rigid sum is starved.
    // Width>=2 and >=2(s+1) states per shell cost >=2(S+1)(S+2)
    // total work: finite u64 quotas exhaust before usize shell overflow
    // on supported 32/64-bit targets. Magnitudes themselves stay unbounded.
    for (index, digit) in digits.iter_mut().enumerate() {
        work.reserve(0, 0, 1)?;
        let maximum = if index % stride == 0 { 1 } else { shell };
        if *digit < maximum {
            *digit += 1;
            carry = false;
            break;
        }
        *digit = 0;
    }
    Ok(carry)
}
