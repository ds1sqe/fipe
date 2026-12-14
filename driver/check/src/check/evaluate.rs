//! The compile phase: after lowering, the checker runs pure code on
//! exact values on the machine, each evaluation under the full compile
//! budget (`07-checks.md` §Phases).
//!
//! First a literal whose reader runs, a program's `literal` or a read
//! cast of a written literal, becomes a constant; a Fault there is a
//! check error. Then each value demanded at compile time is prepared; one
//! that Faults or cannot be ready within the budget is a check error.
//! Last a test on an exact value is settled: proved, it leaves the plan;
//! refuted, or Faulting, it is a check error; out of budget, it stays
//! open with that reason.

mod constant;
mod demanded;
mod entries;
mod failure;
mod literals;
mod machine;
mod shown;

use super::{Error, Preparation};
use crate::{
    compile::Unavailable, hir, resolve::Origin, token::Span,
    typed::known::Known,
};
use alloc::{string::String, vec::Vec};
use demanded::demanded;
use entries::entries;
use literals::{literals, sequences};

/// An entry the phase proved, by its plan entry, with its value in the
/// language's spelling.
#[derive(Clone, Debug)]
pub struct Proved {
    pub entry: hir::Entry,
    pub value: String,
}

/// What the phase did to a unit.
#[derive(Clone, Debug, Default)]
pub struct Phase {
    pub proved: Vec<Proved>,
    /// Entries left open because the budget ran out.
    pub exhausted: Vec<hir::Entry>,
    /// Values the phase could not evaluate alone, by the span of the
    /// node: what they read from outside themselves.
    pub unavailable: Vec<(Span, Unavailable)>,
    /// Demanded values prepared, by the span of the demand, with what is
    /// known of them now.
    pub prepared: Vec<(Origin, Span, Known)>,
    /// Values computed but kept as code: they hold a closure or a
    /// witness, so they run at their own phase.
    pub code: Vec<Span>,
}

/// Run the compile phase over the nodes a unit emitted from `first` on.
///
/// # Errors
/// A refuted entry, a test that Faults, or an evaluation that reaches a
/// host declaration, as [`Error::Compile`].
pub fn run(
    unit: &mut hir::Unit,
    first: usize,
    budget: u64,
    demands: &[Span],
    origins: &[Origin],
) -> Result<Phase, Vec<Error>> {
    run_with_context(unit, first, budget, demands, origins, None)
}

/// The guarded producer's context and the source it checks.
#[derive(Clone, Copy)]
pub struct Checked<'a> {
    pub context: &'a dyn Preparation,
    pub declarations: &'a crate::decl::Declarations,
    pub sources: crate::resolve::sources::SourceContext<'a>,
}

pub fn run_checked(
    unit: &mut hir::Unit,
    first: usize,
    budget: u64,
    demands: &[Span],
    origins: &[Origin],
    checked: Checked<'_>,
) -> Result<Phase, Vec<Error>> {
    let Checked {
        context,
        declarations,
        sources,
    } = checked;
    if let Err(error) = context.representations(unit, declarations, sources) {
        context.failed(error);
        // The source transaction returns the retained typed preparation error.
        return Err(Vec::new());
    }
    run_with_context(unit, first, budget, demands, origins, Some(checked))
}

fn run_with_context(
    unit: &mut hir::Unit,
    first: usize,
    budget: u64,
    demands: &[Span],
    origins: &[Origin],
    checked: Option<Checked<'_>>,
) -> Result<Phase, Vec<Error>> {
    let mut phase = Phase::default();
    let mut errors =
        literals(unit, first, budget, &mut phase, origins, checked);
    if errors.is_empty() {
        errors = sequences(unit, first, budget, &mut phase, origins, checked);
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let errors =
        demanded(unit, first, budget, demands, &mut phase, origins, checked);
    if !errors.is_empty() {
        return Err(errors);
    }
    entries(unit, first, budget, &mut phase, origins, checked)?;
    Ok(phase)
}

#[cfg(test)]
#[path = "evaluate_tests.rs"]
mod bounded_tests;
