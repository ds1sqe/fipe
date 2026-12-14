//! Running one node alone on a fresh machine under the full compile budget.
use super::Checked;
use crate::{
    capture::requirements,
    compile::{
        self,
        admission::{evaluation, Compiled, EvaluationError},
        Unavailable,
    },
    embed::{Outcome, Request},
    hir,
    meter::PrepareError,
    mir,
    value::{self, Value},
    vm::{Fault, Machine},
};
use alloc::{string::String, vec::Vec};

/// One evaluation's end.
pub(super) enum Evaluation {
    Inactive,
    Value(Value),
    Fault(Fault),
    Unavailable(Unavailable),
}

/// Run one node of the unit alone, on a fresh machine with the full
/// budget.
pub(super) fn evaluate(
    unit: &hir::Unit,
    node: usize,
    budget: u64,
    checked: Option<Checked<'_>>,
) -> Evaluation {
    let contexts = match compile::marked_contexts(&unit.tables(), node) {
        Ok(c) => c,
        Err(what) => return Evaluation::Unavailable(what),
    };
    evaluate_context(unit, node, budget, &contexts, checked)
}

pub(super) fn evaluate_context(
    unit: &hir::Unit,
    node: usize,
    budget: u64,
    contexts: &[usize],
    checked: Option<Checked<'_>>,
) -> Evaluation {
    if checked.is_some_and(|checked| checked.context.is_failed()) {
        return Evaluation::Fault({
            let tables = unit.tables();
            Fault {
                span: tables.nodes[node].span,
                namespace: tables.nodes[node].namespace,
                reason: value::Reason::Host(
                    "checked preparation failed".into(),
                ),
            }
        });
    }

    let compiled = match lower(unit, node, contexts, checked) {
        Ok(compiled) => compiled,
        Err(end) => return end,
    };
    let mut machine = fresh_machine(unit, budget);
    let outcome = if let Some(checked) = checked {
        match run_prepared(&mut machine, &compiled, checked) {
            Ok(outcome) => outcome,
            Err(error) => {
                checked.context.failed(error);
                return Evaluation::Fault(Machine::fault(
                    &compiled.program,
                    node,
                    value::Reason::Host("checked preparation failed".into()),
                ));
            }
        }
    } else {
        machine.run(&compiled.program)
    };
    ended(&mut machine, &compiled.program, node, contexts, outcome)
}

fn lower(
    unit: &hir::Unit,
    node: usize,
    contexts: &[usize],
    checked: Option<Checked<'_>>,
) -> Result<Compiled, Evaluation> {
    if let Some(checked) = checked {
        let meter = checked.context.shared_meter();
        return match evaluation(unit, node, contexts, meter, requirements) {
            Ok(compiled) => Ok(compiled),
            Err(EvaluationError::Unavailable(what)) => {
                Err(Evaluation::Unavailable(what))
            }
            Err(EvaluationError::Limit(bound)) => {
                checked.context.failed(
                    crate::meter::PrepareError::LimitExceeded { bound },
                );
                let tables = unit.tables();
                Err(Evaluation::Fault(Fault {
                    span: tables.nodes[node].span,
                    namespace: tables.nodes[node].namespace,
                    reason: value::Reason::Budget,
                }))
            }
        };
    }
    let program = if contexts.is_empty() {
        compile::evaluation(unit, node, requirements)
    } else {
        compile::contextual_evaluation(unit, node, contexts, requirements)
    }
    .map_err(Evaluation::Unavailable)?;
    Ok(Compiled {
        program,
        shapes: Vec::new(),
    })
}

fn fresh_machine(unit: &hir::Unit, budget: u64) -> Machine {
    let mut machine = Machine::new(Some(budget));
    machine.ordinary_resources = unit.assessment.is_some_and(|proof| {
        use crate::hir::Ingress;
        matches!(proof.ingress, Ingress::Ordinary | Ingress::Data)
    });
    machine
}

fn run_prepared(
    machine: &mut Machine,
    compiled: &Compiled,
    checked: Checked<'_>,
) -> Result<Outcome<Result<Value, Fault>>, PrepareError> {
    crate::vm::retained::evaluate_prepared(
        machine,
        &compiled.program,
        |machine, program, mapping| {
            crate::vm::retained::install_shapes(
                machine,
                program,
                mapping,
                &compiled.shapes,
                checked.context.meter(),
            )?;
            checked.context.install(
                machine,
                program,
                checked.declarations,
                checked.sources,
            )
        },
    )
}

fn ended(
    machine: &mut Machine,
    program: &mir::Program,
    node: usize,
    contexts: &[usize],
    outcome: Outcome<Result<Value, Fault>>,
) -> Evaluation {
    match outcome {
        Outcome::Done(Ok(mut value)) => {
            if !contexts.is_empty() {
                let Value::Tuple(parts) = value else {
                    unreachable!("context envelope")
                };
                match parts.as_slice() {
                    [] => return Evaluation::Inactive,
                    [active] => value = active.clone(),
                    _ => unreachable!("context envelope arity"),
                }
            }
            Evaluation::Value(value)
        }
        Outcome::Done(Err(fault)) => Evaluation::Fault(fault),
        Outcome::Request(Request::Call { declaration, .. })
            if !contexts.is_empty() =>
        {
            let _ = machine.abandon();
            Evaluation::Unavailable(Unavailable::Host(declaration))
        }
        // Purity is checked before the phase runs; what that check let
        // through is reported here, never run and never left for run time.
        Outcome::Request(request) => {
            let reason = value::Reason::Host(host_reached(program, &request));
            let _ = machine.abandon();
            Evaluation::Fault(Machine::fault(program, node, reason))
        }
    }
}

/// What a compile-phase evaluation that asked for the host is told.
fn host_reached(program: &mir::Program, request: &Request) -> String {
    let label = match request {
        Request::Call { declaration, .. } => {
            let tables = program.tables.borrow();
            let declaration = &tables.declarations[*declaration];
            alloc::format!(
                "{}.{}",
                tables.namespaces[declaration.namespace],
                declaration.label
            )
        }
        Request::File { stem } => stem.clone(),
    };
    alloc::format!("the compile phase reached the host at {label}")
}
