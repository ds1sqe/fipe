//! `RetainedCall` holds the checked call that `enter_retained` runs after
//! initialization. Admission uses `visit_values` and `visit_environment` to
//! inspect the machine, `install_meter` and `install_shapes` to configure it,
//! and `evaluate_prepared` to run a prepared program. `install_prepared`,
//! `restore_transfer`, and `begin_retained` install a ready program, restore
//! transferred state, and start a checked call.
use super::{shape::InvocationShape, Natives};
use crate::{
    meter::{RunBound, RunMeter},
    mir::{shape::BodyShape, Program},
    value::{current, typework, Prelude},
};
use alloc::{rc::Rc, vec::Vec};

/// A checked entry consumed after its selected initializers, in place of main.
#[derive(Clone, Debug)]
pub struct RetainedCall {
    pub root: crate::value::Value,
    pub input: Option<crate::value::Value>,
    pub shape: Rc<InvocationShape>,
    pub modules: alloc::vec::Vec<bool>,
}
impl RetainedCall {
    pub(super) fn allows_module(&self, module: usize) -> bool {
        self.modules.get(module) == Some(&true)
    }
}
impl Drop for RetainedCall {
    fn drop(&mut self) {
        crate::value::resource::Values::drain(core::mem::replace(
            &mut self.root,
            crate::value::Value::Unit,
        ));
        if let Some(value) = self.input.take() {
            crate::value::resource::Values::drain(value);
        }
    }
}

impl super::Machine {
    /// For a fresh install, clear globals and initialization flags. Replace
    /// the program and caches, disable ordinary resources, install shapes and
    /// clear the meter. Then grow the globals and initialization flags to the
    /// tables, rebuild the natives if their dispatch count differs from the
    /// tables', forget what inits that did not end stored, and reset the run
    /// to init zero.
    #[doc(hidden)]
    pub fn install_prepared(
        &mut self,
        program: &Rc<Program>,
        fresh: bool,
        natives: Rc<Natives>,
        prelude: Rc<Prelude>,
        shapes: Vec<Option<Rc<BodyShape>>>,
    ) {
        if fresh {
            self.truncate_globals(0);
            self.initialized.clear();
        }
        super::release_program(&mut self.program);
        self.program = Some(Rc::clone(program));
        self.natives =
            Some((program.tables.borrow().declarations.len(), natives));
        self.prelude = Some((program.tables.borrow().meanings.len(), prelude));
        self.ordinary_resources = false;
        self.admission_shapes = shapes;
        self.admission_meter = None;
        self.prepare(program);
        self.forget_unfinished();
        self.reset_run();
    }

    /// Install the program, globals, initialization flags and shapes in that
    /// order, preserving the rest of the machine.
    #[doc(hidden)]
    pub fn restore_transfer(
        &mut self,
        program: &Rc<Program>,
        globals: Vec<Option<crate::value::Value>>,
        initialized: Vec<bool>,
        shapes: Vec<Option<Rc<BodyShape>>>,
    ) {
        self.program = Some(Rc::clone(program));
        self.globals = globals;
        self.initialized = initialized;
        self.admission_shapes = shapes;
    }

    /// Store the call and enable stepping, leaving the call pending until entry.
    #[doc(hidden)]
    pub fn begin_retained(&mut self, call: RetainedCall) {
        self.retained_entry = Some(call);
        self.stepping = true;
    }

    pub(super) fn enter_retained(&mut self, program: &crate::mir::Program) {
        let mut call =
            self.retained_entry.take().expect("checked retained entry");
        let crate::value::Value::Function(function) = &call.root else {
            unreachable!("checked root callable")
        };
        let node = program.bodies[function.body].node;
        let args = call.input.take().into_iter().collect();
        let flow = self.call_value_shaped(
            program,
            &call.root,
            args,
            Some(&call.shape),
            super::Return::Finish,
            node,
        );
        let settled = self.settle(program, flow);
        self.queue(settled);
    }
}

pub fn visit_values<'a>(
    value: &'a crate::value::Value,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        &'a crate::value::Value,
    ) -> Result<(), crate::meter::RunError>,
) -> Result<(), crate::meter::RunError> {
    if meter.is_transfer() {
        return visit_transfer_values(value, meter, visit);
    }
    let work = typework::Work::bounded(Rc::clone(meter));
    crate::value::resource::bounded_values(
        value,
        &mut |kind, amount| {
            current::data_charge(kind, amount, &work).map_err(|_| {
                crate::meter::RunError::from(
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
    ) -> Result<(), crate::meter::RunError>,
) -> Result<(), crate::meter::RunError> {
    use crate::value::Value;
    let mut pending = alloc::vec::Vec::new();
    let mut seen = alloc::collections::BTreeSet::new();
    meter.transfer_grow(&mut pending, 1)?;
    pending.push(value);
    while let Some(value) = pending.pop() {
        meter.transfer_charge(crate::meter::Charges {
            nodes: 1,
            work: 1,
            ..crate::meter::Charges::default()
        })?;
        if let Some(identity) = current::allocation(value) {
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
            |values: &'a [Value]| -> Result<(), crate::meter::RunError> {
                meter.transfer_charge(crate::meter::Charges {
                    edges: values.len(),
                    work: u64::try_from(values.len()).unwrap_or(u64::MAX),
                    ..crate::meter::Charges::default()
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
                meter.transfer_charge(crate::meter::Charges {
                    edges: 1,
                    work: 1,
                    ..crate::meter::Charges::default()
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
pub fn visit_environment<'a>(
    machine: &'a super::Machine,
    program: &crate::mir::Program,
    meter: &Rc<RunMeter>,
    mut visit: impl FnMut(
        usize,
        &'a crate::value::Value,
        crate::hir::owned::Forest,
    ) -> Result<(), crate::meter::RunError>,
) -> Result<(), crate::meter::RunError> {
    use crate::meter::{Locator, RunError};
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
        let crate::hir::Kind::With { key, value, .. } = &node.kind else {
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
            super::shape::project_frame(
                machine, frame, program, original, &work,
            )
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
    shapes: &[Rc<crate::mir::shape::BodyShape>],
    meter: &RunMeter,
) -> Result<(), crate::meter::PrepareError> {
    if mapping.len() != shapes.len() {
        return Err(crate::meter::PrepareError::InvalidState);
    }
    meter
        .edges(program.bodies.len())
        .map_err(|bound| crate::meter::PrepareError::LimitExceeded { bound })?;
    meter
        .work(u64::try_from(mapping.len()).unwrap_or(u64::MAX))
        .map_err(|bound| crate::meter::PrepareError::LimitExceeded { bound })?;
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
