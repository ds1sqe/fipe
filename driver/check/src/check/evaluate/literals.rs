//! Constants from literal readers, read casts and written sequences of exact values.
use super::{
    constant::prepare,
    failure::failure,
    machine::{evaluate, Evaluation},
    Checked, Phase,
};
use crate::{
    check::{Error, Evaluated},
    compile, hir,
    resolve::Origin,
    value,
    vm::Fault,
};
use alloc::{string::String, vec::Vec};

/// The literals whose reader runs, and the read casts of written
/// literals, as constants.
pub(super) fn literals(
    unit: &hir::Unit,
    first: usize,
    budget: u64,
    phase: &mut Phase,
    origins: &[Origin],
    checked: Option<Checked<'_>>,
) -> Vec<Error> {
    let nodes: Vec<usize> = {
        let tables = unit.tables();
        (first..tables.nodes.len())
            .filter(|node| {
                !tables.prepared.contains_key(node)
                    && ((compile::runs_reader(&tables, *node)
                        && !compile::host_reader(&tables, *node))
                        || literal_cast(&tables, *node))
            })
            .collect()
    };
    let mut errors = Vec::new();
    for node in nodes {
        let span = unit.tables().nodes[node].span;
        match evaluate(unit, node, budget, checked) {
            Evaluation::Value(value) => {
                prepare(unit, node, &value, phase, checked);
            }
            // A generic body's reader dispatches on its witness when it
            // runs; a reader out of budget runs then too.
            Evaluation::Inactive
            | Evaluation::Unavailable(_)
            | Evaluation::Fault(Fault {
                reason: value::Reason::Budget,
                ..
            }) => phase.code.push(span),
            Evaluation::Fault(fault) => errors.push(failure(
                unit,
                fault,
                (unit.tables().nodes[node].namespace, span),
                Evaluated::Literal {
                    meaning: meaning_label(unit, node),
                },
                origins,
            )),
        }
    }
    errors
}

/// Each bracket of exact elements handed to a program's `sequence`, as
/// a constant (`05-containers.md`): a Fault there is a check error.
pub(super) fn sequences(
    unit: &hir::Unit,
    first: usize,
    budget: u64,
    phase: &mut Phase,
    origins: &[Origin],
    checked: Option<Checked<'_>>,
) -> Vec<Error> {
    let nodes: Vec<usize> = {
        let tables = unit.tables();
        (first..tables.nodes.len())
            .filter(|node| {
                !tables.prepared.contains_key(node)
                    && written_sequence(&tables, *node)
                        .is_some_and(|array| exact(&tables, array))
            })
            .collect()
    };
    let mut errors = Vec::new();
    for node in nodes {
        let span = unit.tables().nodes[node].span;
        match evaluate(unit, node, budget, checked) {
            Evaluation::Value(value) => {
                prepare(unit, node, &value, phase, checked);
            }
            Evaluation::Inactive
            | Evaluation::Unavailable(_)
            | Evaluation::Fault(Fault {
                reason: value::Reason::Budget,
                ..
            }) => phase.code.push(span),
            Evaluation::Fault(fault) => errors.push(failure(
                unit,
                fault,
                (unit.tables().nodes[node].namespace, span),
                Evaluated::Sequence {
                    meaning: meaning_label(unit, node),
                },
                origins,
            )),
        }
    }
    errors
}

/// The array a bracket hands to a program's `sequence`: a call of one
/// spot whose supply is an array written where the call stands.
fn written_sequence(tables: &hir::Tables, node: usize) -> Option<usize> {
    let hir::Kind::Call { supplies, .. } = &tables.nodes[node].kind else {
        return None;
    };
    let [supply] = supplies.as_slice() else {
        return None;
    };
    (matches!(tables.nodes[supply.value].kind, hir::Kind::Array(_))
        && tables.nodes[supply.value].span == tables.nodes[node].span)
        .then_some(supply.value)
}

/// Whether a node is an exact value by its form: a literal the
/// compiler prepares, a prepared node, or a construction of exact parts.
pub(super) fn exact(tables: &hir::Tables, node: usize) -> bool {
    if tables.prepared.contains_key(&node) {
        return true;
    }
    match &tables.nodes[node].kind {
        hir::Kind::Literal { .. } => !compile::runs_reader(tables, node),
        hir::Kind::Array(parts) | hir::Kind::Tuple(parts) => {
            parts.iter().all(|part| exact(tables, *part))
        }
        hir::Kind::Construct { fields, .. } => {
            fields.iter().all(|field| exact(tables, *field))
        }
        hir::Kind::Enter { value, .. } => exact(tables, *value),
        _ => false,
    }
}

/// A cast that may Fault, of a literal, by the prelude's own reader: its
/// verdict is known now. A host's reader is an effect and runs when the
/// cast does.
fn literal_cast(tables: &hir::Tables, node: usize) -> bool {
    let hir::Kind::Cast {
        row: hir::CastRow::Read | hir::CastRow::Number,
        value,
        operation,
        ..
    } = tables.nodes[node].kind
    else {
        return false;
    };
    matches!(tables.nodes[value].kind, hir::Kind::Literal { .. })
        && operation.is_none_or(|operation| {
            compile::prelude_operation(tables, operation)
        })
}

/// The label of a node's meaning, or the type's words when it has none.
fn meaning_label(unit: &hir::Unit, node: usize) -> String {
    let tables = unit.tables();
    match &tables.nodes[node].ty {
        hir::Type::Meaning { index, .. } => {
            tables.meanings[*index].label.clone()
        }
        _ => String::from("its place"),
    }
}
