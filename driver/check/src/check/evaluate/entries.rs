//! Settling plan entries on exact values.
use super::{
    constant::prepared_constant,
    failure::failure,
    machine::{evaluate_context, Evaluation},
    shown::shown,
    Checked, Phase, Proved,
};
use crate::{
    check::{Error, Evaluated},
    compile::{self, Unavailable},
    hir,
    resolve::Origin,
    value,
    vm::Fault,
};
use alloc::{string::String, vec::Vec};

/// Settle each plan entry of the unit on an exact value.
pub(super) fn entries(
    unit: &mut hir::Unit,
    first: usize,
    budget: u64,
    phase: &mut Phase,
    origins: &[Origin],
    checked: Option<Checked<'_>>,
) -> Result<(), Vec<Error>> {
    let mut errors = Vec::new();
    let entry_start = unit.tables().entries.len() - unit.plan.len();
    let mut plan = Vec::new();
    for (position, entry) in
        core::mem::take(&mut unit.plan).into_iter().enumerate()
    {
        let index = entry_start + position;
        if entry.reason != hir::Reason::CompileTimeEvaluation {
            plan.push(entry);
            continue;
        }
        let Some((node, value)) = enter_node(unit, first, index) else {
            plan.push(entry);
            continue;
        };
        match settle(
            unit,
            (node, value),
            (index, &entry),
            budget,
            origins,
            checked,
        ) {
            Settled::Inactive => plan.push(entry),
            Settled::Proved(shown) => {
                // The entry leaves the node; its value stays the one child.
                unit.tables.borrow_mut().nodes[node].kind =
                    hir::Kind::Block(alloc::vec![value]);
                phase.proved.push(Proved {
                    entry,
                    value: shown,
                });
            }
            Settled::Exhausted => {
                unit.tables.borrow_mut().entries[index].reason =
                    hir::Reason::CompileBudget;
                let entry = hir::Entry {
                    reason: hir::Reason::CompileBudget,
                    ..entry
                };
                phase.exhausted.push(entry.clone());
                plan.push(entry);
            }
            Settled::Unavailable(what) => {
                let span = unit.tables().nodes[value].span;
                phase.unavailable.push((span, what));
                plan.push(entry);
            }
            Settled::Failed(error) => {
                errors.push(error);
                plan.push(entry);
            }
        }
    }
    unit.plan = plan;
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// How an entry ended in the phase.
enum Settled {
    Inactive,
    Proved(String),
    Exhausted,
    Unavailable(Unavailable),
    Failed(Error),
}

/// Evaluate an entry's value, prepare it when it is a constant, then
/// run the entry's test on it.
fn settle(
    unit: &hir::Unit,
    (node, value): (usize, usize),
    (index, entry): (usize, &hir::Entry),
    budget: u64,
    origins: &[Origin],
    checked: Option<Checked<'_>>,
) -> Settled {
    let span = unit.tables().nodes[value].span;
    let limit = |value| Evaluated::Entry {
        limit: entry.label.clone(),
        value,
    };
    let contexts = match compile::marked_contexts(&unit.tables(), node) {
        Ok(c) => c,
        Err(what) => return Settled::Unavailable(what),
    };
    let computed =
        match evaluate_context(unit, value, budget, &contexts, checked) {
            Evaluation::Inactive => return Settled::Inactive,
            Evaluation::Value(computed) => computed,
            Evaluation::Fault(Fault {
                reason: value::Reason::Budget,
                ..
            }) => return Settled::Exhausted,
            Evaluation::Fault(fault) => {
                return Settled::Failed(failure(
                    unit,
                    fault,
                    (unit.tables().nodes[value].namespace, span),
                    limit(None),
                    origins,
                ))
            }
            Evaluation::Unavailable(what) => return Settled::Unavailable(what),
        };
    let shown = shown(&computed, &unit.tables(), checked);
    let original_left = contexts.iter().any(|context| matches!(unit.tables().nodes[*context].kind, hir::Kind::Marked { left, .. } if left == value));
    if !original_left {
        if let Some(constant) = prepared_constant(&computed, checked) {
            unit.tables.borrow_mut().prepared.insert(value, constant);
        }
    }
    // A value holding a closure stays code; the test runs on it again.
    match evaluate_context(unit, node, budget, &contexts, checked) {
        Evaluation::Inactive => Settled::Inactive,
        Evaluation::Value(_) => Settled::Proved(shown),
        Evaluation::Fault(Fault {
            reason: value::Reason::Budget,
            ..
        }) => Settled::Exhausted,
        // A refuted entry inside the test is reported against its own
        // limit.
        Evaluation::Fault(
            fault @ Fault {
                reason: value::Reason::Failed { .. },
                ..
            },
        ) if !matches!(
            fault.reason,
            value::Reason::Failed { entry: refuted, .. } if refuted == index
        ) =>
        {
            Settled::Failed(failure(
                unit,
                fault,
                (entry.namespace, entry.span),
                limit(Some(shown)),
                origins,
            ))
        }
        // A test that Faults has failed (`07-checks.md` §What is known
        // 1); the reason says why.
        Evaluation::Fault(fault) => Settled::Failed(failure(
            unit,
            fault,
            (entry.namespace, entry.span),
            limit(Some(shown)),
            origins,
        )),
        Evaluation::Unavailable(what) => Settled::Unavailable(what),
    }
}

/// The `Enter` node of a plan entry among the unit's own nodes, with the
/// node of the value it enters.
fn enter_node(
    unit: &hir::Unit,
    first: usize,
    entry: usize,
) -> Option<(usize, usize)> {
    let tables = unit.tables();
    tables.nodes[first..]
        .iter()
        .enumerate()
        .find_map(|(offset, node)| match node.kind {
            hir::Kind::Enter { entry: e, value } if e == entry => {
                Some((first + offset, value))
            }
            _ => None,
        })
}
