//! Keeping a computed value as a node's constant.
use super::{Checked, Phase};
use crate::{
    hir,
    meter::{RunBound, RunMeter},
    value::{copy::tables::Constants, Value},
};
use alloc::{boxed::Box, string::String, vec::Vec};

/// Keep a computed value as the node's constant, when it is one.
pub(super) fn prepared_constant(
    value: &Value,
    checked: Option<Checked<'_>>,
) -> Option<hir::Constant> {
    match constant_with_meter(
        value,
        checked.map(|checked| checked.context.meter()),
    ) {
        Ok(constant) => constant,
        Err(bound) => {
            checked
                .expect("only bounded conversion fails")
                .context
                .failed(crate::meter::PrepareError::LimitExceeded { bound });
            None
        }
    }
}
pub(super) fn prepare(
    unit: &hir::Unit,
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

/// A value as a constant of the unit; `None` when it holds a closure or
/// a witness, which stay code.
#[cfg(test)]
pub(super) fn constant(value: &Value) -> Option<hir::Constant> {
    constant_with_meter(value, None)
        .expect("ordinary constant conversion is unbounded")
}

enum Job<'a> {
    Read(&'a Value),
    Finish(&'a Value, usize),
}

pub(super) fn constant_with_meter(
    value: &Value,
    meter: Option<&crate::meter::RunMeter>,
) -> Result<Option<hir::Constant>, crate::meter::RunBound> {
    pay(meter, 0, 1, 0)?;
    let mut pending = alloc::vec![Job::Read(value)];
    let mut done = Constants::default();
    while let Some(job) = pending.pop() {
        pay(meter, 0, 0, 1)?;
        match job {
            Job::Read(value) => {
                if !read(value, &mut pending, &mut done, meter)? {
                    return Ok(None);
                }
            }
            Job::Finish(value, count) => finish(value, count, &mut done),
        }
    }
    Ok(done.0.pop())
}

fn pay(
    meter: Option<&RunMeter>,
    nodes: usize,
    edges: usize,
    work: u64,
) -> Result<(), RunBound> {
    if let Some(meter) = meter {
        meter.nodes(nodes)?;
        meter.edges(edges)?;
        meter.work(work)?;
    }
    Ok(())
}

/// Returns false when a closure, witness or meaning keeps the value as code.
fn read<'a>(
    value: &'a Value,
    pending: &mut Vec<Job<'a>>,
    done: &mut Constants,
    meter: Option<&RunMeter>,
) -> Result<bool, RunBound> {
    pay(meter, 1, 1, 0)?;
    let constant = match value {
        Value::Unit => hir::Constant::Unit,
        Value::Int(n) => hir::Constant::Integer {
            negative: *n < 0,
            magnitude: crate::token::Magnitude::from(n.unsigned_abs()),
        },
        Value::Big(big) => {
            pay(
                meter,
                0,
                0,
                u64::try_from(big.magnitude.bit_length().div_ceil(64))
                    .map_err(|_| RunBound::Work)?,
            )?;
            hir::Constant::Integer {
                negative: big.negative,
                magnitude: big.magnitude.clone(),
            }
        }
        Value::F32(n) => hir::Constant::F32(n.to_bits()),
        Value::F64(n) => hir::Constant::F64(n.to_bits()),
        Value::Text(text) => {
            pay(
                meter,
                0,
                text.len(),
                u64::try_from(text.len()).map_err(|_| RunBound::Work)?,
            )?;
            hir::Constant::Text(String::clone(text))
        }
        Value::Seq(parts) | Value::Tuple(parts) => {
            pay(
                meter,
                0,
                parts.len().checked_add(1).ok_or(RunBound::Edges)?,
                0,
            )?;
            pending.push(Job::Finish(value, parts.len()));
            pending.extend(parts.iter().rev().map(Job::Read));
            return Ok(true);
        }
        Value::Record(record) => {
            pay(
                meter,
                0,
                record.fields.len().checked_add(1).ok_or(RunBound::Edges)?,
                0,
            )?;
            pending.push(Job::Finish(value, record.fields.len()));
            pending.extend(record.fields.iter().rev().map(Job::Read));
            return Ok(true);
        }
        Value::Packed(packed) => {
            pay(meter, 0, 2, 0)?;
            pending.push(Job::Finish(value, 1));
            pending.push(Job::Read(packed.value()));
            return Ok(true);
        }
        Value::Resource(_) | Value::Function(_) | Value::Meaning(_) => {
            return Ok(false)
        }
    };
    done.0.push(constant);
    Ok(true)
}

fn finish(value: &Value, count: usize, done: &mut Constants) {
    let mut parts = Constants(done.0.split_off(done.0.len() - count));
    let constant = match value {
        Value::Seq(_) => hir::Constant::Sequence(core::mem::take(&mut parts.0)),
        Value::Tuple(_) => hir::Constant::Tuple(core::mem::take(&mut parts.0)),
        Value::Record(record) => hir::Constant::Record {
            meaning: record.meaning,
            constructor: record.constructor,
            fields: core::mem::take(&mut parts.0),
        },
        Value::Packed(packed) => {
            let (source, target) = packed.roots();
            hir::Constant::Packed {
                source,
                target,
                value: Box::new(parts.0.pop().expect("packed payload")),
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
