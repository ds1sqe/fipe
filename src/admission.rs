//! Immutable source Host-contract capture. This is metadata, not admission proof.

pub(crate) mod cache;
mod graph;
mod input;
mod interface;
mod limits;
pub(crate) mod producer;
mod profile;
mod runtime;
pub(crate) mod transfer;
pub use cache::Store;
pub use input::{AcquireError, InputDescriptor};
pub(crate) use interface::Meter;
pub use interface::{Bound, Error, Interface, Limits, ProviderMember};
pub(crate) use limits::RunMeter;
pub use limits::{Charges, ProducerLimits, ProfileLimits, RunBound, RunLimits};
pub use producer::{
    CheckedAccepted, CheckedReport, CheckedSession, CheckedWithdrawal,
    Executable,
};
pub use profile::{CallId, Dispatched, Entry, Invocation, Profile, Transport};
pub use runtime::{
    CheckedMachine, ExternalCall, Locator, PrepareError, RunError, RunView,
};
pub use transfer::{
    ImportFailure, TransferBound, TransferCharges, TransferError,
    TransferLimits, TransferPacket, TransferRoot,
};

use crate::{
    ast, ir,
    resolve::Origin,
    token::Span,
    typed,
    types::{Scheme, Subst, Type},
};
use alloc::{collections::BTreeMap, rc::Rc, string::String, vec::Vec};

/// Original provider identity. Source sites distinguish overloads within one owner;
/// sites are provenance, never portable compatibility identities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub origin: Origin,
    pub owner: Option<Type>,
    pub name: String,
    pub declaration: Span,
    pub claim: Option<Type>,
    /// False for written Fipe code, whose body is a code dependency.
    pub provider: bool,
}

/// A parsed source expression retained with its immutable original arena.
/// This alone does not establish that the expression was checked or executed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceExpression {
    pub origin: Origin,
    pub module: Rc<ast::Module>,
    pub value: ast::ExprId,
}

/// One original callable place, before its generic signature is instantiated.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub place: typed::Place,
    pub ty: Type,
    pub default: Option<SourceExpression>,
}

/// A generic named schema, including the limits that indexed types erase.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    /// Original arena for parsed field defaults in shape.
    pub module: Rc<ast::Module>,
    pub shape: typed::Shape,
    /// Source parameter kind, bound and omitted-argument default, in binder order.
    pub parameters: Vec<(bool, Vec<Type>, Option<Type>)>,
    pub members: Vec<crate::types::Obligation>,
    pub predicates: Vec<SourceExpression>,
}

/// Detached original generic source contract. Raw source-expression equality is
/// deliberately not exposed as cross-profile semantic compatibility.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceContract {
    pub member: Member,
    pub scheme: Scheme,
    pub places: Vec<Place>,
    pub self_spot: Option<usize>,
    pub body: Option<SourceExpression>,
    pub named: Vec<Named>,
}

/// An actual selected use; its types belong to the caller, not source binders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContractUse {
    pub source: ContractLink,
    pub callable: Type,
    pub meanings: Vec<Type>,
    pub receiver: Option<Type>,
}
impl ContractUse {
    pub(crate) fn applied(&self, subst: &Subst) -> Self {
        Self {
            source: self.source.clone(),
            callable: subst.apply(&self.callable),
            meanings: self.meanings.iter().map(|ty| subst.apply(ty)).collect(),
            receiver: self.receiver.as_ref().map(|ty| subst.apply(ty)),
        }
    }
}

/// The checked source contracts a catalog or capture owns last; private to
/// those owners, it drains them iteratively.
#[derive(Clone, Default)]
pub(crate) struct Contracts(pub(crate) Vec<Rc<SourceContract>>);

impl core::ops::Deref for Contracts {
    type Target = Vec<Rc<SourceContract>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl core::ops::DerefMut for Contracts {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl core::fmt::Debug for Contracts {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&self.0, f)
    }
}

impl Drop for Contracts {
    fn drop(&mut self) {
        typed::drain_contracts(core::mem::take(&mut self.0));
    }
}

/// A source contract held by a use.
///
/// A contract's defaults may hold uses of other contracts, so these links
/// chain across declarations. The last owner releases the contract
/// through the shared teardown worklist, so dropping any owner of the
/// chain uses constant stack. `SourceContract` itself keeps no `Drop`, so
/// its public fields can still be moved out.
#[derive(Clone, PartialEq, Eq)]
pub struct ContractLink(Option<Rc<SourceContract>>);

impl From<Rc<SourceContract>> for ContractLink {
    fn from(source: Rc<SourceContract>) -> Self {
        Self(Some(source))
    }
}

impl core::ops::Deref for ContractLink {
    type Target = SourceContract;
    fn deref(&self) -> &Self::Target {
        self.rc()
    }
}

impl ContractLink {
    /// The shared contract.
    ///
    /// # Panics
    ///
    /// Never: only teardown empties a link, and it drops the link at once.
    #[must_use]
    pub const fn rc(&self) -> &Rc<SourceContract> {
        self.0.as_ref().expect("only teardown empties a link")
    }

    /// Empties the link for teardown, so its own `Drop` does nothing.
    pub(crate) const fn take(&mut self) -> Option<Rc<SourceContract>> {
        self.0.take()
    }
}

impl core::fmt::Debug for ContractLink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Debug::fmt(&**self, f)
    }
}

impl Drop for ContractLink {
    fn drop(&mut self) {
        if let Some(source) = self.0.take() {
            if Rc::strong_count(&source) == 1 {
                typed::drain_contracts([source]);
            }
        }
    }
}

/// A checked source operation's location, including non-expression operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum UseSite {
    Callee(Span),
    Access(Span, usize),
    Pattern(Span),
    Cast(Span),
    Member(Span, usize),
    Default(Span, usize),
}
impl UseSite {
    pub(crate) const fn span(self) -> Span {
        match self {
            Self::Callee(s)
            | Self::Access(s, _)
            | Self::Pattern(s)
            | Self::Cast(s)
            | Self::Member(s, _)
            | Self::Default(s, _) => s,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedUse {
    pub node: usize,
    pub origin: Origin,
    pub site: UseSite,
    pub usage: ContractUse,
    pub callable: ir::Type,
    pub meanings: Vec<ir::Type>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedTarget {
    pub origin: Origin,
    pub site: Span,
    pub target: ir::Implementation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum BodyUse {
    Node(usize),
    Row(usize),
}

/// Where a body can use a contract. Potential dispatch/walker rows are not
/// unconditional requirements; their call block retains the actual MIR witnesses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Operation {
    Source {
        node: usize,
    },
    Call {
        block: usize,
    },
    SelectedRow {
        block: usize,
        dispatch: usize,
        row: usize,
        receiver: ir::Type,
        bindings: Vec<(usize, ir::Type)>,
    },
    DynamicRow {
        dispatch: usize,
        row: usize,
        block: usize,
    },
    WalkedRow {
        dispatch: usize,
        row: usize,
        block: usize,
    },
    ReceiverAdapter {
        dispatch: usize,
        row: usize,
    },
}
impl Operation {
    pub(crate) fn same(
        &self,
        other: &Self,
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<bool, RunBound> {
        let Some(meter) = meter else {
            return Ok(self == other);
        };
        meter.work(1)?;
        Ok(match (self, other) {
            (Self::Source { node: a }, Self::Source { node: b })
            | (Self::Call { block: a }, Self::Call { block: b }) => a == b,
            (
                Self::DynamicRow {
                    dispatch: left_dispatch,
                    row: left_row,
                    block: left_block,
                },
                Self::DynamicRow {
                    dispatch: right_dispatch,
                    row: right_row,
                    block: right_block,
                },
            )
            | (
                Self::WalkedRow {
                    dispatch: left_dispatch,
                    row: left_row,
                    block: left_block,
                },
                Self::WalkedRow {
                    dispatch: right_dispatch,
                    row: right_row,
                    block: right_block,
                },
            ) => {
                (left_dispatch, left_row, left_block)
                    == (right_dispatch, right_row, right_block)
            }
            (
                Self::ReceiverAdapter {
                    dispatch: left_dispatch,
                    row: left_row,
                },
                Self::ReceiverAdapter {
                    dispatch: right_dispatch,
                    row: right_row,
                },
            ) => (left_dispatch, left_row) == (right_dispatch, right_row),
            (
                Self::SelectedRow {
                    block: left_block,
                    dispatch: left_dispatch,
                    row: left_row,
                    receiver: left_receiver,
                    bindings: left_bindings,
                },
                Self::SelectedRow {
                    block: right_block,
                    dispatch: right_dispatch,
                    row: right_row,
                    receiver: right_receiver,
                    bindings: right_bindings,
                },
            ) => {
                if (left_block, left_dispatch, left_row)
                    != (right_block, right_dispatch, right_row)
                    || left_bindings.len() != right_bindings.len()
                {
                    return Ok(false);
                }
                if !crate::vm::admission::types_equal(
                    left_receiver,
                    right_receiver,
                    meter,
                )? {
                    return Ok(false);
                }
                meter.work(
                    u64::try_from(left_bindings.len())
                        .map_err(|_| RunBound::Work)?,
                )?;
                for ((left_key, left_ty), (right_key, right_ty)) in
                    left_bindings.iter().zip(right_bindings)
                {
                    if left_key != right_key
                        || !crate::vm::admission::types_equal(
                            left_ty, right_ty, meter,
                        )?
                    {
                        return Ok(false);
                    }
                }
                true
            }
            _ => false,
        })
    }
}

/// A use and its operation context within one compiled body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyOperation {
    pub usage: usize,
    pub operation: Operation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BodyRecord {
    pub reference: BodyUse,
    pub operation: Operation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedRow {
    pub dispatch: usize,
    pub row: usize,
    pub usage: ContractUse,
    pub callable: ir::Type,
    pub meanings: Vec<ir::Type>,
}

/// A frozen actual-use projection with its indexed parameter correspondence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub source: usize,
    pub origin: Origin,
    pub site: UseSite,
    pub callable: Type,
    pub meanings: Vec<Type>,
    pub receiver: Option<Type>,
    pub lowered_callable: ir::Type,
    pub lowered_meanings: Vec<ir::Type>,
}
/// A successful dynamic row's actual contract, separate from body reachability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub dispatch: usize,
    pub row: usize,
    pub usage: usize,
}

/// Immutable checked capture, owned independently of mutable shared IR tables.
/// No membership, transport, authority or safe-execution claim follows from it.
#[derive(Clone, Debug)]
pub struct Requirements {
    sources: Contracts,
    uses: Vec<Use>,
    bodies: Vec<Vec<usize>>,
    operations: Vec<Vec<BodyOperation>>,
    rows: Vec<Row>,
    row_identities: BTreeMap<(usize, usize), ir::DispatchRow>,
    /// Actual checked defaults/predicates already consumed by the checker.
    checked: Vec<typed::DeclaredExpression>,
}
impl Drop for Requirements {
    fn drop(&mut self) {
        use crate::value::resource::Forest;
        // Drain one owned subtree at a time, including quota-failure prefixes.
        for usage in &mut self.uses {
            producer::SourceTypes::drain(&mut usage.callable);
            drop(producer::SourceTypes(core::mem::take(&mut usage.meanings)));
            if let Some(receiver) = usage.receiver.take() {
                drop(producer::SourceTypes(alloc::vec![receiver]));
            }
            Forest::drain(&mut usage.lowered_callable);
            drop(Forest(core::mem::take(&mut usage.lowered_meanings)));
        }
        for operations in &mut self.operations {
            for record in operations {
                producer::drain_operation(&mut record.operation);
            }
        }
        for row in self.row_identities.values_mut() {
            producer::drain_row(row);
        }
        typed::drain_expressions(&mut self.checked);
    }
}
impl Requirements {
    fn new() -> Self {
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
        callable: &ir::Type,
        meanings: &[ir::Type],
        copier: Option<&producer::Copier>,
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
            let origin = copier.origin(origin)?;
            let mut lowered =
                crate::value::resource::Forest(copier.types(meanings)?);
            let mut callable =
                crate::vm::admission::copy_type(callable, &copier.meter)?;
            // Move the source roots only after every fallible IR copy succeeds.
            let usage = copier.contract_use(usage)?;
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
    #[allow(
        clippy::too_many_lines,
        reason = "one metered pass over checked uses, bodies and rows that fills one result"
    )]
    pub(crate) fn capture(
        tables: &ir::Tables,
        bodies: &[Vec<BodyRecord>],
        meter: Option<&Rc<RunMeter>>,
    ) -> Result<Self, RunBound> {
        let copier = meter.map(|meter| producer::Copier {
            meter: Rc::clone(meter),
        });
        if let Some(meter) = meter {
            meter.nodes(1)?;
            meter.edges(bodies.len())?;
            meter.edges(bodies.len())?;
            meter.edges(tables.host_checked.len())?;
            meter.nodes(tables.host_checked.len())?;
            for count in [
                bodies.len(),
                tables.host_checked.len(),
                tables.host_rows.len(),
            ] {
                meter
                    .work(u64::try_from(count).map_err(|_| RunBound::Work)?)?;
            }
        }
        let mut result = Self::new();
        result.bodies.resize_with(bodies.len(), Vec::new);
        result.operations.resize_with(bodies.len(), Vec::new);
        for checked in &tables.host_checked {
            result.checked.push(typed::DeclaredExpression {
                origin: match &copier {
                    Some(copier) => copier.origin(&checked.origin)?,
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
                            let usage = &tables.host_uses[index];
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
                            let row = &tables.host_rows[index];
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
        for (index, row) in tables.host_rows.iter().enumerate() {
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
                producer::drain_row(&mut replaced);
            }
            result.rows.push(Row {
                dispatch: row.dispatch,
                row: row.row,
                usage,
            });
        }
        Ok(result)
    }
    pub(crate) fn copied(
        &self,
        copier: &producer::Copier,
    ) -> Result<Self, RunError> {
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
            result.uses.push(copier.usage(usage, source)?);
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
                origin: copier.origin(&checked.origin)?,
                value: checked.value,
                resolved: Rc::clone(&checked.resolved),
                typed: Rc::clone(&checked.typed).into(),
            });
        }
        Ok(result)
    }

    pub(crate) fn joined(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &ir::Tables,
    ) -> Option<Rc<Self>> {
        Self::joined_using(kept, incoming, bodies, size, tables, None)
            .expect("ordinary requirement joining has no proof limit")
    }

    pub(crate) fn joined_bounded(
        kept: Option<&Self>,
        incoming: Option<&Self>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &ir::Tables,
        meter: Rc<RunMeter>,
    ) -> Result<Option<Rc<Self>>, RunError> {
        Self::joined_using(
            kept,
            incoming,
            bodies,
            size,
            tables,
            Some(&producer::Copier { meter }),
        )
    }

    #[allow(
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
        tables: &ir::Tables,
        copier: Option<&producer::Copier>,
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
                Some(copier) => copier.usage(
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
                            operation
                                .operation
                                .same(&operation.operation, Some(meter))?;
                        }
                        meter.work(
                            u64::try_from(result.bodies[*target].len())
                                .map_err(|_| meter.refuse(RunBound::Work))?,
                        )?;
                        for operation in &mut result.operations[*target] {
                            producer::drain_operation(&mut operation.operation);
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
                    producer::drain_row(&mut old);
                }
            }
            copier.meter.nodes(incoming.checked.len())?;
            copier.meter.edges(incoming.checked.len())?;
            for checked in &incoming.checked {
                result.checked.push(typed::DeclaredExpression {
                    origin: copier.origin(&checked.origin)?,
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
    pub(crate) fn retain_rows(&mut self, tables: &ir::Tables) {
        self.retain_rows_using(tables, None)
            .expect("ordinary row retention has no proof limit");
    }

    fn row_equal(
        left: &ir::DispatchRow,
        right: &ir::DispatchRow,
        meter: &Rc<RunMeter>,
    ) -> Result<bool, RunBound> {
        meter.work(1)?;
        if left.input_contract != right.input_contract
            || left.declared_arity != right.declared_arity
            || left.receiver_spot != right.receiver_spot
            || !crate::vm::admission::types_equal(&left.ty, &right.ty, meter)?
            || !crate::vm::admission::types_equal(
                &left.receiver,
                &right.receiver,
                meter,
            )?
        {
            return Ok(false);
        }
        match (&left.argument, &right.argument) {
            (Some(left), Some(right)) => {
                if !crate::vm::admission::types_equal(left, right, meter)? {
                    return Ok(false);
                }
            }
            (None, None) => (),
            _ => return Ok(false),
        }
        Ok(match (&left.target, &right.target) {
            (
                ir::Implementation::Field(left),
                ir::Implementation::Field(right),
            )
            | (
                ir::Implementation::Declared(left),
                ir::Implementation::Declared(right),
            ) => left == right,
            (
                ir::Implementation::Definition {
                    index: left,
                    meanings: a,
                },
                ir::Implementation::Definition {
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
                    if !crate::vm::admission::types_equal(a, b, meter)? {
                        return Ok(false);
                    }
                }
                true
            }
            (
                ir::Implementation::Derived { kind: left, ty: a },
                ir::Implementation::Derived { kind: right, ty: b },
            ) => {
                left == right && crate::vm::admission::types_equal(a, b, meter)?
            }
            _ => false,
        })
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one metered retain pass whose phases share the failure and liveness state"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn retain_rows_using(
        &mut self,
        tables: &ir::Tables,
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
                                producer::drain_row(identity);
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
                        match record
                            .operation
                            .same(&record.operation, Some(meter))
                        {
                            Ok(_) => {
                                producer::drain_operation(
                                    &mut record.operation,
                                );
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

    pub(crate) fn empty() -> Rc<Self> {
        Rc::new(Self::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn bounded_requirements_copy_preserves_original_generic_uses() {
        let mut declarations = crate::decl::Declarations::new();
        declarations.module("host", "pub echo: a -> a").unwrap();
        let mut session = producer::CheckedSession::new(
            declarations,
            crate::check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let crate::embed::Outcome::Done(report) = session.line(
            "use host\nleft = host.echo 7\nright = host.echo \"s\"\n(left, right)")
        else {panic!("original source check completes without a source file request");};
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        let executable = report.executable().unwrap();
        let original = executable.0.program.host_contracts.as_ref().unwrap();
        assert!(original.uses.len() >= 2);
        let tables = executable.0.program.tables.borrow();
        let prelude = crate::value::Prelude::new(&tables);
        for index in [prelude.integer.unwrap(), prelude.string.unwrap()] {
            assert!(original.uses.iter().any(|usage|
                original.sources[usage.source].member.name == "echo"
                && matches!(&usage.lowered_callable,
                    ir::Type::Function {parameter, result}
                    if **parameter == ir::Type::Meaning {index, arguments: Vec::new()}
                        && **result == ir::Type::Meaning {index, arguments: Vec::new()})),
                "both original concrete generic call instantiations are retained");
        }
        drop(tables);
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        let copied = original
            .copied(&producer::Copier {
                meter: Rc::clone(&meter),
            })
            .unwrap();
        assert_eq!(copied.uses, original.uses);
        assert_eq!(copied.bodies, original.bodies);
        assert_eq!(copied.operations, original.operations);
        assert_eq!(copied.rows, original.rows);
        assert_eq!(copied.row_identities, original.row_identities);
        assert_eq!(copied.sources.len(), original.sources.len());
        assert_eq!(copied.checked.len(), original.checked.len());
        for (left, right) in copied.checked.iter().zip(&original.checked) {
            assert_eq!(left.origin, right.origin);
            assert_eq!(left.value, right.value);
            assert!(Rc::ptr_eq(&left.resolved, &right.resolved));
            assert!(Rc::ptr_eq(&left.typed, &right.typed));
        }
        for (left, right) in copied.sources.iter().zip(original.sources.iter())
        {
            assert!(Rc::ptr_eq(left, right));
        }
        let bodies = (0..original.bodies.len())
            .map(|index| Some(index + original.bodies.len()))
            .collect::<Vec<_>>();
        let size = original.bodies.len() * 2;
        let tables = executable.0.program.tables.borrow();
        let joined_meter = Rc::new(RunMeter::new(RunLimits::default()));
        let joined = Requirements::joined_bounded(
            Some(original),
            Some(original),
            &bodies,
            size,
            &tables,
            Rc::clone(&joined_meter),
        )
        .unwrap()
        .unwrap();
        let ordinary = Requirements::joined(
            Some(original),
            Some(original),
            &bodies,
            size,
            &tables,
        )
        .unwrap();
        assert_eq!(joined.uses, ordinary.uses);
        assert_eq!(joined.bodies, ordinary.bodies);
        assert_eq!(joined.operations, ordinary.operations);
        assert_eq!(joined.rows, ordinary.rows);
        assert_eq!(joined.row_identities, ordinary.row_identities);
        assert_eq!(joined.uses.len(), original.uses.len() * 2);
        for (own, target) in bodies.iter().enumerate() {
            let target = target.unwrap();
            assert_eq!(
                joined.bodies[target],
                original.bodies[own]
                    .iter()
                    .map(|index| index + original.uses.len())
                    .collect::<Vec<_>>()
            );
            for (new, old) in joined.operations[target]
                .iter()
                .zip(&original.operations[own])
            {
                assert_eq!(new.usage, old.usage + original.uses.len());
                assert_eq!(new.operation, old.operation);
            }
        }
        let joined_used = joined_meter.charges();
        let joined_exact = RunLimits {
            nodes: joined_used.nodes,
            edges: joined_used.edges,
            members: joined_used.members,
            work: joined_used.work,
        };
        Requirements::joined_bounded(
            Some(original),
            Some(original),
            &bodies,
            size,
            &tables,
            Rc::new(RunMeter::new(joined_exact)),
        )
        .unwrap();
        for (bound, amount) in [
            (RunBound::Nodes, joined_used.nodes as u64),
            (RunBound::Edges, joined_used.edges as u64),
            (RunBound::Work, joined_used.work),
        ] {
            assert!(amount > 0);
            for remaining in [0, amount - 1] {
                let mut limits = joined_exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Work => limits.work = remaining,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(Requirements::joined_bounded(Some(original), Some(original),
                    &bodies, size, &tables, Rc::new(RunMeter::new(limits))),
                    Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
                );
                assert_eq!(original.uses, copied.uses);
            }
        }
        assert!(matches!(
            Requirements::joined_bounded(
                Some(original),
                Some(original),
                &bodies,
                original.bodies.len() - 1,
                &tables,
                Rc::new(RunMeter::new(RunLimits::default()))
            ),
            Err(RunError::InvalidReference { .. })
        ));
        drop(tables);
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        original
            .copied(&producer::Copier {
                meter: Rc::new(RunMeter::new(exact)),
            })
            .unwrap();
        for (bound, amount) in [
            (RunBound::Nodes, used.nodes as u64),
            (RunBound::Edges, used.edges as u64),
            (RunBound::Work, used.work),
        ] {
            assert!(amount > 0);
            for remaining in [0, amount - 1] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Work => limits.work = remaining,
                    RunBound::Members => unreachable!(),
                }
                assert!(matches!(original.copied(&producer::Copier {
                    meter: Rc::new(RunMeter::new(limits))}),
                    Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound));
            }
        }
        assert_eq!(original.uses, copied.uses);
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one end-to-end test scenario")]
    fn changed_row_target_invalidates_every_row_context() {
        let old = ir::DispatchRow {
            input_contract: None,
            ty: ir::Type::Function {
                parameter: alloc::boxed::Box::new(ir::Type::Parameter(7)),
                result: alloc::boxed::Box::new(ir::Type::Tuple(vec![
                    ir::Type::Unit,
                ])),
            },
            declared_arity: Some(0),
            receiver: ir::Type::Unit,
            receiver_spot: None,
            argument: None,
            target: ir::Implementation::Declared(0),
        };
        let mut tables = ir::Tables::default();
        tables.dispatch.push(ir::Dispatch {
            label: "same label and row slot".into(),
            rows: vec![old.clone()],
        });
        let mut captured = Requirements::new();
        captured.row_identities.insert((0, 0), old);
        captured.rows.push(Row {
            dispatch: 0,
            row: 0,
            usage: 1,
        });
        captured.bodies.push(vec![0, 1]);
        captured.operations.push(vec![
            BodyOperation {
                usage: 0,
                operation: Operation::Source { node: 0 },
            },
            BodyOperation {
                usage: 0,
                operation: Operation::Call { block: 0 },
            },
            BodyOperation {
                usage: 1,
                operation: Operation::SelectedRow {
                    block: 0,
                    dispatch: 0,
                    row: 0,
                    receiver: ir::Type::Tuple(vec![ir::Type::Parameter(7)]),
                    bindings: vec![(
                        7,
                        ir::Type::Function {
                            parameter: alloc::boxed::Box::new(ir::Type::Unit),
                            result: alloc::boxed::Box::new(ir::Type::Unit),
                        },
                    )],
                },
            },
            BodyOperation {
                usage: 1,
                operation: Operation::DynamicRow {
                    block: 0,
                    dispatch: 0,
                    row: 0,
                },
            },
            BodyOperation {
                usage: 1,
                operation: Operation::WalkedRow {
                    block: 0,
                    dispatch: 0,
                    row: 0,
                },
            },
            BodyOperation {
                usage: 1,
                operation: Operation::ReceiverAdapter {
                    dispatch: 0,
                    row: 0,
                },
            },
        ]);
        let fixed = captured.operations[0][..2].to_vec();
        captured.retain_rows(&tables);
        assert_eq!(
            captured.operations[0].len(),
            6,
            "live target retains contexts"
        );
        let copier = producer::Copier {
            meter: Rc::new(RunMeter::new(RunLimits::default())),
        };
        let original = captured.copied(&copier).unwrap();
        let mut preserved = original.copied(&copier).unwrap();
        preserved
            .retain_rows_using(
                &tables,
                Some(&Rc::new(RunMeter::new(RunLimits::default()))),
            )
            .unwrap();
        assert_eq!(preserved.rows, original.rows);
        assert_eq!(preserved.row_identities, original.row_identities);
        assert_eq!(preserved.operations, original.operations);
        assert_eq!(preserved.body_operations(0).unwrap().len(), 6);
        assert_eq!(original.rows.len(), 1);
        tables.dispatch[0].rows[0].target = ir::Implementation::Declared(1);
        captured.retain_rows(&tables);
        assert!(captured.rows().is_empty());
        assert_eq!(captured.body_operations(0).unwrap(), fixed);
        assert_eq!(captured.body_uses(0).unwrap(), [0]);

        let mut bounded = original.copied(&copier).unwrap();
        let meter = Rc::new(RunMeter::new(RunLimits::default()));
        bounded.retain_rows_using(&tables, Some(&meter)).unwrap();
        assert!(bounded.rows().is_empty());
        assert_eq!(bounded.body_operations(0).unwrap(), fixed);
        assert_eq!(bounded.body_uses(0).unwrap(), [0]);
        let used = meter.charges();
        let exact = RunLimits {
            nodes: used.nodes,
            edges: used.edges,
            members: used.members,
            work: used.work,
        };
        original
            .copied(&copier)
            .unwrap()
            .retain_rows_using(&tables, Some(&Rc::new(RunMeter::new(exact))))
            .unwrap();
        for (bound, amount) in [
            (RunBound::Nodes, used.nodes as u64),
            (RunBound::Edges, used.edges as u64),
            (RunBound::Work, used.work),
        ] {
            assert!(amount > 0);
            for remaining in [0, amount - 1] {
                let mut limits = exact;
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Edges => {
                        limits.edges = usize::try_from(remaining).unwrap();
                    }
                    RunBound::Work => limits.work = remaining,
                    RunBound::Members => unreachable!(),
                }
                assert!(
                    matches!(original.copied(&copier).unwrap().retain_rows_using(
                    &tables, Some(&Rc::new(RunMeter::new(limits)))),
                    Err(RunError::LimitExceeded {bound: actual, ..}) if actual == bound)
                );
                assert_eq!(original.rows.len(), 1);
                assert_eq!(original.operations[0].len(), 6);
            }
        }
    }
}
