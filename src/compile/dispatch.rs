use super::{builder::Builder, calls::Arguments};
use crate::meter::{RunBound, RunMeter};
use crate::mir::dispatch::{
    charge as pay, concrete_with_meter, select_with_meter, unbound, Selected,
};
use crate::{
    hir::{self, Type},
    mir::{self, Callee, Operand, Rvalue},
};
use alloc::{rc::Rc, vec::Vec};

impl Builder<'_, '_> {
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn selected_receiver_adapter(
        &mut self,
        member: usize,
        selected: &Selected,
        callable: &mut crate::hir::owned::Forest,
        operands: (&mut Arguments, &mut crate::hir::owned::Forest),
        from: usize,
        node: usize,
    ) -> super::Lowered<Option<Callee>> {
        let (arguments, parameters) = operands;
        Ok({
            let row = &self.tables().dispatch[member].rows[selected.row];
            let Some(body) =
                self.lowering.receiver_adapter(member, selected.row, node)?
            else {
                return Ok(None);
            };
            let mut witnesses = alloc::vec![self
                .lowering
                .bound_type(&row.receiver, &selected.bindings)?];
            if let hir::Implementation::Definition { meanings, .. } =
                &row.target
            {
                witnesses.extend(
                    meanings
                        .iter()
                        .map(|ty| {
                            self.lowering.bound_type(ty, &selected.bindings)
                        })
                        .collect::<super::Lowered<Vec<_>>>()?,
                );
            } else {
                let mut hidden = super::thunks::type_parameters(
                    &row.ty,
                    self.lowering.admission_meter.as_ref(),
                )?;
                if let Some(entry) = row.input_contract {
                    for id in super::thunks::input_parameters(
                        &self.tables().entries[entry].predicate,
                        self.lowering.admission_meter.as_ref(),
                    )? {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(hidden.len())
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        if !hidden.contains(&id) {
                            self.lowering.charge(0, 1, 1)?;
                            hidden.push(id);
                        }
                    }
                }
                witnesses.extend(
                    hidden
                        .into_iter()
                        .map(|id| {
                            self.lowering.bound_type(
                                &Type::Parameter(id),
                                &selected.bindings,
                            )
                        })
                        .collect::<super::Lowered<Vec<_>>>()?,
                );
            }
            let function_type = self.lowering.copied_type(
                callable.0.first().expect("checked caller callable"),
            )?;
            if matches!(row.target, hir::Implementation::Declared(_)) {
                witnesses.push(
                    callable
                        .0
                        .pop()
                        .expect("a value dispatch has its checked callable"),
                );
            }
            let function = self.local(function_type, None)?;
            self.assign(
                function,
                Rvalue::Closure {
                    body,
                    captures: Vec::new(),
                    meanings: witnesses,
                },
                node,
            )?;
            arguments.args[..=from].rotate_right(1);
            if !parameters.0.is_empty() {
                self.lowering.charge(
                    0,
                    0,
                    u64::try_from(from.checked_add(1).ok_or(RunBound::Work)?)
                        .map_err(|_| RunBound::Work)?,
                )?;
                parameters.0[..=from].rotate_right(1);
            }
            Some(Callee::Value(Operand::Local(function)))
        })
    }

    fn selected_target(
        &mut self,
        row: &hir::DispatchRow,
        bindings: &[(usize, Type)],
        witness: &Type,
        operands: (&mut Arguments, &mut crate::hir::owned::Forest),
        dest: usize,
        node: usize,
    ) -> super::Lowered<Option<(Callee, Vec<hir::Type>)>> {
        let (arguments, parameters) = operands;
        Ok({
            Some(match &row.target {
                hir::Implementation::Field(index) => {
                    let receiver = row.receiver_spot.unwrap_or(0);
                    let value = arguments.args.remove(receiver);
                    if !parameters.0.is_empty() {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(parameters.0.len() - receiver)
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        drop(crate::hir::owned::Forest(alloc::vec![
                            parameters.0.remove(receiver)
                        ]));
                    }
                    if arguments.args.is_empty() {
                        self.assign(dest, Rvalue::Field(value, *index), node)?;
                        return Ok(None);
                    }
                    let hir::Type::Meaning { index: meaning, .. } = witness
                    else {
                        unreachable!("a field dispatch receiver is a record")
                    };
                    let ty = self
                        .lowering
                        .field_type(witness, *meaning, 0, *index)?;
                    let local = self.local(ty, None)?;
                    self.assign(local, Rvalue::Field(value, *index), node)?;
                    (Callee::Value(Operand::Local(local)), Vec::new())
                }
                hir::Implementation::Definition { index, meanings } => {
                    let meanings = meanings
                        .iter()
                        .map(|ty| self.lowering.bound_type(ty, bindings))
                        .collect::<super::Lowered<Vec<_>>>()?;
                    self.lowering.function_body(*index)?.map_or_else(
                        || (Callee::Value(Operand::Global(*index)), Vec::new()),
                        |body| (Callee::Body(body), meanings),
                    )
                }
                hir::Implementation::Declared(index) => {
                    (self.declared(*index)?, Vec::new())
                }
                hir::Implementation::Derived { kind, ty } => {
                    let ty = self.lowering.bound_type(ty, bindings)?;
                    (self.derived(*kind, ty)?, Vec::new())
                }
            })
        })
    }

    /// A dispatch with every spot in hand: its row's target when the
    /// receiver is concrete, else the run-time callee with every row's
    /// body lowered. A field row is read in place.
    #[allow(
        clippy::too_many_lines,
        reason = "one dispatch lowering whose row cases share the spot state"
    )]
    pub(super) fn dispatched(
        &mut self,
        member: usize,
        by: &hir::Receiver,
        mut signature: crate::hir::owned::Forest,
        arguments: &mut Arguments,
        dest: usize,
        node: usize,
    ) -> super::Lowered<Option<(Callee, Vec<hir::Type>)>> {
        Ok({
            let meter = self.lowering.admission_meter.as_ref().map(Rc::clone);
            let mut parameters = if let Some(meter) = &meter {
                self.copy_call_parameters(
                    &arguments.args,
                    signature.0.first(),
                    meter,
                )?
            } else {
                crate::hir::owned::Forest::default()
            };
            let source_receiver = if matches!(by, hir::Receiver::Value(_)) {
                arguments.receiver.map(|receiver| {
                    let mut positions =
                        arguments.args.iter().enumerate().filter_map(
                            |(spot, operand)| {
                                (*operand == receiver).then_some(spot)
                            },
                        );
                    let spot =
                        positions.next().expect("a receiver is an argument");
                    assert!(
                        positions.next().is_none(),
                        "a receiver operand is unique"
                    );
                    spot
                })
            } else {
                None
            };
            let mut callable = crate::hir::owned::Forest::default();
            if let Some(from) = source_receiver {
                callable.0.push(canonical_callable(
                    signature.0.pop().expect("checked signature"),
                    arguments.args.len(),
                    from,
                ));
            }
            let tables = self.tables();
            let argument = arguments.argument.as_ref().map(|types| &types.0[0]);
            let mut witness = match by {
                hir::Receiver::Meaning(ty) => self.lowering.fixed(ty)?,
                hir::Receiver::Value(value) => {
                    self.lowering.fixed(&tables.nodes[*value].ty)?
                }
            };
            let mut selected = if concrete_with_meter(
                &witness.0[0],
                self.lowering.admission_meter.as_ref(),
            )? {
                select_with_meter(
                    tables,
                    member,
                    &witness.0[0],
                    argument,
                    self.lowering.admission_meter.as_ref(),
                )?
            } else {
                None
            };
            if let Some(found) = &selected {
                if !selected_input_witnesses_bound(
                    tables,
                    member,
                    found,
                    self.lowering.admission_meter.as_ref(),
                )? {
                    selected = None;
                }
            }
            let Some(selected) = selected else {
                for (index, row) in
                    tables.dispatch[member].rows.iter().enumerate()
                {
                    self.lowering.receiver_adapter(member, index, node)?;
                    if let hir::Implementation::Definition { index, .. } =
                        row.target
                    {
                        self.lowering.function_body(index)?;
                    }
                }
                let witness = match by {
                    hir::Receiver::Value(_) => {
                        let receiver = arguments
                            .receiver
                            .expect("a value receiver is supplied");
                        // A capture needs a typed local to retain inherited meanings.
                        let receiver =
                            if matches!(receiver, Operand::Capture(_)) {
                                self.materialize(
                                    Rvalue::Use(receiver),
                                    None,
                                    &witness.0[0],
                                    node,
                                )?
                            } else {
                                receiver
                            };
                        arguments.args[source_receiver
                            .expect("a value receiver position")] = receiver;
                        arguments.receiver = Some(receiver);
                        mir::Witness::Value(receiver)
                    }
                    hir::Receiver::Meaning(_) => {
                        if let Some(parameter) = unbound(
                            &witness.0[0],
                            &self.hidden,
                            self.lowering.admission_meter.as_ref(),
                        )? {
                            self.lowering.unbound_witness(parameter);
                        }
                        mir::Witness::Meaning(
                            witness.0.pop().expect("meaning witness"),
                        )
                    }
                };
                if let Some(meter) = &meter {
                    self.record_call_parameters(parameters, None, meter)?;
                }
                return Ok(Some((
                    Callee::Dispatch { member, witness },
                    core::mem::take(&mut callable.0),
                )));
            };
            let mut copied_bindings =
                selected.copied(self.lowering.admission_meter.as_ref())?;
            self.record_contract_row(
                member,
                selected.row,
                hir::host::Operation::SelectedRow {
                    block: self.current,
                    dispatch: member,
                    row: selected.row,
                    receiver: self.lowering.copied_type(&witness.0[0])?,
                    bindings: core::mem::take(&mut copied_bindings.bindings),
                },
            )?;
            let row = &tables.dispatch[member].rows[selected.row];
            if let Some(from) = source_receiver {
                if let Some(callee) = self.selected_receiver_adapter(
                    member,
                    &selected,
                    &mut callable,
                    (&mut *arguments, &mut parameters),
                    from,
                    node,
                )? {
                    if let Some(meter) = &meter {
                        self.record_call_parameters(parameters, None, meter)?;
                    }
                    return Ok(Some((callee, Vec::new())));
                }
                let to = row.receiver_spot.expect("a value row has a receiver");
                if from < to {
                    arguments.args[from..=to].rotate_left(1);
                    if !parameters.0.is_empty() {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(to - from + 1)
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        parameters.0[from..=to].rotate_left(1);
                    }
                } else {
                    arguments.args[to..=from].rotate_right(1);
                    if !parameters.0.is_empty() {
                        self.lowering.charge(
                            0,
                            0,
                            u64::try_from(from - to + 1)
                                .map_err(|_| RunBound::Work)?,
                        )?;
                        parameters.0[to..=from].rotate_right(1);
                    }
                }
            }
            let result = self.selected_target(
                row,
                &selected.bindings,
                &witness.0[0],
                (&mut *arguments, &mut parameters),
                dest,
                node,
            )?;
            if result.is_some() {
                if let Some(meter) = &meter {
                    self.record_call_parameters(parameters, None, meter)?;
                }
            }
            result
        })
    }
}

fn selected_input_witnesses_bound(
    tables: &hir::Tables,
    member: usize,
    selected: &Selected,
    meter: Option<&Rc<RunMeter>>,
) -> super::Lowered<bool> {
    let row = &tables.dispatch[member].rows[selected.row];
    if let Some(entry) = row.input_contract {
        for id in super::thunks::input_parameters(
            &tables.entries[entry].predicate,
            meter,
        )? {
            pay(
                meter,
                0,
                0,
                u64::try_from(selected.bindings.len())
                    .map_err(|_| RunBound::Work)?,
            )?;
            if !selected.bindings.iter().any(|(bound, _)| *bound == id) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Canonicalize exactly the actual supplied prefix; excess arrows are results.
fn canonical_callable(
    signature: Type,
    supplied: usize,
    receiver: usize,
) -> Type {
    let mut tail = crate::hir::owned::Forest(alloc::vec![signature]);
    let mut parameters = crate::hir::owned::Forest::default();
    for _ in 0..supplied {
        match tail.0.pop().expect("callable tail") {
            Type::Function { parameter, result } => {
                parameters.0.push(*parameter);
                tail.0.push(*result);
            }
            other => {
                tail.0.push(other);
                unreachable!("a checked callable supplies every argument type");
            }
        }
    }
    parameters.0[..=receiver].rotate_right(1);
    let mut result = tail.0.pop().expect("actual result");
    while let Some(parameter) = parameters.0.pop() {
        result = Type::Function {
            parameter: alloc::boxed::Box::new(parameter),
            result: alloc::boxed::Box::new(result),
        };
    }
    result
}

#[cfg(test)]
#[path = "dispatch_tests.rs"]
mod default_precedence_tests;
