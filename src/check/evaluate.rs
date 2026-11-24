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
use super::{Error, Evaluated};
use crate::{
    compile::{self, Unavailable},
    embed::{Outcome, Request},
    ir,
    limits::known::Known,
    mir,
    resolve::Origin,
    token::Span,
    value::{self, Value},
    vm::{Fault, Machine},
};
use alloc::{boxed::Box, string::String, vec::Vec};

/// An entry the phase proved, by its plan entry, with its value in the
/// language's spelling.
#[derive(Clone, Debug)]
pub struct Proved {
    pub entry: ir::Entry,
    pub value: String,
}

/// What the phase did to a unit.
#[derive(Clone, Debug, Default)]
pub struct Phase {
    pub proved: Vec<Proved>,
    /// Entries left open because the budget ran out.
    pub exhausted: Vec<ir::Entry>,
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

/// One evaluation's end.
enum Evaluation {
    Inactive,
    Value(Value),
    Fault(Fault),
    Unavailable(Unavailable),
}

/// Run the compile phase over the nodes a unit emitted from `first` on.
///
/// # Errors
/// A refuted entry, a test that Faults, or an evaluation that reaches a
/// host declaration, as [`Error::Compile`].
pub fn run(
    unit: &mut ir::Unit,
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
    pub context: &'a crate::admission::producer::CompileContext,
    pub declarations: &'a crate::decl::Declarations,
    pub sources: crate::library::SourceContext<'a>,
}

pub fn run_checked(
    unit: &mut ir::Unit,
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
    unit: &mut ir::Unit,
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

/// The literals whose reader runs, and the read casts of written
/// literals, as constants.
fn literals(
    unit: &ir::Unit,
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
fn sequences(
    unit: &ir::Unit,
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
fn written_sequence(tables: &ir::Tables, node: usize) -> Option<usize> {
    let ir::Kind::Call { supplies, .. } = &tables.nodes[node].kind else {
        return None;
    };
    let [supply] = supplies.as_slice() else {
        return None;
    };
    (matches!(tables.nodes[supply.value].kind, ir::Kind::Array(_))
        && tables.nodes[supply.value].span == tables.nodes[node].span)
        .then_some(supply.value)
}

/// Whether a node is an exact value by its form: a literal the
/// compiler prepares, a prepared node, or a construction of exact parts.
fn exact(tables: &ir::Tables, node: usize) -> bool {
    if tables.prepared.contains_key(&node) {
        return true;
    }
    match &tables.nodes[node].kind {
        ir::Kind::Literal { .. } => !compile::runs_reader(tables, node),
        ir::Kind::Array(parts) | ir::Kind::Tuple(parts) => {
            parts.iter().all(|part| exact(tables, *part))
        }
        ir::Kind::Construct { fields, .. } => {
            fields.iter().all(|field| exact(tables, *field))
        }
        ir::Kind::Enter { value, .. } => exact(tables, *value),
        _ => false,
    }
}

/// A cast that may Fault, of a literal, by the prelude's own reader: its
/// verdict is known now. A host's reader is an effect and runs when the
/// cast does.
fn literal_cast(tables: &ir::Tables, node: usize) -> bool {
    let ir::Kind::Cast {
        row: ir::CastRow::Read | ir::CastRow::Number,
        value,
        operation,
        ..
    } = tables.nodes[node].kind
    else {
        return false;
    };
    matches!(tables.nodes[value].kind, ir::Kind::Literal { .. })
        && operation.is_none_or(|operation| {
            compile::prelude_operation(tables, operation)
        })
}

/// The label of a node's meaning, or the type's words when it has none.
fn meaning_label(unit: &ir::Unit, node: usize) -> String {
    let tables = unit.tables();
    match &tables.nodes[node].ty {
        ir::Type::Meaning { index, .. } => {
            tables.meanings[*index].label.clone()
        }
        _ => String::from("its place"),
    }
}

/// Keep a computed value as the node's constant, when it is one.
fn prepared_constant(
    value: &Value,
    checked: Option<Checked<'_>>,
) -> Option<ir::Constant> {
    match constant_with_meter(
        value,
        checked.map(|checked| checked.context.meter()),
    ) {
        Ok(constant) => constant,
        Err(bound) => {
            checked
                .expect("only bounded conversion fails")
                .context
                .failed(crate::admission::PrepareError::LimitExceeded {
                    bound,
                });
            None
        }
    }
}
fn prepare(
    unit: &ir::Unit,
    node: usize,
    value: &Value,
    phase: &mut Phase,
    checked: Option<Checked<'_>>,
) {
    if let Some(constant) = prepared_constant(value, checked) {
        unit.tables.borrow_mut().prepared.insert(node, constant);
    } else {
        phase.code.push(unit.tables().nodes[node].span);
    }
}

/// Each `Compile (value)` and each value a binding's place demands at
/// compile time, prepared.
fn demanded(
    unit: &ir::Unit,
    first: usize,
    budget: u64,
    demands: &[Span],
    phase: &mut Phase,
    origins: &[Origin],
    checked: Option<Checked<'_>>,
) -> Vec<Error> {
    let nodes: Vec<usize> = {
        let tables = unit.tables();
        let mut nodes: Vec<usize> = (first..tables.nodes.len())
            .filter(|node| {
                matches!(
                    tables.nodes[*node].kind,
                    ir::Kind::Timing {
                        phase: ir::Phase::Compile,
                        value,
                    } if !exact(&tables, value)
                )
            })
            .collect();
        for span in demands {
            let Some(mut node) = (first..tables.nodes.len()).find(|node| {
                tables.nodes[*node].span == *span
                    && origins[tables.nodes[*node].namespace] == Origin::This
            }) else {
                continue;
            };
            while let ir::Kind::Enter { value, .. } = tables.nodes[node].kind {
                node = value;
            }
            if !exact(&tables, node) && !nodes.contains(&node) {
                nodes.push(node);
            }
        }
        nodes.retain(|node| !tables.prepared.contains_key(node));
        nodes
    };
    let mut errors = Vec::new();
    for node in nodes {
        let span = unit.tables().nodes[node].span;
        // Demands name original reserved expressions or Timing nodes, not
        // generated marked receiving adapters.
        match evaluate_context(unit, node, budget, &[], checked) {
            Evaluation::Value(value) => {
                prepare(unit, node, &value, phase, checked);
                match known(
                    &value,
                    &unit.tables(),
                    checked.map(|checked| checked.context.meter()),
                ) {
                    Ok(known) => phase.prepared.push((
                        origins[unit.tables().nodes[node].namespace].clone(),
                        span,
                        known,
                    )),
                    Err(error) => checked
                        .expect("only checked preparation can refuse")
                        .context
                        .failed(error),
                }
            }
            Evaluation::Inactive => {
                unreachable!("standalone demand has no marked context")
            }
            Evaluation::Unavailable(what) => {
                phase.unavailable.push((span, what));
            }
            // A demanded value that cannot be ready is a check error
            // (`07-checks.md` §Timing), the budget's end included.
            Evaluation::Fault(fault) => {
                errors.push(failure(
                    unit,
                    fault,
                    (unit.tables().nodes[node].namespace, span),
                    Evaluated::Demand,
                    origins,
                ));
            }
        }
    }
    errors
}

/// The check error of a Fault met while settling `what` at `span`. A
/// refuted entry inside the evaluated code is reported against its own
/// limit, a refuted divisor as a division by zero, each at its own place
/// when that lies inside `span`.
fn failure(
    unit: &ir::Unit,
    fault: Fault,
    (namespace, span): (usize, Span),
    what: Evaluated,
    origins: &[Origin],
) -> Error {
    let requested = &origins[namespace];
    let actual = &origins[fault.namespace];
    // Accepted Session lines share one source coordinate domain.
    let session_source =
        |origin: &Origin| matches!(origin, Origin::This | Origin::Line(_));
    let foreign = requested != actual
        && !(session_source(requested) && session_source(actual));
    let origin =
        origins[if foreign { fault.namespace } else { namespace }].clone();
    let at = if foreign || super::within(fault.span, span) {
        fault.span
    } else {
        span
    };
    let value::Reason::Failed { entry, value } = &fault.reason else {
        return Error::Compile {
            origin,
            span: if foreign { at } else { span },
            what,
            reason: fault.reason,
        };
    };
    let tables = unit.tables();
    let entry = &tables.entries[*entry];
    if matches!(entry.predicate, ir::Predicate::Nonzero { .. }) {
        return Error::Compile {
            origin,
            span: at,
            what,
            reason: value::Reason::DivideByZero,
        };
    }
    Error::Compile {
        origin,
        span: at,
        what: Evaluated::Entry {
            limit: entry.label.clone(),
            value: Some(value.clone()),
        },
        reason: fault.reason.clone(),
    }
}

fn rendered(
    value: &Value,
    tables: &ir::Tables,
    meter: Option<&crate::admission::RunMeter>,
) -> Result<String, crate::admission::PrepareError> {
    let Some(meter) = meter else {
        return Ok(value::structural::show(value, tables));
    };
    value::structural::show_with(value, tables, &mut |amount| {
        meter.reserve(amount).map_err(|_| value::Reason::Budget)
    })
    .map_err(|_| {
        meter.exhausted().map_or_else(
            || crate::admission::PrepareError::InvalidSource {
                site: Span::default(),
            },
            |bound| crate::admission::PrepareError::LimitExceeded { bound },
        )
    })
}
fn shown(
    value: &Value,
    tables: &ir::Tables,
    checked: Option<Checked<'_>>,
) -> String {
    match rendered(
        value,
        tables,
        checked.map(|checked| checked.context.meter()),
    ) {
        Ok(shown) => shown,
        Err(error) => {
            checked
                .expect("only checked rendering refuses")
                .context
                .failed(error);
            String::new()
        }
    }
}

/// What is known of a prepared value: an `Integer`'s exact range, a
/// `Bool`, else the value in the language's spelling.
fn known(
    value: &Value,
    tables: &ir::Tables,
    meter: Option<&crate::admission::RunMeter>,
) -> Result<Known, crate::admission::PrepareError> {
    use crate::limits::known::{Integer, Range};
    if let Some(meter) = meter {
        let limbs = match value {
            Value::Big(big) => big.magnitude.bit_length().div_ceil(64),
            Value::Int(n) => usize::from(*n != 0),
            _ => 0,
        };
        if matches!(value, Value::Big(_) | Value::Int(_)) {
            // The exact range owns two independent magnitude copies.
            let edges = limbs
                .checked_mul(2)
                .and_then(|n| n.checked_add(4))
                .ok_or(crate::admission::PrepareError::LimitExceeded {
                    bound: crate::admission::RunBound::Edges,
                })?;
            meter
                .reserve(crate::admission::Charges {
                    nodes: 8,
                    edges,
                    members: 0,
                    work: u64::try_from(edges).unwrap_or(u64::MAX),
                })
                .map_err(|bound| {
                    crate::admission::PrepareError::LimitExceeded { bound }
                })?;
        }
    }
    Ok(match value {
        Value::Int(n) => Known {
            range: Some(Range::exact(Integer::new(
                *n < 0,
                crate::token::Magnitude::from(n.unsigned_abs()),
            ))),
            ..Known::default()
        },
        Value::Big(big) => Known {
            range: Some(Range::exact(Integer::new(
                big.negative,
                big.magnitude.clone(),
            ))),
            ..Known::default()
        },
        Value::Record(record)
            if tables.meanings[record.meaning].label == "Bool"
                && record.fields.is_empty() =>
        {
            Known {
                boolean: Some(
                    tables.meanings[record.meaning].constructors
                        [record.constructor]
                        .label
                        == "True",
                ),
                ..Known::default()
            }
        }
        _ => Known {
            exact: Some(rendered(value, tables, meter)?),
            ..Known::default()
        },
    })
}

/// Settle each plan entry of the unit on an exact value.
fn entries(
    unit: &mut ir::Unit,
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
        if entry.reason != ir::Reason::CompileTimeEvaluation {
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
                    ir::Kind::Block(alloc::vec![value]);
                phase.proved.push(Proved {
                    entry,
                    value: shown,
                });
            }
            Settled::Exhausted => {
                unit.tables.borrow_mut().entries[index].reason =
                    ir::Reason::CompileBudget;
                let entry = ir::Entry {
                    reason: ir::Reason::CompileBudget,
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
    unit: &ir::Unit,
    (node, value): (usize, usize),
    (index, entry): (usize, &ir::Entry),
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
    let original_left = contexts.iter().any(|context| matches!(unit.tables().nodes[*context].kind, ir::Kind::Marked { left, .. } if left == value));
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
    unit: &ir::Unit,
    first: usize,
    entry: usize,
) -> Option<(usize, usize)> {
    let tables = unit.tables();
    tables.nodes[first..]
        .iter()
        .enumerate()
        .find_map(|(offset, node)| match node.kind {
            ir::Kind::Enter { entry: e, value } if e == entry => {
                Some((first + offset, value))
            }
            _ => None,
        })
}

/// Run one node of the unit alone, on a fresh machine with the full
/// budget.
fn evaluate(
    unit: &ir::Unit,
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

#[allow(
    clippy::too_many_lines,
    reason = "one prepare, run and settle sequence over a single machine"
)]
fn evaluate_context(
    unit: &ir::Unit,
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
    let (program, shapes) = if let Some(checked) = checked {
        match compile::admission::evaluation(
            unit,
            node,
            contexts,
            checked.context.shared_meter(),
        ) {
            Ok(compiled) => (compiled.program, compiled.shapes),
            Err(compile::admission::EvaluationError::Unavailable(what)) => {
                return Evaluation::Unavailable(what)
            }
            Err(compile::admission::EvaluationError::Limit(bound)) => {
                checked.context.failed(
                    crate::admission::PrepareError::LimitExceeded { bound },
                );
                let tables = unit.tables();
                return Evaluation::Fault(Fault {
                    span: tables.nodes[node].span,
                    namespace: tables.nodes[node].namespace,
                    reason: value::Reason::Budget,
                });
            }
        }
    } else {
        let lowered = if contexts.is_empty() {
            compile::evaluation(unit, node)
        } else {
            compile::contextual_evaluation(unit, node, contexts)
        };
        match lowered {
            Ok(program) => (program, Vec::new()),
            Err(what) => return Evaluation::Unavailable(what),
        }
    };
    let mut machine = Machine::new(Some(budget));
    machine.ordinary_resources = unit.assessment.is_some_and(|proof| {
        use crate::compile::resources::Ingress;
        matches!(proof.ingress, Ingress::Ordinary | Ingress::Data)
    });
    let outcome = if let Some(checked) = checked {
        match crate::vm::admission::evaluate_prepared(
            &mut machine,
            &program,
            |machine, program, mapping| {
                crate::vm::admission::install_shapes(
                    machine,
                    program,
                    mapping,
                    &shapes,
                    checked.context.meter(),
                )?;
                checked.context.install(
                    machine,
                    program,
                    checked.declarations,
                    checked.sources,
                )
            },
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                checked.context.failed(error);
                return Evaluation::Fault(Machine::fault(
                    &program,
                    node,
                    value::Reason::Host("checked preparation failed".into()),
                ));
            }
        }
    } else {
        machine.run(&program)
    };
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
            let reason = value::Reason::Host(host_reached(&program, &request));
            let _ = machine.abandon();
            Evaluation::Fault(Machine::fault(&program, node, reason))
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

/// A value as a constant of the unit; `None` when it holds a closure or
/// a witness, which stay code.
#[cfg(test)]
fn constant(value: &Value) -> Option<ir::Constant> {
    constant_with_meter(value, None)
        .expect("ordinary constant conversion is unbounded")
}

#[allow(
    clippy::too_many_lines,
    reason = "one worklist conversion with an arm per value variant"
)]
fn constant_with_meter(
    value: &Value,
    meter: Option<&crate::admission::RunMeter>,
) -> Result<Option<ir::Constant>, crate::admission::RunBound> {
    use crate::admission::{producer::Constants, RunBound};
    enum Job<'a> {
        Read(&'a Value),
        Finish(&'a Value, usize),
    }
    let pay = |nodes, edges, work| -> Result<(), RunBound> {
        if let Some(meter) = meter {
            meter.nodes(nodes)?;
            meter.edges(edges)?;
            meter.work(work)?;
        }
        Ok(())
    };
    pay(0, 1, 0)?;
    let mut pending = alloc::vec![Job::Read(value)];
    let mut done = Constants::default();
    while let Some(job) = pending.pop() {
        pay(0, 0, 1)?;
        match job {
            Job::Read(value) => {
                pay(1, 1, 0)?;
                let constant = match value {
                    Value::Unit => ir::Constant::Unit,
                    Value::Int(n) => ir::Constant::Integer {
                        negative: *n < 0,
                        magnitude: crate::token::Magnitude::from(
                            n.unsigned_abs(),
                        ),
                    },
                    Value::Big(big) => {
                        pay(
                            0,
                            0,
                            u64::try_from(
                                big.magnitude.bit_length().div_ceil(64),
                            )
                            .map_err(|_| RunBound::Work)?,
                        )?;
                        ir::Constant::Integer {
                            negative: big.negative,
                            magnitude: big.magnitude.clone(),
                        }
                    }
                    Value::F32(n) => ir::Constant::F32(n.to_bits()),
                    Value::F64(n) => ir::Constant::F64(n.to_bits()),
                    Value::Text(text) => {
                        pay(
                            0,
                            text.len(),
                            u64::try_from(text.len())
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        ir::Constant::Text(String::clone(text))
                    }
                    Value::Seq(parts) | Value::Tuple(parts) => {
                        pay(
                            0,
                            parts
                                .len()
                                .checked_add(1)
                                .ok_or(RunBound::Edges)?,
                            0,
                        )?;
                        pending.push(Job::Finish(value, parts.len()));
                        pending.extend(parts.iter().rev().map(Job::Read));
                        continue;
                    }
                    Value::Record(record) => {
                        pay(
                            0,
                            record
                                .fields
                                .len()
                                .checked_add(1)
                                .ok_or(RunBound::Edges)?,
                            0,
                        )?;
                        pending.push(Job::Finish(value, record.fields.len()));
                        pending
                            .extend(record.fields.iter().rev().map(Job::Read));
                        continue;
                    }
                    Value::Packed(packed) => {
                        pay(0, 2, 0)?;
                        pending.push(Job::Finish(value, 1));
                        pending.push(Job::Read(packed.value()));
                        continue;
                    }
                    Value::Resource(_)
                    | Value::Function(_)
                    | Value::Meaning(_) => return Ok(None),
                };
                done.0.push(constant);
            }
            Job::Finish(value, count) => {
                let mut parts =
                    Constants(done.0.split_off(done.0.len() - count));
                let constant = match value {
                    Value::Seq(_) => {
                        ir::Constant::Sequence(core::mem::take(&mut parts.0))
                    }
                    Value::Tuple(_) => {
                        ir::Constant::Tuple(core::mem::take(&mut parts.0))
                    }
                    Value::Record(record) => ir::Constant::Record {
                        meaning: record.meaning,
                        constructor: record.constructor,
                        fields: core::mem::take(&mut parts.0),
                    },
                    Value::Packed(packed) => {
                        let (source, target) = packed.roots();
                        ir::Constant::Packed {
                            source,
                            target,
                            value: Box::new(
                                parts.0.pop().expect("packed payload"),
                            ),
                        }
                    }
                    Value::Unit
                    | Value::Int(_)
                    | Value::Big(_)
                    | Value::F32(_)
                    | Value::F64(_)
                    | Value::Text(_)
                    | Value::Resource(_)
                    | Value::Function(_)
                    | Value::Meaning(_) => {
                        unreachable!("leaf has no finish job")
                    }
                };
                done.0.push(constant);
            }
        }
    }
    Ok(done.0.pop())
}

#[cfg(test)]
mod bounded_tests {
    use super::*;
    use crate::admission::{
        producer::Constants, RunBound, RunLimits, RunMeter,
    };
    use alloc::rc::Rc;

    #[test]
    fn exact_big_range_reserves_both_copies_before_preparation() {
        let source = "9".repeat(512);
        let module = crate::parse::parse(crate::lex::lex(&source)).unwrap();
        let unit = crate::check::check(
            &module,
            &crate::decl::Declarations::new(),
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let program = compile::compile(&unit);
        let mut machine = Machine::new(None);
        let Outcome::Done(Ok(value @ Value::Big(_))) = machine.run(&program)
        else {
            panic!("genuine large Integer source")
        };
        let expected = known(&value, &program.tables.borrow(), None).unwrap();
        let meter = RunMeter::new(RunLimits::default());
        let actual =
            known(&value, &program.tables.borrow(), Some(&meter)).unwrap();
        assert_eq!(actual.range, expected.range);
        let exact = meter.charges();
        assert!(known(
            &value,
            &program.tables.borrow(),
            Some(&RunMeter::new(RunLimits {
                nodes: exact.nodes,
                edges: exact.edges,
                members: 0,
                work: exact.work
            }))
        )
        .is_ok());
        for (limits, bound) in [
            (
                RunLimits {
                    nodes: exact.nodes - 1,
                    ..RunLimits::default()
                },
                RunBound::Nodes,
            ),
            (
                RunLimits {
                    edges: exact.edges - 1,
                    ..RunLimits::default()
                },
                RunBound::Edges,
            ),
            (
                RunLimits {
                    work: exact.work - 1,
                    ..RunLimits::default()
                },
                RunBound::Work,
            ),
            (
                RunLimits {
                    work: 0,
                    ..RunLimits::default()
                },
                RunBound::Work,
            ),
        ] {
            assert!(
                matches!(known(&value, &program.tables.borrow(), Some(&RunMeter::new(limits))), Err(crate::admission::PrepareError::LimitExceeded { bound: actual }) if actual == bound)
            );
        }
    }

    #[test]
    fn compile_constant_copy_is_iterative_and_checks_each_limit() {
        let value = Value::Tuple(Rc::new(alloc::vec![
            Value::text("constant"),
            Value::Int(7)
        ]));
        let meter = RunMeter::new(RunLimits::default());
        let copied =
            constant_with_meter(&value, Some(&meter)).unwrap().unwrap();
        assert_eq!(Some(copied.clone()), constant(&value));
        let exact = meter.charges();
        drop(Constants(alloc::vec![copied]));
        assert!(constant_with_meter(
            &value,
            Some(&RunMeter::new(RunLimits {
                nodes: exact.nodes,
                edges: exact.edges,
                members: 0,
                work: exact.work
            }))
        )
        .is_ok());
        for limits in [
            RunLimits {
                nodes: exact.nodes - 1,
                ..RunLimits::default()
            },
            RunLimits {
                edges: exact.edges - 1,
                ..RunLimits::default()
            },
            RunLimits {
                work: exact.work - 1,
                ..RunLimits::default()
            },
        ] {
            assert!(constant_with_meter(&value, Some(&RunMeter::new(limits)))
                .is_err());
        }
        let mut dag = Value::Int(1);
        for _ in 0..48 {
            dag = Value::Tuple(Rc::new(alloc::vec![dag.clone(), dag]));
        }
        assert!(constant_with_meter(
            &dag,
            Some(&RunMeter::new(RunLimits {
                nodes: 128,
                ..RunLimits::default()
            }))
        )
        .is_err());
    }
}
