//! Preparing values demanded at compile time and recording what is known of them.
use super::{
    constant::prepare,
    failure::failure,
    literals::exact,
    machine::{evaluate_context, Evaluation},
    shown::rendered,
    Checked, Phase,
};
use crate::{
    check::{Error, Evaluated},
    hir,
    resolve::Origin,
    token::Span,
    typed::known::Known,
    value::Value,
};
use alloc::vec::Vec;

/// Each `Compile (value)` and each value a binding's place demands at
/// compile time, prepared.
pub(super) fn demanded(
    unit: &hir::Unit,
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
                    hir::Kind::Timing {
                        phase: hir::Phase::Compile,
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
            while let hir::Kind::Enter { value, .. } = tables.nodes[node].kind {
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

/// What is known of a prepared value: an `Integer`'s exact range, a
/// `Bool`, else the value in the language's spelling.
pub(super) fn known(
    value: &Value,
    tables: &hir::Tables,
    meter: Option<&crate::meter::RunMeter>,
) -> Result<Known, crate::meter::PrepareError> {
    use crate::typed::known::{Integer, Range};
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
                .ok_or(crate::meter::PrepareError::LimitExceeded {
                    bound: crate::meter::RunBound::Edges,
                })?;
            meter
                .reserve(crate::meter::Charges {
                    nodes: 8,
                    edges,
                    members: 0,
                    work: u64::try_from(edges).unwrap_or(u64::MAX),
                })
                .map_err(|bound| crate::meter::PrepareError::LimitExceeded {
                    bound,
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
