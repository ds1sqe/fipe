mod codec;
pub mod copier;
mod requirements;
pub mod resources;

use crate::hir::host::{HostSlot, Operation};
use crate::meter::{RunBound, RunMeter};
use crate::typed::contract::host::HostTables;
use crate::typed::contract::{Contracts, UseSite};
use crate::{hir, resolve::Origin, typed, types::Type, value::typework};
use alloc::{collections::BTreeMap, rc::Rc, vec::Vec};

#[derive(Clone, Debug, Default)]
pub struct Host(pub HostTables);

impl Host {
    pub fn into_slot(self) -> HostSlot {
        HostSlot::new(alloc::boxed::Box::new(self))
    }
}

pub fn requirements(
    tables: &hir::Tables,
    bodies: &[Vec<hir::host::BodyRecord>],
    meter: Option<&Rc<RunMeter>>,
) -> Result<Rc<dyn hir::HostContracts>, RunBound> {
    Ok(Rc::new(Requirements::capture(tables, bodies, meter)?))
}

pub fn same(
    operation: &Operation,
    other: &Operation,
    meter: Option<&Rc<RunMeter>>,
) -> Result<bool, RunBound> {
    let Some(meter) = meter else {
        return Ok(operation == other);
    };
    meter.work(1)?;
    Ok(match (operation, other) {
        (Operation::Source { node: a }, Operation::Source { node: b })
        | (Operation::Call { block: a }, Operation::Call { block: b }) => {
            a == b
        }
        (
            Operation::DynamicRow {
                dispatch: left_dispatch,
                row: left_row,
                block: left_block,
            },
            Operation::DynamicRow {
                dispatch: right_dispatch,
                row: right_row,
                block: right_block,
            },
        )
        | (
            Operation::WalkedRow {
                dispatch: left_dispatch,
                row: left_row,
                block: left_block,
            },
            Operation::WalkedRow {
                dispatch: right_dispatch,
                row: right_row,
                block: right_block,
            },
        ) => {
            (left_dispatch, left_row, left_block)
                == (right_dispatch, right_row, right_block)
        }
        (
            Operation::ReceiverAdapter {
                dispatch: left_dispatch,
                row: left_row,
            },
            Operation::ReceiverAdapter {
                dispatch: right_dispatch,
                row: right_row,
            },
        ) => (left_dispatch, left_row) == (right_dispatch, right_row),
        (
            Operation::SelectedRow {
                block: left_block,
                dispatch: left_dispatch,
                row: left_row,
                receiver: left_receiver,
                bindings: left_bindings,
            },
            Operation::SelectedRow {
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
            if !typework::types_equal(left_receiver, right_receiver, meter)? {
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

/// Immutable checked capture, owned independently of mutable shared IR tables.
/// No membership, transport, authority or safe-execution claim follows from it.
#[derive(Clone, Debug)]
pub struct Requirements {
    pub(crate) sources: Contracts,
    pub(crate) uses: Vec<Use>,
    pub(crate) bodies: Vec<Vec<usize>>,
    pub(crate) operations: Vec<Vec<hir::host::BodyOperation>>,
    pub(crate) rows: Vec<hir::host::Row>,
    pub(crate) row_identities: BTreeMap<(usize, usize), hir::DispatchRow>,
    /// Actual checked defaults/predicates already consumed by the checker.
    pub(crate) checked: Vec<typed::DeclaredExpression>,
}
