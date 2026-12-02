use crate::hir::{self, owned::Forest};
use alloc::vec::Vec;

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
