use super::copy::{source_types, tables};
use super::{same, Requirements, Use};
use crate::hir::host::{
    drain_operation, BodyOperation, BodyRecord, BodyUse, Operation, Row,
};
use crate::meter::{Locator, RunBound, RunError, RunMeter};
use crate::typed::contract::{ContractUse, Contracts, SourceContract, UseSite};
use crate::value::copy::{tables::drain_row, Copier};
use crate::{hir, resolve::Origin, typed, types::SourceTypes, value::typework};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};

impl Drop for Requirements {
    fn drop(&mut self) {
        use crate::hir::owned::Forest;
        // Drain one owned subtree at a time, including quota-failure prefixes.
        for usage in &mut self.uses {
            SourceTypes::drain(&mut usage.callable);
            drop(SourceTypes(core::mem::take(&mut usage.meanings)));
            if let Some(receiver) = usage.receiver.take() {
                drop(SourceTypes(alloc::vec![receiver]));
            }
            Forest::drain(&mut usage.lowered_callable);
            drop(Forest(core::mem::take(&mut usage.lowered_meanings)));
        }
        for operations in &mut self.operations {
            for record in operations {
                drain_operation(&mut record.operation);
            }
        }
        for row in self.row_identities.values_mut() {
            drain_row(row);
        }
        typed::drain_expressions(&mut self.checked);
    }
}
impl Requirements {
    #[must_use]
    #[doc(hidden)]
    pub fn new() -> Self {
        Self {
            sources: Contracts::default(),
            uses: Vec::new(),
            bodies: Vec::new(),
            operations: Vec::new(),
            rows: Vec::new(),
            row_identities: BTreeMap::new(),
            checked: Vec::new(),
        }
    }
    #[must_use]
    pub fn sources(&self) -> &[Rc<SourceContract>] {
        &self.sources
    }
    #[must_use]
    pub fn uses(&self) -> &[Use] {
        &self.uses
    }
    /// Selected and potential use indices for a body; inspect `body_operations`
    /// before interpreting these as executable requirements.
    #[must_use]
    pub fn body_uses(&self, body: usize) -> Option<&[usize]> {
        self.bodies.get(body).map(Vec::as_slice)
    }
    /// Operation contexts within this body. Block locators address its MIR
    /// blocks, which retain the call's actual arguments and inherited witnesses.
    #[must_use]
    pub fn body_operations(&self, body: usize) -> Option<&[BodyOperation]> {
        self.operations.get(body).map(Vec::as_slice)
    }
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
    #[must_use]
    pub fn checked_expressions(&self) -> &[typed::DeclaredExpression] {
        &self.checked
    }

    fn add(
        &mut self,
        usage: &ContractUse,
        origin: &Origin,
        site: UseSite,
        callable: &hir::Type,
        meanings: &[hir::Type],
        copier: Option<&Copier>,
    ) -> Result<usize, RunBound> {
        if let Some(copier) = copier {
            copier.meter.nodes(1)?;
            copier.meter.edges(2)?;
            copier.meter.work(
                u64::try_from(self.sources.len())
                    .map_err(|_| RunBound::Work)?,
            )?;
        }
        let source = self
            .sources
            .iter()
            .position(|source| Rc::ptr_eq(source, usage.source.rc()))
            .unwrap_or_else(|| {
                self.sources.push(Rc::clone(usage.source.rc()));
                self.sources.len() - 1
            });
        let result = self.uses.len();
        let entry = if let Some(copier) = copier {
            let origin = source_types::origin(copier, origin)?;
            let mut lowered =
                crate::hir::owned::Forest(copier.types(meanings)?);
            let mut callable = typework::copy_type(callable, &copier.meter)?;
            // Move the source roots only after every fallible IR copy succeeds.
            let usage = tables::contract_use(copier, usage)?;
            Use {
                source,
                origin,
                site,
                callable: usage.callable,
                meanings: usage.meanings,
                receiver: usage.receiver,
                lowered_callable: callable.0.pop().expect("one use callable"),
                lowered_meanings: core::mem::take(&mut lowered.0),
            }
        } else {
            Use {
                source,
                origin: origin.clone(),
                site,
                callable: usage.callable.clone(),
                meanings: usage.meanings.clone(),
                receiver: usage.receiver.clone(),
                lowered_callable: callable.clone(),
                lowered_meanings: meanings.to_vec(),
            }
        };
        self.uses.push(entry);
        Ok(result)
    }
    #[expect(
        clippy::too_many_lines,
        reason = "one metered pass over checked uses, bodies and rows that fills one result"
    )]
    #[doc(hidden)]
    pub fn capture(
        tables: &hir::Tables,
        bodies: &[Vec<BodyRecord>],
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<Self, RunBound> {
        let host = crate::typed::contract::host::HostTables::read(&tables.host);
        let copier = meter.map(|meter| Copier {
            meter: Rc::clone(meter),
        });
        if let Some(meter) = meter {
            meter.nodes(1)?;
            meter.edges(bodies.len())?;
            meter.edges(bodies.len())?;
            meter.edges(host.checked.len())?;
            meter.nodes(host.checked.len())?;
            for count in [bodies.len(), host.checked.len(), host.rows.len()] {
                meter
                    .work(u64::try_from(count).map_err(|_| RunBound::Work)?)?;
            }
        }
        let mut result = Self::new();
        result.bodies.resize_with(bodies.len(), Vec::new);
        result.operations.resize_with(bodies.len(), Vec::new);
        for checked in &host.checked {
            result.checked.push(typed::DeclaredExpression {
                origin: match &copier {
                    Some(copier) => {
                        source_types::origin(copier, &checked.origin)?
                    }
                    None => checked.origin.clone(),
                },
                value: checked.value,
                resolved: Rc::clone(&checked.resolved),
                typed: Rc::clone(&checked.typed).into(),
            });
        }
        let mut indexes = BTreeMap::new();
        for (body_index, body) in bodies.iter().enumerate() {
            for record in body {
                if let Some(meter) = meter {
                    meter.work(
                        u64::try_from(indexes.len())
                            .map_err(|_| RunBound::Work)?,
                    )?;
                    meter.nodes(1)?;
                    meter.edges(2)?;
                }
                let reference = record.reference;
                let known = if let Some(known) = indexes.get(&reference) {
                    *known
                } else {
                    let known = match reference {
                        BodyUse::Node(index) => {
                            let usage = &host.uses[index];
                            result.add(
                                &usage.usage,
                                &usage.origin,
                                usage.site,
                                &usage.callable,
                                &usage.meanings,
                                copier.as_ref(),
                            )?
                        }
                        BodyUse::Row(index) => {
                            let row = &host.rows[index];
                            result.add(
                                &row.usage,
                                &row.usage.source.member.origin,
                                UseSite::Callee(
                                    row.usage.source.member.declaration,
                                ),
                                &row.callable,
                                &row.meanings,
                                copier.as_ref(),
                            )?
                        }
                    };
                    indexes.insert(reference, known);
                    known
                };
                if let Some(meter) = meter {
                    meter.work(
                        u64::try_from(result.bodies[body_index].len())
                            .map_err(|_| RunBound::Work)?,
                    )?;
                }
                let operation = match &copier {
                    Some(copier) => copier.operation(&record.operation)?,
                    None => record.operation.clone(),
                };
                if !result.bodies[body_index].contains(&known) {
                    result.bodies[body_index].push(known);
                }
                result.operations[body_index].push(BodyOperation {
                    usage: known,
                    operation,
                });
            }
        }
        for (index, row) in host.rows.iter().enumerate() {
            if let Some(meter) = meter {
                meter.work(
                    u64::try_from(indexes.len()).map_err(|_| RunBound::Work)?,
                )?;
            }
            let Some(&usage) = indexes.get(&BodyUse::Row(index)) else {
                continue;
            };
            let Some(identity) = tables
                .dispatch
                .get(row.dispatch)
                .and_then(|dispatch| dispatch.rows.get(row.row))
            else {
                continue;
            };
            if let Some(meter) = meter {
                meter.nodes(1)?;
                meter.edges(2)?;
                meter.work(
                    u64::try_from(result.row_identities.len())
                        .map_err(|_| RunBound::Work)?,
                )?;
            }
            let identity = match &copier {
                Some(copier) => copier.row(identity)?,
                None => identity.clone(),
            };
            if let Some(mut replaced) = result
                .row_identities
                .insert((row.dispatch, row.row), identity)
            {
                drain_row(&mut replaced);
            }
            result.rows.push(Row {
                dispatch: row.dispatch,
                row: row.row,
                usage,
            });
        }
        Ok(result)
    }
    #[doc(hidden)]
    pub fn copied(&self, copier: &Copier) -> Result<Self, RunError> {
        let meter = &copier.meter;
        meter.nodes(1)?;
        let mut result = Self::new();
        meter.edges(self.sources.len())?;
        result.sources.extend(self.sources.iter().cloned());
        meter.edges(self.uses.len())?;
        for usage in &self.uses {
            let source = self.sources.get(usage.source).ok_or_else(|| {
                RunError::InvalidReference {
                    at: Locator::default(),
                }
            })?;
            result.uses.push(tables::usage(copier, usage, source)?);
        }
        meter.nodes(self.bodies.len())?;
        meter.edges(self.bodies.len())?;
        for references in &self.bodies {
            meter.edges(references.len())?;
            result.bodies.push(references.clone());
        }
        meter.nodes(self.operations.len())?;
        meter.edges(self.operations.len())?;
        for operations in &self.operations {
            meter.edges(operations.len())?;
            result.operations.push(Vec::new());
            let target = result
                .operations
                .last_mut()
                .expect("copied body operations");
            for record in operations {
                meter.nodes(1)?;
                target.push(BodyOperation {
                    usage: record.usage,
                    operation: copier.operation(&record.operation)?,
                });
            }
        }
        meter.edges(self.rows.len())?;
        result.rows.extend(self.rows.iter().cloned());
        for (&key, row) in &self.row_identities {
            meter.nodes(1)?;
            meter.edges(1)?;
            meter.work(
                u64::try_from(result.row_identities.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
            result.row_identities.insert(key, copier.row(row)?);
        }
        meter.nodes(self.checked.len())?;
        meter.edges(self.checked.len())?;
        for checked in &self.checked {
            result.checked.push(typed::DeclaredExpression {
                origin: source_types::origin(copier, &checked.origin)?,
                value: checked.value,
                resolved: Rc::clone(&checked.resolved),
                typed: Rc::clone(&checked.typed).into(),
            });
        }
        Ok(result)
    }

    #[doc(hidden)]
    pub fn joined(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
    ) -> Option<Rc<Self>> {
        Self::joined_using(kept, incoming, bodies, size, tables, None)
            .expect("ordinary requirement joining has no proof limit")
    }

    #[doc(hidden)]
    pub fn joined_bounded(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
        meter: Rc<RunMeter>,
    ) -> Result<Option<Rc<Self>>, RunError> {
        Self::joined_using(
            kept,
            incoming,
            bodies,
            size,
            tables,
            Some(&Copier { meter }),
        )
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one metered join whose phases shift indices into one shared result"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn joined_using(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
        copier: Option<&Copier>,
    ) -> Result<Option<Rc<Self>>, RunError> {
        let (Some(kept), Some(incoming)) = (kept, incoming) else {
            return Ok(None);
        };
        let meter = copier.map(|copier| &copier.meter);
        let mut result = match copier {
            Some(copier) => kept.copied(copier)?,
            None => kept.clone(),
        };
        result.retain_rows_using(tables, meter)?;
        if let Some(meter) = meter {
            if size < result.bodies.len() || size < result.operations.len() {
                return Err(RunError::InvalidReference {
                    at: Locator::default(),
                });
            }
            let added = size
                .saturating_sub(result.bodies.len())
                .checked_add(size.saturating_sub(result.operations.len()))
                .ok_or_else(|| meter.refuse(RunBound::Edges))?;
            meter.nodes(added)?;
            meter.edges(added)?;
        }
        result.bodies.resize(size, Vec::new());
        result.operations.resize(size, Vec::new());
        let sources = result.sources.len();
        let uses = result.uses.len();
        let shifted =
            |index: usize, offset: usize| -> Result<usize, RunError> {
                meter.map_or_else(
                    || Ok(index + offset),
                    |meter| {
                        index
                            .checked_add(offset)
                            .ok_or_else(|| meter.refuse(RunBound::Edges).into())
                    },
                )
            };
        if let Some(meter) = meter {
            meter.edges(incoming.sources.len())?;
        }
        result.sources.extend(incoming.sources.iter().cloned());
        if let Some(meter) = meter {
            meter.edges(incoming.uses.len())?;
        }
        for usage in &incoming.uses {
            let mut usage = match copier {
                Some(copier) => tables::usage(
                    copier,
                    usage,
                    incoming.sources.get(usage.source).ok_or_else(|| {
                        RunError::InvalidReference {
                            at: Locator::default(),
                        }
                    })?,
                )?,
                None => usage.clone(),
            };
            usage.source = shifted(usage.source, sources)?;
            result.uses.push(usage);
        }
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(bodies.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for (own, target) in bodies.iter().enumerate() {
            if let Some(target) = target {
                if let Some(references) = incoming.bodies.get(own) {
                    if copier.is_some()
                        && (*target >= result.bodies.len()
                            || own >= incoming.operations.len())
                    {
                        return Err(RunError::InvalidReference {
                            at: Locator::default(),
                        });
                    }
                    if let Some(meter) = meter {
                        meter.edges(references.len())?;
                        meter.edges(incoming.operations[own].len())?;
                        for operation in &result.operations[*target] {
                            same(
                                &operation.operation,
                                &operation.operation,
                                Some(meter),
                            )?;
                        }
                        meter.work(
                            u64::try_from(result.bodies[*target].len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        for operation in &mut result.operations[*target] {
                            drain_operation(&mut operation.operation);
                        }
                    }
                    result.bodies[*target].clear();
                    for index in references {
                        result.bodies[*target].push(shifted(*index, uses)?);
                    }
                    result.operations[*target].clear();
                    for operation in &incoming.operations[own] {
                        let mut operation = match copier {
                            Some(copier) => {
                                copier.meter.nodes(1)?;
                                BodyOperation {
                                    usage: operation.usage,
                                    operation: copier
                                        .operation(&operation.operation)?,
                                }
                            }
                            None => operation.clone(),
                        };
                        operation.usage = shifted(operation.usage, uses)?;
                        result.operations[*target].push(operation);
                    }
                }
            }
        }
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(incoming.rows.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for row in &incoming.rows {
            if let Some(meter) = meter {
                meter.work(
                    u64::try_from(result.rows.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                meter.nodes(1)?;
                meter.edges(1)?;
            }
            result.rows.retain(|old| {
                old.dispatch != row.dispatch || old.row != row.row
            });
            result.rows.push(Row {
                usage: shifted(row.usage, uses)?,
                ..row.clone()
            });
        }
        if let Some(copier) = copier {
            for (&key, row) in &incoming.row_identities {
                copier.meter.nodes(1)?;
                copier.meter.edges(1)?;
                let comparisons = result
                    .row_identities
                    .len()
                    .checked_add(1)
                    .and_then(|count| count.checked_mul(4))
                    .and_then(|count| u64::try_from(count).ok())
                    .ok_or_else(|| copier.meter.refuse(RunBound::Work))?;
                copier.meter.work(comparisons)?;
                if let Some(old) = result.row_identities.get(&key) {
                    Self::row_equal(old, old, &copier.meter)?;
                }
                if let Some(mut old) =
                    result.row_identities.insert(key, copier.row(row)?)
                {
                    drain_row(&mut old);
                }
            }
            copier.meter.nodes(incoming.checked.len())?;
            copier.meter.edges(incoming.checked.len())?;
            for checked in &incoming.checked {
                result.checked.push(typed::DeclaredExpression {
                    origin: source_types::origin(copier, &checked.origin)?,
                    value: checked.value,
                    resolved: Rc::clone(&checked.resolved),
                    typed: Rc::clone(&checked.typed).into(),
                });
            }
        } else {
            result
                .row_identities
                .extend(incoming.row_identities.clone());
            result.checked.extend(incoming.checked.iter().cloned());
        }
        result.retain_rows_using(tables, meter)?;
        if let Some(meter) = meter {
            meter.nodes(1)?;
        }
        Ok(Some(Rc::new(result)))
    }
    /// Rows follow the prospective catalog; source/call records keep fixed code provenance.
    #[doc(hidden)]
    pub fn retain_rows(&mut self, tables: &hir::Tables) {
        self.retain_rows_using(tables, None)
            .expect("ordinary row retention has no proof limit");
    }

    fn row_equal(
        left: &hir::DispatchRow,
        right: &hir::DispatchRow,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        meter.work(1)?;
        if left.input_contract != right.input_contract
            || left.declared_arity != right.declared_arity
            || left.receiver_spot != right.receiver_spot
            || !typework::types_equal(&left.ty, &right.ty, meter)?
            || !typework::types_equal(&left.receiver, &right.receiver, meter)?
        {
            return Ok(false);
        }
        match (&left.argument, &right.argument) {
            (Some(left), Some(right)) => {
                if !typework::types_equal(left, right, meter)? {
                    return Ok(false);
                }
            }
            (None, None) => (),
            _ => return Ok(false),
        }
        Ok(match (&left.target, &right.target) {
            (
                hir::Implementation::Field(left),
                hir::Implementation::Field(right),
            )
            | (
                hir::Implementation::Declared(left),
                hir::Implementation::Declared(right),
            ) => left == right,
            (
                hir::Implementation::Definition {
                    index: left,
                    meanings: a,
                },
                hir::Implementation::Definition {
                    index: right,
                    meanings: b,
                },
            ) => {
                if left != right || a.len() != b.len() {
                    return Ok(false);
                }
                meter.work(
                    u64::try_from(a.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                for (a, b) in a.iter().zip(b) {
                    if !typework::types_equal(a, b, meter)? {
                        return Ok(false);
                    }
                }
                true
            }
            (
                hir::Implementation::Derived { kind: left, ty: a },
                hir::Implementation::Derived { kind: right, ty: b },
            ) => left == right && typework::types_equal(a, b, meter)?,
            _ => false,
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one metered retain pass whose phases share the failure and liveness state"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    #[doc(hidden)]
    pub fn retain_rows_using(
        &mut self,
        tables: &hir::Tables,
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<(), RunError> {
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(self.row_identities.len())
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        let mut failure = None;
        self.row_identities.retain(|&(dispatch, row), identity| {
            if failure.is_some() {
                return true;
            }
            let actual =
                tables.dispatch.get(dispatch).and_then(|d| d.rows.get(row));

            if let Some(meter) = meter {
                let equal = actual.map_or(Ok(false), |actual| {
                    Self::row_equal(identity, actual, meter)
                });
                match equal {
                    Ok(false) => {
                        // This structural walk pays for retiring the owned nested row.
                        match Self::row_equal(identity, identity, meter) {
                            Ok(_) => {
                                drain_row(identity);
                                false
                            }
                            Err(bound) => {
                                failure = Some(bound);
                                true
                            }
                        }
                    }
                    Ok(true) => true,
                    Err(bound) => {
                        failure = Some(bound);
                        true
                    }
                }
            } else {
                actual == Some(identity)
            }
        });
        if let Some(bound) = failure {
            return Err(bound.into());
        }
        let live =
            |dispatch, row| self.row_identities.contains_key(&(dispatch, row));
        let lookup_work = |count: usize| -> Result<(), RunBound> {
            if let Some(meter) = meter {
                let cost = self
                    .row_identities
                    .len()
                    .checked_add(1)
                    .and_then(|width| width.checked_mul(2))
                    .and_then(|width| count.checked_mul(width))
                    .and_then(|cost| u64::try_from(cost).ok())
                    .ok_or_else(|| meter.refuse(RunBound::Work))?;
                meter.work(cost)?;
            }
            Ok(())
        };
        lookup_work(self.rows.len())?;
        self.rows.retain(|row| live(row.dispatch, row.row));
        if let Some(meter) = meter {
            meter.work(
                u64::try_from(self.operations.len().min(self.bodies.len()))
                    .map_err(|_| meter.refuse(RunBound::Work))?,
            )?;
        }
        for (operations, uses) in
            self.operations.iter_mut().zip(&mut self.bodies)
        {
            lookup_work(operations.len())?;
            if let Some(meter) = meter {
                meter.edges(operations.len())?;
                meter.work(
                    u64::try_from(uses.len())
                        .map_err(|_| meter.refuse(RunBound::Work))?,
                )?;
                let comparisons = operations
                    .len()
                    .checked_mul(operations.len())
                    .and_then(|count| u64::try_from(count).ok())
                    .ok_or_else(|| meter.refuse(RunBound::Work))?;
                meter.work(comparisons)?;
            }
            operations.retain_mut(|record| {
                if failure.is_some() {
                    return true;
                }
                let keep = match record.operation {
                    Operation::SelectedRow { dispatch, row, .. }
                    | Operation::DynamicRow { dispatch, row, .. }
                    | Operation::WalkedRow { dispatch, row, .. }
                    | Operation::ReceiverAdapter { dispatch, row } => {
                        live(dispatch, row)
                    }
                    Operation::Source { .. } | Operation::Call { .. } => true,
                };
                if !keep {
                    if let Some(meter) = meter {
                        match same(
                            &record.operation,
                            &record.operation,
                            Some(meter),
                        ) {
                            Ok(_) => {
                                drain_operation(&mut record.operation);
                            }
                            Err(bound) => {
                                failure = Some(bound);
                                return true;
                            }
                        }
                    }
                }
                keep
            });
            if let Some(bound) = failure {
                return Err(bound.into());
            }
            uses.clear();
            for record in operations {
                if !uses.contains(&record.usage) {
                    uses.push(record.usage);
                }
            }
        }
        Ok(())
    }

    #[must_use]
    #[doc(hidden)]
    pub fn empty() -> Rc<Self> {
        Rc::new(Self::new())
    }
}

#[doc(hidden)]
impl Default for Requirements {
    fn default() -> Self {
        Self::new()
    }
}

impl hir::HostContracts for Requirements {
    fn body_operations(&self, body: usize) -> Option<&[BodyOperation]> {
        Self::body_operations(self, body)
    }

    fn lowered_meanings(&self, usage: usize) -> Option<&[hir::Type]> {
        self.uses()
            .get(usage)
            .map(|usage| usage.lowered_meanings.as_slice())
    }

    fn joined(
        &self,
        incoming: Option<&dyn hir::HostContracts>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
    ) -> Option<Rc<dyn hir::HostContracts>> {
        let incoming = incoming.map(|contracts| {
            (contracts as &dyn core::any::Any)
                .downcast_ref::<Self>()
                .expect("Requirements is the only HostContracts implementation")
        });
        Self::joined(Some(self), incoming, bodies, size, tables)
            .map(|joined| joined as Rc<dyn hir::HostContracts>)
    }

    fn joined_bounded(
        &self,
        incoming: Option<&dyn hir::HostContracts>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
        meter: Rc<RunMeter>,
    ) -> Result<Option<Rc<dyn hir::HostContracts>>, RunError> {
        let incoming = incoming.map(|contracts| {
            (contracts as &dyn core::any::Any)
                .downcast_ref::<Self>()
                .expect("Requirements is the only HostContracts implementation")
        });
        Ok(Self::joined_bounded(
            Some(self),
            incoming,
            bodies,
            size,
            tables,
            meter,
        )?
        .map(|joined| joined as Rc<dyn hir::HostContracts>))
    }

    fn retain_rows(
        mut self: Rc<Self>,
        tables: &hir::Tables,
    ) -> Rc<dyn hir::HostContracts> {
        Rc::make_mut(&mut self).retain_rows(tables);
        self
    }

    fn empty(&self) -> Rc<dyn hir::HostContracts> {
        Self::empty()
    }
}
