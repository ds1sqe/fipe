//! Compile-phase evaluation of one node and the value of a prepared constant.
use super::{
    admission, outcomes, stored, Builder, Capture, Lowered, Lowering,
    Unavailable,
};
use crate::{
    hir::{self, owned::Forest},
    meter::{RunBound, RunMeter},
    mir::{self, dispatch::charge, Terminator},
    value::{
        resource::{self, DataCharge, Values},
        Packed, Record, Value,
    },
};
use alloc::{rc::Rc, vec::Vec};

/// Lower one node of a unit as the main of a program, for the compile
/// phase, without running module inits. A simple name binding outside
/// the node can supply its value from the definition's body.
///
/// # Errors
/// Returns the first unavailable dependency found while lowering the node.
///
/// # Panics
/// Panics if a checker invariant is broken or `capture` returns a bound.
#[doc(hidden)]
pub fn evaluation(
    unit: &hir::Unit,
    node: usize,
    capture: Capture,
) -> Result<mir::Program, Unavailable> {
    ordinary_evaluation(unit, node, &[], capture)
}
fn ordinary_evaluation(
    unit: &hir::Unit,
    node: usize,
    contexts: &[usize],
    capture: Capture,
) -> Result<mir::Program, Unavailable> {
    match lower_evaluation(unit, node, contexts, None, capture) {
        Ok(compiled) => Ok(compiled.program),
        Err(admission::EvaluationError::Unavailable(what)) => Err(what),
        Err(admission::EvaluationError::Limit(_)) => {
            unreachable!("ordinary lowering has no admission limit")
        }
    }
}
pub(super) fn lower_evaluation(
    unit: &hir::Unit,
    node: usize,
    contexts: &[usize],
    meter: Option<Rc<crate::meter::RunMeter>>,
    capture: Capture,
) -> Result<admission::Compiled, admission::EvaluationError> {
    let tables = unit.tables();
    let mut lowering = Lowering::new(
        &tables,
        stored(&tables, true, meter.as_deref())?,
        meter,
    )?;
    lowering.evaluating = true;
    let main = if contexts.is_empty() {
        lowering.lines(&[node])?
    } else {
        let result = Forest(alloc::vec![outcomes::context_type(
            &lowering, node, contexts
        )?]);
        let result_copy = lowering.copied_type(&result.0[0])?;
        let mut builder = Builder::new(
            &mut lowering,
            node,
            result_copy,
            Vec::new(),
            Vec::new(),
        )?;
        let value = builder.contextual_target(node, contexts, &result.0[0])?;
        builder.place(value, Some(0), node)?;
        builder.terminate(Terminator::Return, node)?;
        builder.finish(None)?
    };
    let mut program =
        lowering.program(unit, Vec::new(), main, None, Some(capture))?;
    if let Some(what) = lowering.unavailable.get() {
        if lowering.admission_meter.is_some() {
            mir::shape::drain_program(&mut program);
        }
        return Err(admission::EvaluationError::Unavailable(what));
    }
    admission::finish(program, &mut lowering)
        .map_err(admission::EvaluationError::Limit)
}

enum Job<'a> {
    Read(&'a hir::Constant),
    Finish(&'a hir::Constant, usize),
}

/// The runtime value of a prepared constant, through the original checked policy.
#[doc(hidden)]
pub fn constant_value(
    root: &hir::Constant,
    meter: Option<&Rc<crate::meter::RunMeter>>,
) -> Lowered<Value> {
    charge(meter, 0, 1, 1)?;
    let mut pending = alloc::vec![Job::Read(root)];
    let mut done = Values::default();
    while let Some(job) = pending.pop() {
        charge(meter, 0, 0, 1)?;
        match job {
            Job::Read(constant) => {
                read_constant(constant, &mut pending, &mut done, meter)?;
            }
            Job::Finish(constant, count) => {
                finish_constant(constant, count, &mut done, meter)?;
            }
        }
    }
    Ok(done.0.pop().expect("one prepared value"))
}

fn read_constant<'a>(
    constant: &'a hir::Constant,
    pending: &mut Vec<Job<'a>>,
    done: &mut Values,
    meter: Option<&Rc<RunMeter>>,
) -> Lowered<()> {
    charge(meter, 1, 1, 0)?;
    let value = match constant {
        hir::Constant::Unit => Value::Unit,
        hir::Constant::Integer {
            negative,
            magnitude,
        } => {
            let limbs = magnitude.bit_length().div_ceil(64);
            charge(
                meter,
                0,
                limbs,
                u64::try_from(limbs).map_err(|_| RunBound::Work)?,
            )?;
            Value::integer(*negative, magnitude.clone())
        }
        hir::Constant::F32(bits) => Value::F32(f32::from_bits(*bits)),
        hir::Constant::F64(bits) => Value::F64(f64::from_bits(*bits)),
        hir::Constant::Text(text) => {
            charge(
                meter,
                0,
                text.len(),
                u64::try_from(text.len()).map_err(|_| RunBound::Work)?,
            )?;
            Value::text(text)
        }
        hir::Constant::Sequence(parts)
        | hir::Constant::Tuple(parts)
        | hir::Constant::Record { fields: parts, .. } => {
            charge(
                meter,
                0,
                parts.len().checked_add(1).ok_or(RunBound::Edges)?,
                u64::try_from(parts.len())
                    .map_err(|_| RunBound::Work)?
                    .checked_add(1)
                    .ok_or(RunBound::Work)?,
            )?;
            pending.push(Job::Finish(constant, parts.len()));
            pending.extend(parts.iter().rev().map(Job::Read));
            return Ok(());
        }
        hir::Constant::Packed { value, .. } => {
            charge(meter, 0, 2, 2)?;
            pending.push(Job::Finish(constant, 1));
            pending.push(Job::Read(value));
            return Ok(());
        }
    };
    done.0.push(value);
    Ok(())
}

fn finish_constant(
    constant: &hir::Constant,
    count: usize,
    done: &mut Values,
    meter: Option<&Rc<RunMeter>>,
) -> Lowered<()> {
    charge(
        meter,
        0,
        count,
        u64::try_from(count).map_err(|_| RunBound::Work)?,
    )?;
    let mut parts = Values(done.0.split_off(done.0.len() - count));
    let value = match constant {
        hir::Constant::Sequence(_) => Value::seq(core::mem::take(&mut parts.0)),
        hir::Constant::Tuple(_) => {
            Value::Tuple(Rc::new(core::mem::take(&mut parts.0)))
        }
        hir::Constant::Record {
            meaning,
            constructor,
            ..
        } => Value::Record(Rc::new(Record {
            meaning: *meaning,
            constructor: *constructor,
            fields: core::mem::take(&mut parts.0),
        })),
        hir::Constant::Packed { source, target, .. } => {
            let packed = Packed::data_roots_with(
                Rc::clone(source),
                Rc::clone(target),
                &parts.0[0],
                |value| constant_data_only(value, meter),
            )?
            .expect("a prepared constant is resource-free");
            Value::Packed(Rc::new(packed))
        }
        hir::Constant::Unit
        | hir::Constant::Integer { .. }
        | hir::Constant::F32(_)
        | hir::Constant::F64(_)
        | hir::Constant::Text(_) => {
            unreachable!("constant leaf has no finish job")
        }
    };
    done.0.push(value);
    Ok(())
}

fn constant_data_only(
    value: &Value,
    meter: Option<&Rc<RunMeter>>,
) -> Lowered<bool> {
    meter.map_or_else(
        || resource::data_only(value, &mut |_| Ok(())),
        |meter| {
            resource::bounded_data_only(
                value,
                &mut |kind, amount| charge_data(meter, kind, amount),
                false,
            )
        },
    )
}

fn charge_data(
    meter: &Rc<RunMeter>,
    kind: DataCharge,
    amount: u64,
) -> Lowered<()> {
    let count = usize::try_from(amount).map_err(|_| RunBound::Work)?;
    match kind {
        DataCharge::Visit | DataCharge::Allocation => {
            charge(Some(meter), count, 0, amount)
        }
        DataCharge::Edges | DataCharge::PackedEdge => {
            charge(Some(meter), 0, count, amount)
        }
        DataCharge::Search => charge(Some(meter), 0, 0, amount),
    }
}

/// Actual marked scopes around an adapter, outermost first.
#[doc(hidden)]
pub fn marked_contexts(
    tables: &hir::Tables,
    node: usize,
) -> Result<Vec<usize>, Unavailable> {
    let nearest = tables.nodes.iter().enumerate().find_map(|(index, n)| {
        let hir::Kind::Marked { left, stage, .. } = n.kind else {
            return None;
        };
        (node != left && outcomes::supplied_target(tables, stage, node, left))
            .then_some(index)
    });
    let Some(nearest) = nearest else {
        return Ok(Vec::new());
    };
    let mut contexts = alloc::vec![nearest];
    let mut inner = nearest;
    loop {
        let parents: Vec<_> = tables
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(index, n)| {
                if contexts.contains(&index) {
                    return None;
                }
                let hir::Kind::Marked { stage, .. } = n.kind else {
                    return None;
                };
                executable_contains(tables, stage, inner)
                    .map(|conditional| (index, conditional))
            })
            .collect();
        let parent = parents.iter().find(|(p, _)| {
            let hir::Kind::Marked { stage, .. } = tables.nodes[*p].kind else {
                unreachable!("marked parent")
            };
            !parents.iter().any(|(other, _)| {
                p != other
                    && executable_contains(tables, stage, *other).is_some()
            })
        });
        let Some(&(parent, conditional)) = parent else {
            break;
        };
        if conditional {
            return Err(Unavailable::Conditional(parent));
        }
        contexts.push(parent);
        inner = parent;
    }
    contexts.reverse();
    Ok(contexts)
}

fn executable_contains(
    tables: &hir::Tables,
    start: usize,
    target: usize,
) -> Option<bool> {
    let mut pending = alloc::vec![(start, false)];
    let mut seen = alloc::collections::BTreeSet::new();
    while let Some((node, conditional)) = pending.pop() {
        if node == target {
            return Some(conditional);
        }
        if !seen.insert((node, conditional)) {
            continue;
        }
        let mut edges = Vec::new();
        match &tables.nodes[node].kind {
            hir::Kind::Call {
                callee,
                supplies,
                defaults,
                ..
            } => {
                edges.push(*callee);
                edges.extend(supplies.iter().map(|s| s.value));
                edges.extend(defaults.iter().map(|(_, n)| *n));
            }
            hir::Kind::Cast {
                value, operation, ..
            } => {
                edges.push(*value);
                edges.extend(operation.iter().copied());
            }
            hir::Kind::Timing { value, .. }
            | hir::Kind::Ordering { value, .. }
            | hir::Kind::Field { value, .. }
            | hir::Kind::Repeat { value, .. }
            | hir::Kind::Bind { value, .. }
            | hir::Kind::Pack { value, .. }
            | hir::Kind::Enter { value, .. } => edges.push(*value),
            hir::Kind::Tuple(parts)
            | hir::Kind::Array(parts)
            | hir::Kind::Block(parts)
            | hir::Kind::Construct { fields: parts, .. } => edges.extend(parts),
            hir::Kind::If {
                condition,
                then_body,
                else_body,
            } => {
                edges.push(*condition);
                pending.extend([(*then_body, true), (*else_body, true)]);
            }
            hir::Kind::With { key, value, body } => {
                edges.extend([*key, *value, *body]);
            }
            hir::Kind::Lift { value, body, .. } => {
                edges.push(*value);
                pending.push((*body, true));
            }
            hir::Kind::Pipe { left, stage }
            | hir::Kind::Marked { left, stage, .. } => {
                edges.extend([*left, *stage]);
            }
            hir::Kind::Or { left, right, .. }
            | hir::Kind::And { left, right, .. } => {
                edges.push(*left);
                pending.push((*right, true));
            }
            // A separately called body is not an enclosing execution environment.
            hir::Kind::Function { .. }
            | hir::Kind::Definition { .. }
            | hir::Kind::Local { .. }
            | hir::Kind::Capture { .. }
            | hir::Kind::Declared(_)
            | hir::Kind::Derived { .. }
            | hir::Kind::Constructor { .. }
            | hir::Kind::Dispatch { .. }
            | hir::Kind::Literal { .. }
            | hir::Kind::Convert { .. } => (),
        }
        pending.extend(edges.into_iter().map(|n| (n, conditional)));
    }
    None
}

#[doc(hidden)]
pub fn contextual_evaluation(
    unit: &hir::Unit,
    node: usize,
    contexts: &[usize],
    capture: Capture,
) -> Result<mir::Program, Unavailable> {
    ordinary_evaluation(unit, node, contexts, capture)
}
