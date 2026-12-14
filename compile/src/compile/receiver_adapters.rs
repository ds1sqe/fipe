//! Receiver-first adapters: a dispatch row's method as a body that takes
//! its receiver first, and the type and input-contract parameters their
//! hidden witnesses come from.
use super::{
    builder::Builder,
    calls::{Arguments, Target},
};
use crate::hir::Derived;
use crate::{
    hir,
    mir::{Operand, Terminator},
};
use alloc::vec::Vec;

impl super::Lowering<'_> {
    /// Reserve a receiver-first body without exposing an unfinished raw body.
    pub(super) fn receiver_adapter(
        &mut self,
        member: usize,
        row: usize,
        node: usize,
    ) -> super::Lowered<Option<usize>> {
        Ok({
            if let Some(adapter) = self
                .receiver_adapters
                .iter()
                .find(|a| a.member == member && a.row == row)
            {
                return Ok(Some(adapter.body));
            }
            let selected = &self.tables.dispatch[member].rows[row];
            let Some(receiver_spot) = selected.receiver_spot else {
                return Ok(None);
            };
            let target = match selected.target {
                hir::Implementation::Definition { index, .. } => {
                    self.function_body(index)?;
                    crate::mir::ReceiverTarget::Definition(index)
                }
                hir::Implementation::Declared(index) => {
                    crate::mir::ReceiverTarget::Declared(index)
                }
                hir::Implementation::Derived { kind, .. } => {
                    crate::mir::ReceiverTarget::Derived(kind)
                }
                hir::Implementation::Field(_) => return Ok(None),
            };
            match &target {
                crate::mir::ReceiverTarget::Declared(index)
                    if self.native(*index) =>
                {
                    let walked = Self::walked_members(
                        &self.tables.declarations[*index].label,
                    );
                    self.reach_members(walked)?;
                }
                crate::mir::ReceiverTarget::Derived(kind) => {
                    self.reach_members(&[match kind {
                        Derived::Eq => "eq",
                        Derived::Cmp => "cmp",
                        Derived::Show => "show",
                        Derived::Default => "default",
                    }])?;
                }
                _ => (),
            }
            let body = self.reserve(node);
            self.receiver_adapters.push(crate::mir::ReceiverAdapter {
                member,
                row,
                target,
                receiver_spot,
                body,
            });
            Some(body)
        })
    }

    fn receiver_adapter_prototype(
        &self,
        target: &hir::Implementation,
        signature: &hir::Type,
        declared_arity: Option<usize>,
    ) -> super::Lowered<(
        crate::hir::owned::Forest,
        crate::hir::owned::Forest,
        Vec<usize>,
        Target,
    )> {
        use crate::hir::owned::Forest;
        match target {
            hir::Implementation::Definition { index, .. } => {
                let body = self.definitions[*index].expect("reached raw body");
                let raw = &self.bodies[body];
                self.charge(
                    0,
                    raw.arity,
                    u64::try_from(raw.arity)
                        .map_err(|_| crate::meter::RunBound::Work)?,
                )?;
                let mut parameters = Forest::default();
                for local in &raw.locals[1..=raw.arity] {
                    parameters.0.push(self.copied_type(&local.ty)?);
                }
                let result = self.copied_forest(&raw.locals[0].ty)?;
                self.charge(
                    0,
                    raw.hidden.len(),
                    u64::try_from(raw.hidden.len())
                        .map_err(|_| crate::meter::RunBound::Work)?,
                )?;
                self.charge(
                    0,
                    raw.hidden.len(),
                    u64::try_from(raw.hidden.len())
                        .map_err(|_| crate::meter::RunBound::Work)?,
                )?;
                Ok((
                    parameters,
                    result,
                    raw.hidden.clone(),
                    Target::Static(
                        crate::mir::Callee::Body(body),
                        raw.hidden
                            .iter()
                            .copied()
                            .map(hir::Type::Parameter)
                            .collect(),
                        None,
                    ),
                ))
            }
            hir::Implementation::Declared(index) => {
                self.charge(0, 1, 1)?;
                let (parameters, result) = self.signature(
                    signature,
                    declared_arity.expect("declared formal count"),
                )?;
                let parameters = Forest(parameters);
                let result = Forest(alloc::vec![result]);
                let hidden =
                    type_parameters(signature, self.admission_meter.as_ref())?;
                let callee = if self.native(*index) {
                    crate::mir::Callee::Native(*index)
                } else {
                    crate::mir::Callee::Host(*index)
                };
                Ok((
                    parameters,
                    result,
                    hidden,
                    Target::Static(callee, Vec::new(), None),
                ))
            }
            hir::Implementation::Derived { kind, ty } => {
                let arity = match kind {
                    Derived::Eq | Derived::Cmp => 2,
                    Derived::Show => 1,
                    Derived::Default => 0,
                };
                self.charge(0, 1, 1)?;
                let (parameters, result) = self.signature(signature, arity)?;
                let parameters = Forest(parameters);
                let result = Forest(alloc::vec![result]);
                let hidden =
                    type_parameters(signature, self.admission_meter.as_ref())?;
                let ty = self.copied_type(ty)?;
                Ok((
                    parameters,
                    result,
                    hidden,
                    Target::Static(
                        crate::mir::Callee::Derived { kind: *kind, ty },
                        Vec::new(),
                        None,
                    ),
                ))
            }
            hir::Implementation::Field(_) => {
                unreachable!("fields have no method adapter")
            }
        }
    }

    fn receiver_comparison(
        &self,
        member: usize,
    ) -> super::Lowered<crate::mir::ReceiverComparison> {
        self.charge(
            0,
            0,
            u64::try_from(self.tables.dispatch.len())
                .map_err(|_| crate::meter::RunBound::Work)?
                .checked_mul(7)
                .ok_or(crate::meter::RunBound::Work)?,
        )?;
        Ok({
            if self
                .tables
                .dispatch
                .iter()
                .position(|member| member.label == "eq")
                == Some(member)
            {
                crate::mir::ReceiverComparison::Eq
            } else if self
                .tables
                .dispatch
                .iter()
                .position(|member| member.label == "cmp")
                == Some(member)
            {
                crate::mir::ReceiverComparison::Cmp
            } else {
                crate::mir::ReceiverComparison::Other
            }
        })
    }

    pub(super) fn complete_receiver_adapters(&mut self) -> super::Lowered<()> {
        self.charge(
            0,
            self.receiver_adapters.len(),
            u64::try_from(self.receiver_adapters.len())
                .map_err(|_| crate::meter::RunBound::Work)?,
        )?;
        let adapters: Vec<_> = self
            .receiver_adapters
            .iter()
            .filter(|adapter| self.bodies[adapter.body].blocks.is_empty())
            .cloned()
            .collect();
        for adapter in adapters {
            self.complete_receiver_adapter(&adapter)?;
        }
        self.receiver_contexts.resize(self.bodies.len(), None);
        Ok(())
    }

    fn complete_receiver_adapter(
        &mut self,
        adapter: &crate::mir::ReceiverAdapter,
    ) -> super::Lowered<()> {
        let tables = self.tables;
        let row = &tables.dispatch[adapter.member].rows[adapter.row];
        let node = self.bodies[adapter.body].node;
        let declared = matches!(&row.target, hir::Implementation::Declared(_));
        let (parameters, mut result, mut hidden, target) = self
            .receiver_adapter_prototype(
                &row.target,
                &row.ty,
                row.declared_arity,
            )?;
        let input_parameters =
            self.adapter_inputs(row.input_contract, &mut hidden)?;
        let mut used = type_parameters(&row.ty, self.admission_meter.as_ref())?;
        self.collect_adapter_parameters(&mut used, &hidden, &parameters.0)?;
        let mut found =
            type_parameters(&result.0[0], self.admission_meter.as_ref())?;
        self.append_parameters(&mut used, &mut found)?;
        let fresh = self.fresh_parameter(&used)?;
        assert!(fresh <= used.len(), "a fresh parameter");
        self.charge(
            0,
            hidden
                .len()
                .checked_add(1)
                .ok_or(crate::meter::RunBound::Edges)?,
            u64::try_from(hidden.len())
                .map_err(|_| crate::meter::RunBound::Work)?
                .checked_add(1)
                .ok_or(crate::meter::RunBound::Work)?,
        )?;
        let mut witnesses = alloc::vec![fresh];
        witnesses.extend(hidden);
        let protocol_result = if declared {
            Some(self.declared_adapter_result(
                &mut used,
                fresh,
                &mut result.0[0],
                &mut witnesses,
                parameters.0.len(),
            )?)
        } else {
            None
        };
        let mut builder = Builder::new(
            self,
            node,
            result.0.pop().expect("adapter result"),
            witnesses,
            Vec::new(),
        )?;
        builder.record_contract_row(
            adapter.member,
            adapter.row,
            hir::host::Operation::ReceiverAdapter {
                dispatch: adapter.member,
                row: adapter.row,
            },
        )?;
        let arguments = builder.receiver_arguments(
            fresh,
            &parameters.0,
            adapter.receiver_spot,
        )?;
        builder.apply(target, arguments, 0, node)?;
        builder.terminate(Terminator::Return, node)?;
        builder.finish(Some(adapter.body))?;
        self.record_receiver_context(
            adapter,
            row.input_contract,
            input_parameters,
            protocol_result,
        )
    }

    fn adapter_inputs(
        &mut self,
        input_contract: Option<usize>,
        hidden: &mut Vec<usize>,
    ) -> super::Lowered<Vec<usize>> {
        let input_parameters = match input_contract {
            None => Vec::new(),
            Some(entry) => {
                self.charge(0, 1, 1)?;
                let predicate =
                    crate::hir::owned::Predicates(alloc::vec![self
                        .copied_predicate(
                            &self.tables.entries[entry].predicate
                        )?]);
                self.reach_predicate(&predicate.0[0])?;
                input_parameters(
                    &predicate.0[0],
                    self.admission_meter.as_ref(),
                )?
            }
        };
        merge_parameters(
            hidden,
            &input_parameters,
            self.admission_meter.as_ref(),
        )?;
        Ok(input_parameters)
    }

    fn collect_adapter_parameters(
        &self,
        used: &mut Vec<usize>,
        hidden: &[usize],
        parameters: &[hir::Type],
    ) -> super::Lowered<()> {
        self.charge(
            0,
            hidden.len(),
            u64::try_from(hidden.len())
                .map_err(|_| crate::meter::RunBound::Work)?,
        )?;
        used.extend(hidden.iter().copied());
        self.charge(
            0,
            0,
            u64::try_from(parameters.len())
                .map_err(|_| crate::meter::RunBound::Work)?,
        )?;
        for parameter in parameters {
            let mut found =
                type_parameters(parameter, self.admission_meter.as_ref())?;
            self.append_parameters(used, &mut found)?;
        }
        Ok(())
    }

    fn append_parameters(
        &self,
        used: &mut Vec<usize>,
        found: &mut Vec<usize>,
    ) -> super::Lowered<()> {
        self.charge(
            0,
            found.len(),
            u64::try_from(found.len())
                .map_err(|_| crate::meter::RunBound::Work)?,
        )?;
        used.append(found);
        Ok(())
    }

    fn fresh_parameter(&self, used: &[usize]) -> super::Lowered<usize> {
        let mut fresh = 0;
        while fresh <= used.len() {
            self.charge(
                0,
                0,
                u64::try_from(used.len())
                    .map_err(|_| crate::meter::RunBound::Work)?,
            )?;
            if !used.contains(&fresh) {
                break;
            }
            fresh += 1;
        }
        Ok(fresh)
    }

    fn declared_adapter_result(
        &self,
        used: &mut Vec<usize>,
        fresh: usize,
        result: &mut hir::Type,
        witnesses: &mut Vec<usize>,
        arity: usize,
    ) -> super::Lowered<crate::mir::ReceiverResult> {
        self.charge(0, 1, 1)?;
        used.push(fresh);
        let result_id = self.fresh_parameter(used)?;
        assert!(result_id <= used.len(), "a fresh result parameter");
        crate::hir::owned::Forest::drain(result);
        *result = hir::Type::Parameter(result_id);
        let position = witnesses.len();
        self.charge(0, 1, 1)?;
        witnesses.push(result_id);
        Ok(crate::mir::ReceiverResult {
            meaning: position,
            arity,
        })
    }

    fn record_receiver_context(
        &mut self,
        adapter: &crate::mir::ReceiverAdapter,
        input_contract: Option<usize>,
        input_parameters: Vec<usize>,
        protocol_result: Option<crate::mir::ReceiverResult>,
    ) -> super::Lowered<()> {
        let growth = self
            .bodies
            .len()
            .saturating_sub(self.receiver_contexts.len());
        self.charge(
            0,
            growth,
            u64::try_from(growth).map_err(|_| crate::meter::RunBound::Work)?,
        )?;
        self.receiver_contexts.resize(self.bodies.len(), None);
        self.receiver_contexts[adapter.body] =
            Some(crate::mir::ReceiverContext {
                input_contract,
                input_parameters,
                receiver_meaning: 0,
                protocol_result,
                comparison: self.receiver_comparison(adapter.member)?,
            });
        Ok(())
    }
}

impl Builder<'_, '_> {
    fn receiver_arguments(
        &mut self,
        fresh: usize,
        parameters: &[hir::Type],
        receiver_spot: usize,
    ) -> super::Lowered<Arguments> {
        self.spot(None, hir::Type::Parameter(fresh))?;
        for (spot, ty) in parameters.iter().enumerate() {
            if spot != receiver_spot {
                self.spot(None, self.lowering.copied_type(ty)?)?;
            }
        }
        self.lowering.charge(
            0,
            parameters.len(),
            u64::try_from(parameters.len())
                .map_err(|_| crate::meter::RunBound::Work)?
                .checked_mul(2)
                .ok_or(crate::meter::RunBound::Work)?,
        )?;
        let mut args: Vec<_> =
            (2..=parameters.len()).map(Operand::Local).collect();
        args.insert(receiver_spot, Operand::Local(1));
        Ok(Arguments {
            args,
            receiver: None,
            argument: None,
        })
    }
}

/// Deterministic parameter order, without expanding generic templates.
pub(super) fn type_parameters(
    ty: &hir::Type,
    meter: Option<&alloc::rc::Rc<crate::meter::RunMeter>>,
) -> super::Lowered<Vec<usize>> {
    use crate::meter::RunBound;
    use crate::mir::dispatch::charge;
    charge(meter, 0, 1, 1)?;
    let mut found = Vec::new();
    let mut pending = alloc::vec![ty];
    while let Some(ty) = pending.pop() {
        charge(meter, 0, 0, 1)?;
        let children = match ty {
            hir::Type::Parameter(id) => {
                charge(
                    meter,
                    0,
                    0,
                    u64::try_from(found.len()).map_err(|_| RunBound::Work)?,
                )?;
                if !found.contains(id) {
                    charge(meter, 0, 1, 1)?;
                    found.push(*id);
                }
                continue;
            }
            hir::Type::Meaning { arguments, .. }
            | hir::Type::Tuple(arguments)
            | hir::Type::Packed(arguments)
            | hir::Type::All(arguments)
            | hir::Type::Sum(arguments) => arguments.as_slice(),
            hir::Type::Array {
                element: a,
                length: b,
            }
            | hir::Type::Function {
                parameter: a,
                result: b,
            } => {
                charge(meter, 0, 2, 2)?;
                pending.push(b);
                pending.push(a);
                continue;
            }
            hir::Type::Not(inner) => {
                charge(meter, 0, 1, 1)?;
                pending.push(inner);
                continue;
            }
            hir::Type::Unit | hir::Type::Number(_) | hir::Type::Session(_) => {
                continue
            }
        };
        charge(
            meter,
            0,
            children.len(),
            u64::try_from(children.len()).map_err(|_| RunBound::Work)?,
        )?;
        pending.extend(children.iter().rev());
    }
    Ok(found)
}

/// Exactly the original meaning variables an input Function entry executes.
pub(super) fn input_parameters(
    predicate: &hir::Predicate,
    meter: Option<&alloc::rc::Rc<crate::meter::RunMeter>>,
) -> super::Lowered<Vec<usize>> {
    use crate::meter::RunBound;
    use crate::mir::dispatch::charge;
    charge(meter, 0, 1, 1)?;
    let mut found = Vec::new();
    let mut pending = alloc::vec![(predicate, true)];
    while let Some((part, entry)) = pending.pop() {
        charge(meter, 0, 0, 1)?;
        if entry {
            if let hir::Predicate::Function { parameter, result } = part {
                charge(meter, 0, 2, 2)?;
                pending.extend([
                    (result.as_ref(), true),
                    (
                        parameter.as_ref(),
                        matches!(
                            parameter.as_ref(),
                            hir::Predicate::Function { .. }
                        ),
                    ),
                ]);
            }
            continue;
        }
        match part {
            hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                charge(
                    meter,
                    0,
                    parts.len(),
                    u64::try_from(parts.len()).map_err(|_| RunBound::Work)?,
                )?;
                pending.extend(parts.iter().rev().map(|part| (part, false)));
            }
            hir::Predicate::Not(inner) => {
                charge(meter, 0, 1, 1)?;
                pending.push((inner, false));
            }
            hir::Predicate::Test { meanings, .. } => {
                charge(
                    meter,
                    0,
                    0,
                    u64::try_from(meanings.len())
                        .map_err(|_| RunBound::Work)?,
                )?;
                for ty in meanings {
                    merge_parameters(
                        &mut found,
                        &type_parameters(ty, meter)?,
                        meter,
                    )?;
                }
            }
            hir::Predicate::Function { .. }
            | hir::Predicate::Nonzero { .. } => {}
        }
    }
    Ok(found)
}

/// Append the `ids` not in `found`, in order, charging each search and append.
pub(super) fn merge_parameters(
    found: &mut Vec<usize>,
    ids: &[usize],
    meter: Option<&alloc::rc::Rc<crate::meter::RunMeter>>,
) -> super::Lowered<()> {
    use crate::meter::RunBound;
    use crate::mir::dispatch::charge;
    for &id in ids {
        charge(
            meter,
            0,
            0,
            u64::try_from(found.len()).map_err(|_| RunBound::Work)?,
        )?;
        if !found.contains(&id) {
            charge(meter, 0, 1, 1)?;
            found.push(id);
        }
    }
    Ok(())
}
