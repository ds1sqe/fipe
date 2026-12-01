use super::{
    apply_instantiation, ir, project_context, specialize_meanings, Forest,
    InvocationShape, Rc, RunBound, RunMeter, Type,
};
use crate::value::typework;

pub fn visit_values<'a>(
    value: &'a crate::value::Value,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        &'a crate::value::Value,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    if meter.is_transfer() {
        return visit_transfer_values(value, meter, visit);
    }
    let work = typework::Work::bounded(Rc::clone(meter));
    crate::value::resource::bounded_values(
        value,
        &mut |kind, amount| {
            super::resource::data_charge(kind, amount, &work).map_err(|_| {
                crate::admission::RunError::from(
                    meter
                        .exhausted()
                        .unwrap_or_else(|| meter.refuse(RunBound::Work)),
                )
            })
        },
        &mut visit,
    )
}

/// Transfer uses address indexes; ordinary visits keep their original charges.
fn visit_transfer_values<'a>(
    value: &'a crate::value::Value,
    meter: &RunMeter,
    mut visit: impl FnMut(
        &'a crate::value::Value,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    use crate::value::Value;
    let mut pending = alloc::vec::Vec::new();
    let mut seen = alloc::collections::BTreeSet::new();
    meter.transfer_grow(&mut pending, 1)?;
    pending.push(value);
    while let Some(value) = pending.pop() {
        meter.transfer_charge(crate::admission::Charges {
            nodes: 1,
            work: 1,
            ..crate::admission::Charges::default()
        })?;
        if let Some(identity) = super::resource::allocation(value) {
            meter.transfer_identity_work(seen.len())?;
            if seen.contains(&identity) {
                continue;
            }
            meter.transfer_identity_work(seen.len())?;
            meter.transfer_allocation::<((u8, usize), (), usize, usize)>(16)?;
            seen.insert(identity);
        }
        visit(value)?;
        let mut append =
            |values: &'a [Value]| -> Result<(), crate::admission::RunError> {
                meter.transfer_charge(crate::admission::Charges {
                    edges: values.len(),
                    work: u64::try_from(values.len()).unwrap_or(u64::MAX),
                    ..crate::admission::Charges::default()
                })?;
                meter.transfer_grow(&mut pending, values.len())?;
                pending.extend(values);
                Ok(())
            };
        match value {
            Value::Seq(values) | Value::Tuple(values) => append(values)?,
            Value::Record(record) => append(&record.fields)?,
            Value::Function(function) => {
                append(&function.captures)?;
                append(&function.filled)?;
            }
            Value::Packed(packed) => {
                meter.transfer_charge(crate::admission::Charges {
                    edges: 1,
                    work: 1,
                    ..crate::admission::Charges::default()
                })?;
                meter.transfer_grow(&mut pending, 1)?;
                pending.push(packed.value());
            }
            Value::Unit
            | Value::Int(_)
            | Value::Big(_)
            | Value::F32(_)
            | Value::F64(_)
            | Value::Text(_)
            | Value::Meaning(_)
            | Value::Resource(_) => (),
        }
    }
    Ok(())
}

/// Stream the original With value's type, instantiated in its still-live owner.
/// This is provenance projection, not graph, membership or transport admission.
#[cfg(test)]
pub fn visit_environment<'a>(
    machine: &'a super::Machine,
    program: &crate::mir::Program,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        usize,
        &'a crate::value::Value,
        Forest,
    ) -> Result<(), crate::admission::RunError>,
) -> Result<(), crate::admission::RunError> {
    use crate::admission::{Locator, RunError};
    let work = typework::Work::bounded(Rc::clone(meter));
    for entry in &machine.environment {
        meter.nodes(1)?;
        let (frame_index, body_index, node_index) =
            entry.origin.ok_or_else(|| RunError::InvalidReference {
                at: Locator::default(),
            })?;
        let at = Locator {
            body: Some(body_index),
            node: Some(node_index),
            ..Locator::default()
        };
        let invalid = || RunError::InvalidReference { at };
        let Some(super::Frame::Body(frame)) = machine.frames.get(frame_index)
        else {
            return Err(invalid());
        };
        if frame.body != body_index {
            return Err(invalid());
        }
        let body = program.bodies.get(body_index).ok_or_else(invalid)?;
        let tables = program.tables.borrow();
        let node = tables.nodes.get(node_index).ok_or_else(invalid)?;
        let crate::ir::Kind::With { key, value, .. } = &node.kind else {
            return Err(invalid());
        };
        if *key != entry.key || tables.keys.get(*key).is_none() {
            return Err(invalid());
        }
        let original = &tables.nodes.get(*value).ok_or_else(invalid)?.ty;
        let projected = if machine.admission_shapes.is_empty() {
            typework::materialize(
                original,
                &body.hidden,
                &frame.meanings,
                &tables,
                &work,
                &mut Ok,
            )
        } else {
            project_frame(machine, frame, program, original, &work)
        }
        .map_err(|_| {
            meter.exhausted().map_or_else(invalid, |bound| {
                RunError::LimitExceeded { bound, at }
            })
        })?;
        drop(tables);
        meter.edges(1)?;
        visit(entry.key, &entry.value, projected)?;
    }
    Ok(())
}

pub fn install_meter(machine: &mut super::Machine, meter: Rc<RunMeter>) {
    machine.admission_meter = Some(meter);
}

/// Compile evaluation owns a fresh machine; install policy after the original
/// join clears its caches and before original preparation can choose natives.
pub fn evaluate_prepared<E>(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    prepare: impl FnOnce(
        &mut super::Machine,
        &crate::mir::Program,
        &[Option<usize>],
    ) -> Result<(), E>,
) -> Result<crate::embed::Outcome<Result<crate::value::Value, super::Fault>>, E>
{
    let program = machine.open_prepared(program, prepare)?;
    Ok(machine.advance(&program))
}

pub fn install_shapes(
    machine: &mut super::Machine,
    program: &crate::mir::Program,
    mapping: &[Option<usize>],
    shapes: &[Rc<crate::compile::admission::BodyShape>],
    meter: &RunMeter,
) -> Result<(), crate::admission::PrepareError> {
    if mapping.len() != shapes.len() {
        return Err(crate::admission::PrepareError::InvalidState);
    }
    meter.edges(program.bodies.len()).map_err(|bound| {
        crate::admission::PrepareError::LimitExceeded { bound }
    })?;
    meter
        .work(u64::try_from(mapping.len()).unwrap_or(u64::MAX))
        .map_err(|bound| crate::admission::PrepareError::LimitExceeded {
            bound,
        })?;
    machine
        .admission_shapes
        .resize_with(program.bodies.len(), || None);
    for (original, destination) in mapping.iter().enumerate() {
        if let Some(destination) = destination {
            machine.admission_shapes[*destination] =
                Some(Rc::clone(&shapes[original]));
        }
    }
    Ok(())
}

/// Project the checked suffix separately, leaving ordinary witness fuel unchanged.
pub(in crate::vm) fn project_frame(
    machine: &super::Machine,
    frame: &super::BodyFrame,
    program: &crate::mir::Program,
    ty: &Type,
    work: &typework::Work,
) -> Result<Forest, crate::value::Reason> {
    use crate::value::Reason;
    let independent = work.independent();
    let work = &independent;
    let body = program
        .bodies
        .get(frame.body)
        .ok_or_else(|| Reason::Host("invalid checked body".into()))?;
    let shape = machine
        .admission_shapes
        .get(frame.body)
        .and_then(Option::as_ref)
        .ok_or_else(|| Reason::Host("missing checked body shape".into()))?;
    project_context(
        ty,
        body,
        shape,
        &frame.meanings,
        &program.tables.borrow(),
        work,
    )
}

impl super::Machine {
    /// Extend the original meanings owner; never change hidden-driven evaluation.
    pub(in crate::vm) fn checked_meanings(
        &self,
        program: &crate::mir::Program,
        body_index: usize,
        meanings: &mut Forest,
        invocation: Option<&InvocationShape>,
        filled: usize,
        explicit: Option<&ir::Instantiation>,
    ) -> Result<(), crate::value::Reason> {
        use crate::value::Reason;
        if self.admission_shapes.is_empty() {
            return Ok(());
        }
        let work = self.resource_work().independent();
        let body = program
            .bodies
            .get(body_index)
            .ok_or_else(|| Reason::Host("invalid checked body".into()))?;
        let shape = self
            .admission_shapes
            .get(body_index)
            .and_then(Option::as_ref)
            .ok_or_else(|| Reason::Host("missing checked body shape".into()))?;
        if shape.source_node != body.node {
            return Err(Reason::Host("mismatched checked body shape".into()));
        }
        let prefix = body.hidden.len();
        let total = work.sum(prefix, shape.parameters.len())?;
        if meanings.0.len() == prefix {
            work.edges(shape.parameters.len())?;
            for (position, parameter) in shape.parameters.iter().enumerate() {
                let creator = if position < shape.creator {
                    self.frames.last()
                } else {
                    None
                };
                let mut projected =
                    if let Some(super::Frame::Body(frame)) = creator {
                        project_frame(
                            self,
                            frame,
                            program,
                            &Type::Parameter(*parameter),
                            &work,
                        )?
                    } else {
                        work.nodes(1)?;
                        Forest(alloc::vec![Type::Parameter(*parameter)])
                    };
                meanings.0.append(&mut projected.0);
            }
        } else if meanings.0.len() != total {
            return Err(Reason::Host(
                "invalid checked closure witnesses".into(),
            ));
        }
        if shape.parameters.is_empty() {
            return Ok(());
        }
        if let Some(explicit) = explicit
            .or_else(|| {
                invocation
                    .and_then(|invocation| invocation.instantiation.as_ref())
            })
            .filter(|explicit| shape.owner == Some(explicit.target))
        {
            apply_instantiation(
                body,
                shape,
                meanings,
                explicit,
                &program.tables.borrow(),
                &work,
            )?;
        }
        let Some(invocation) = invocation else {
            return Ok(());
        };
        let tables = program.tables.borrow();
        let actual = invocation.callable(&work, &tables)?;
        specialize_meanings(
            (body, shape),
            meanings,
            &actual.0[0],
            filled,
            &tables,
            body.hidden.len(),
            &work,
        )?;
        Ok(())
    }
}
