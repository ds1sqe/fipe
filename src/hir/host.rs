use crate::hir::{self, owned::Forest};
use crate::meter::{RunError, RunMeter};
use alloc::{rc::Rc, vec::Vec};

/// Checked host operations and their lowered witnesses for a program's bodies.
///
/// ```
/// use fipe::{check, compile, decl::Declarations, lex::lex, parse::parse};
///
/// let mut declarations = Declarations::new();
/// declarations.module("host", "pub echo: Integer -> Integer").unwrap();
/// let module = parse(lex("use host\nhost.echo 7")).unwrap();
/// let unit = check::check(&module, &declarations, &[], check::Options::default()).unwrap();
/// let program = compile::compile(&unit);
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
