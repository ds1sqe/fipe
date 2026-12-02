use crate::hir::{self, owned::Forest};
use crate::meter::{RunBound, RunError, RunMeter};
use alloc::{boxed::Box, rc::Rc, vec::Vec};
use core::{any::Any, fmt};

pub trait HostSide: Any + fmt::Debug {
    fn fork(&self) -> Box<dyn HostSide>;
    fn same(&self, other: Option<&dyn HostSide>) -> bool;
    fn data(&self) -> &dyn Any;
    fn data_mut(&mut self) -> &mut dyn Any;
    fn copied(
        &self,
        meter: &Rc<RunMeter>,
    ) -> Result<Box<dyn HostSide>, RunBound>;
    fn record_contract_target(
        &self,
        node: usize,
        target: &hir::Implementation,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound>;
    fn record_dispatch_contracts(
        &self,
        member: usize,
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound>;
    fn record_walked_contracts(
        &self,
        tables: &hir::Tables,
        labels: &[&str],
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound>;
    fn record_contract_row(
        &self,
        dispatch: usize,
        row: usize,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound>;
}

#[derive(Default)]
pub struct HostSlot(Option<Box<dyn HostSide>>);

impl HostSlot {
    pub fn new(side: Box<dyn HostSide>) -> Self {
        Self(Some(side))
    }

    pub fn data(&self) -> Option<&dyn Any> {
        self.0.as_deref().map(HostSide::data)
    }

    pub fn data_mut(&mut self) -> Option<&mut dyn Any> {
        self.0.as_deref_mut().map(HostSide::data_mut)
    }

    pub fn copied(&self, meter: &Rc<RunMeter>) -> Result<Self, RunBound> {
        let Some(side) = &self.0 else {
            meter.nodes(0)?;
            meter.edges(0)?;
            return Ok(Self::default());
        };
        Ok(Self::new(side.copied(meter)?))
    }

    pub fn record_contract_target(
        &self,
        node: usize,
        target: &hir::Implementation,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        self.0.as_ref().map_or(Ok(()), |side| {
            side.record_contract_target(
                node, target, operation, host_uses, meter, charge,
            )
        })
    }

    pub fn record_dispatch_contracts(
        &self,
        member: usize,
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        self.0.as_ref().map_or(Ok(()), |side| {
            side.record_dispatch_contracts(
                member, block, host_uses, meter, charge,
            )
        })
    }

    pub fn record_walked_contracts(
        &self,
        tables: &hir::Tables,
        labels: &[&str],
        block: usize,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        self.0.as_ref().map_or(Ok(()), |side| {
            side.record_walked_contracts(
                tables, labels, block, host_uses, meter, charge,
            )
        })
    }

    pub fn record_contract_row(
        &self,
        dispatch: usize,
        row: usize,
        operation: &Operation,
        host_uses: &mut Vec<BodyRecord>,
        meter: Option<&Rc<RunMeter>>,
        charge: &mut dyn FnMut(usize, usize, u64) -> Result<(), RunBound>,
    ) -> Result<(), RunBound> {
        self.0.as_ref().map_or(Ok(()), |side| {
            side.record_contract_row(
                dispatch, row, operation, host_uses, meter, charge,
            )
        })
    }
}

impl Clone for HostSlot {
    fn clone(&self) -> Self {
        Self(self.0.as_ref().map(|side| side.fork()))
    }
}

impl PartialEq for HostSlot {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(side), other) => side.same(other.as_deref()),
            (None, Some(side)) => side.same(None),
            (None, None) => true,
        }
    }
}
impl Eq for HostSlot {}

impl fmt::Debug for HostSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Some(side) if !side.same(None) => fmt::Debug::fmt(side, f),
            _ => f.write_str("HostSlot(empty)"),
        }
    }
}

/// Checked host operations and their lowered witnesses for a program's bodies.
///
/// ```
/// use fipe::{check, decl::Declarations, lex::lex, parse::parse};
///
/// let mut declarations = Declarations::new();
/// declarations.module("host", "pub echo: Integer -> Integer").unwrap();
/// let module = parse(lex("use host\nhost.echo 7")).unwrap();
/// let unit = check::check(&module, &declarations, &[], check::Options::default()).unwrap();
/// let program = check::program(&unit);
/// let contracts = program.host_contracts.as_deref().unwrap();
/// assert!(!contracts.body_operations(program.main).unwrap().is_empty());
/// ```
pub trait HostContracts: core::any::Any + core::fmt::Debug {
    /// Selected and potential host operations within a body.
    fn body_operations(&self, body: usize) -> Option<&[BodyOperation]>;
    /// Lowered witness types for one host use.
    fn lowered_meanings(&self, usage: usize) -> Option<&[hir::Type]>;
    /// Join the incoming contracts using their bodies' destination indices.
    fn joined(
        &self,
        incoming: Option<&dyn HostContracts>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
    ) -> Option<Rc<dyn HostContracts>>;
    /// Join contracts under the caller's run meter.
    ///
    /// # Errors
    ///
    /// Returns the first failed quota or invalid reference in the join.
    fn joined_bounded(
        &self,
        incoming: Option<&dyn HostContracts>,
        bodies: &[Option<usize>],
        size: usize,
        tables: &hir::Tables,
        meter: Rc<RunMeter>,
    ) -> Result<Option<Rc<dyn HostContracts>>, RunError>;
    /// Keep the rows still present in the tables after withdrawal.
    fn retain_rows(
        self: Rc<Self>,
        tables: &hir::Tables,
    ) -> Rc<dyn HostContracts>;
    /// Create an empty destination for a fresh join.
    fn empty(&self) -> Rc<dyn HostContracts>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum BodyUse {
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
        receiver: hir::Type,
        bindings: Vec<(usize, hir::Type)>,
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

/// A use and its operation context within one compiled body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyOperation {
    pub usage: usize,
    pub operation: Operation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyRecord {
    pub reference: BodyUse,
    pub operation: Operation,
}

/// A successful dynamic row's actual contract, separate from body reachability.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub dispatch: usize,
    pub row: usize,
    pub usage: usize,
}

pub fn drain_operation(operation: &mut Operation) {
    if let Operation::SelectedRow {
        receiver, bindings, ..
    } = operation
    {
        Forest::drain(receiver);
        for (_, ty) in bindings.drain(..) {
            drop(Forest(alloc::vec![ty]));
        }
    }
}
