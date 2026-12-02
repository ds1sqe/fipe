mod codec;
pub mod copier;
mod requirements;

use crate::meter::{RunBound, RunMeter};
use crate::typed::contract::{Contracts, UseSite};
use crate::{hir, resolve::Origin, typed, types::Type, value::typework};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};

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
                if !typework::types_equal(left_receiver, right_receiver, meter)?
                {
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
                        || !typework::types_equal(left_ty, right_ty, meter)?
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
pub struct BodyRecord {
    pub reference: BodyUse,
    pub operation: Operation,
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
    pub lowered_callable: hir::Type,
    pub lowered_meanings: Vec<hir::Type>,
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
    pub(crate) sources: Contracts,
    pub(crate) uses: Vec<Use>,
    pub(crate) bodies: Vec<Vec<usize>>,
    pub(crate) operations: Vec<Vec<BodyOperation>>,
    pub(crate) rows: Vec<Row>,
    pub(crate) row_identities: BTreeMap<(usize, usize), hir::DispatchRow>,
    /// Actual checked defaults/predicates already consumed by the checker.
    pub(crate) checked: Vec<typed::DeclaredExpression>,
}
