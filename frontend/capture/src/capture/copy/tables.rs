use super::source_types::{origin, source_type};
use crate::capture::{Host, Use};
use crate::hir::{
    self,
    host::{BodyRecord, HostSide, Operation},
    owned::Forest,
};
use crate::meter::{RunBound, RunMeter};
use crate::resolve::Origin;
use crate::typed::contract::host::{
    HostTables, IndexedRow, IndexedTarget, IndexedUse,
};
use crate::typed::contract::{ContractUse, SourceContract};
use crate::types::SourceTypes;
use crate::value::{
    copy::{tables::drain_implementation, Copier},
    typework,
};
use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::any::Any;

pub fn contract_use(
    copier: &Copier,
    usage: &ContractUse,
) -> Result<ContractUse, RunBound> {
    source_use(
        copier,
        usage.source.rc(),
        &usage.callable,
        &usage.meanings,
        usage.receiver.as_ref(),
    )
}
fn source_use(
    copier: &Copier,
    source: &Rc<SourceContract>,
    callable: &crate::types::Type,
    meanings: &[crate::types::Type],
    receiver: Option<&crate::types::Type>,
) -> Result<ContractUse, RunBound> {
    copier.meter.nodes(1)?;
    copier.meter.edges(1)?;
    let mut roots = source_type(copier, callable)?;
    copier.meter.edges(meanings.len())?;
    for ty in meanings {
        roots.0.append(&mut source_type(copier, ty)?.0);
    }
    if let Some(receiver) = receiver {
        roots.0.append(&mut source_type(copier, receiver)?.0);
    }
    let receiver = receiver.map(|_| roots.0.pop().expect("receiver type"));
    let mut meanings = roots.0.split_off(1);
    let callable = roots.0.pop().expect("callable type");
    Ok(ContractUse {
        source: Rc::clone(source).into(),
        callable,
        meanings: core::mem::take(&mut meanings),
        receiver,
    })
}

pub fn usage(
    copier: &Copier,
    usage: &Use,
    source: &Rc<SourceContract>,
) -> Result<Use, RunBound> {
    copier.meter.nodes(1)?;
    let origin = origin(copier, &usage.origin)?;
    let mut lowered =
        typework::copy_type(&usage.lowered_callable, &copier.meter)?;
    let mut meanings = Forest(copier.types(&usage.lowered_meanings)?);
    let contract = source_use(
        copier,
        source,
        &usage.callable,
        &usage.meanings,
        usage.receiver.as_ref(),
    )?;
    Ok(Use {
        source: usage.source,
        origin,
        site: usage.site,
        callable: contract.callable,
        meanings: contract.meanings,
        receiver: contract.receiver,
        lowered_callable: lowered.0.pop().expect("one copied callable"),
        lowered_meanings: core::mem::take(&mut meanings.0),
    })
}

impl HostSide for Host {
    fn fork(&self) -> Box<dyn HostSide> {
        Box::new(self.clone())
    }

    fn same(&self, other: Option<&dyn HostSide>) -> bool {
        other.map_or_else(
            || self.0 == HostTables::default(),
            |other| other.data().downcast_ref() == Some(&self.0),
        )
    }

    fn data(&self) -> &dyn Any {
        &self.0
    }

    fn data_mut(&mut self) -> &mut dyn Any {
        &mut self.0
    }

    fn copied(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Box<dyn HostSide>, RunBound> {
        let copier = Copier {
            meter: Rc::clone(meter),
        };
        let original = &self.0;
        let mut snapshot = Self::default();
        for target in &original.targets {
            copier.meter.nodes(1)?;
            let origin = origin(&copier, &target.origin)?;
            snapshot.0.targets.push(IndexedTarget {
                origin,
                site: target.site,
                target: copier.implementation(&target.target)?,
            });
        }
        for usage in &original.uses {
            copier.meter.nodes(1)?;
            let origin = origin(&copier, &usage.origin)?;
            let mut lowered =
                typework::copy_type(&usage.callable, &copier.meter)?;
            lowered.0.extend(copier.types(&usage.meanings)?);
            let source = contract_use(&copier, &usage.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.uses.push(IndexedUse {
                node: usage.node,
                origin,
                site: usage.site,
                usage: source,
                callable: lowered.0.pop().expect("use callable"),
                meanings,
            });
        }
        for row in &original.rows {
            copier.meter.nodes(1)?;
            let mut lowered =
                typework::copy_type(&row.callable, &copier.meter)?;
            lowered.0.extend(copier.types(&row.meanings)?);
            let usage = contract_use(&copier, &row.usage)?;
            let meanings = lowered.0.split_off(1);
            snapshot.0.rows.push(IndexedRow {
                dispatch: row.dispatch,
                row: row.row,
                usage,
                callable: lowered.0.pop().expect("row callable"),
                meanings,
            });
        }
        copier.meter.nodes(original.checked.len())?;
        copier.meter.edges(original.checked.len())?;
        for checked in &original.checked {
            snapshot.0.checked.push(crate::typed::DeclaredExpression {
                origin: origin(&copier, &checked.origin)?,
                value: checked.value,
                resolved: Rc::clone(&checked.resolved),
                typed: Rc::clone(&checked.typed).into(),
            });
        }
        Ok(Box::new(snapshot))
    }

    fn record_contract_target(
        &self,
        node: usize,
        target: &hir::Implementation,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.uses.iter().enumerate() {
            charge(0, 0, 1)?;
            if usage.node != node {
                continue;
            }
            let member = &usage.usage.source.member;
            let origin = if member.origin == Origin::This {
                &usage.origin
            } else {
                &member.origin
            };
            let mut matched = false;
            for selected in &self.0.targets {
                let size = |origin: &Origin| match origin {
                    Origin::Host(name) | Origin::File(name) => name.len(),
                    _ => 0,
                };
                charge(
                    0,
                    0,
                    u64::try_from(size(&selected.origin).max(size(origin)))
                        .map_err(|_| crate::meter::RunBound::Work)?
                        .checked_add(1)
                        .ok_or(crate::meter::RunBound::Work)?,
                )?;
                if &selected.origin != origin
                    || selected.site != member.declaration
                {
                    continue;
                }
                matched = match (&selected.target, target) {
                    (
                        hir::Implementation::Declared(a),
                        hir::Implementation::Declared(b),
                    )
                    | (
                        hir::Implementation::Definition { index: a, .. },
                        hir::Implementation::Definition { index: b, .. },
                    ) => a == b,
                    _ => false,
                };
                if matched {
                    break;
                }
            }
            if matched {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Node(index),
                    operation,
                )?;
            }
        }
        Ok(())
    }

    fn record_dispatch_contracts(
        &self,
        member: usize,
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.rows.iter().enumerate() {
            charge(0, 0, 1)?;
            if usage.dispatch == member {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Row(index),
                    &hir::host::Operation::DynamicRow {
                        dispatch: usage.dispatch,
                        row: usage.row,
                        block,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn record_walked_contracts(
        &self,
        tables: &hir::Tables,
        labels: &[&str],
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.rows.iter().enumerate() {
            let label = tables.dispatch[usage.dispatch].label.as_str();
            let comparisons = label
                .len()
                .checked_add(1)
                .and_then(|n| n.checked_mul(labels.len()))
                .ok_or(crate::meter::RunBound::Work)?;
            charge(
                0,
                0,
                u64::try_from(comparisons)
                    .map_err(|_| crate::meter::RunBound::Work)?
                    .checked_add(1)
                    .ok_or(crate::meter::RunBound::Work)?,
            )?;
            if labels.contains(&label) {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Row(index),
                    &hir::host::Operation::WalkedRow {
                        dispatch: usage.dispatch,
                        row: usage.row,
                        block,
                    },
                )?;
            }
        }
        Ok(())
    }

    fn record_contract_row(
        &self,
        dispatch: usize,
        row: usize,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        for (index, usage) in self.0.rows.iter().enumerate() {
            charge(0, 0, 1)?;
            if usage.dispatch == dispatch && usage.row == row {
                record_contract(
                    host_uses,
                    meter,
                    charge,
                    hir::host::BodyUse::Row(index),
                    operation,
                )?;
            }
        }
        Ok(())
    }
}

fn record_contract(
    host_uses: &mut Vec<BodyRecord>,
    meter: Option<&Rc<RunMeter>>,
    charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    reference: hir::host::BodyUse,
    operation: &hir::host::Operation,
) -> Result<(), RunBound> {
    for known in &*host_uses {
        charge(0, 0, 1)?;
        if known.reference == reference
            && crate::capture::same(&known.operation, operation, meter)?
        {
            return Ok(());
        }
    }
    charge(1, 1, 1)?;
    let operation = match meter {
        Some(meter) => Copier {
            meter: alloc::rc::Rc::clone(meter),
        }
        .operation(operation)?,
        None => operation.clone(),
    };
    host_uses.push(hir::host::BodyRecord {
        reference,
        operation,
    });
    Ok(())
}

impl Drop for Host {
    fn drop(&mut self) {
        let tables = &mut self.0;
        for target in &mut tables.targets {
            drain_implementation(core::mem::replace(
                &mut target.target,
                hir::Implementation::Field(0),
            ));
        }
        for usage in &mut tables.uses {
            Forest::drain(&mut usage.callable);
            drop(Forest(core::mem::take(&mut usage.meanings)));
            drain_usage(&mut usage.usage);
        }
        for row in &mut tables.rows {
            Forest::drain(&mut row.callable);
            drop(Forest(core::mem::take(&mut row.meanings)));
            drain_usage(&mut row.usage);
        }
    }
}

fn drain_usage(usage: &mut ContractUse) {
    SourceTypes::drain(&mut usage.callable);
    drop(SourceTypes(core::mem::take(&mut usage.meanings)));
    if let Some(ty) = usage.receiver.take() {
        drop(SourceTypes(alloc::vec![ty]));
    }
}
