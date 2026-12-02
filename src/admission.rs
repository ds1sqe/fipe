//! Immutable source Host-contract capture. This is metadata, not admission proof.

pub(crate) mod cache;
mod graph;
mod input;
mod interface;
pub(crate) mod machine;
pub(crate) mod producer;
mod profile;
mod runtime;
pub(crate) mod transfer;
pub use crate::capture::{Requirements, Use};
pub use crate::hir::host::{BodyOperation, Operation, Row};
pub use crate::infer::catalog::{Interface, ProviderMember};
pub use crate::meter::interface::{Bound, Error, Limits};
pub use crate::meter::transfer::{
    TransferBound, TransferCharges, TransferError, TransferLimits,
};
pub use crate::meter::{
    Charges, Locator, PrepareError, ProducerLimits, ProfileLimits, RunBound,
    RunError, RunLimits,
};
pub use cache::Store;
pub use input::{AcquireError, InputDescriptor};
pub use interface::check_cached;
pub use producer::{
    CheckedAccepted, CheckedReport, CheckedSession, CheckedWithdrawal,
    Executable,
};
pub use profile::{CallId, Dispatched, Entry, Invocation, Profile, Transport};
pub use runtime::{CheckedMachine, ExternalCall, RunView};
pub use transfer::{ImportFailure, TransferPacket, TransferRoot};

pub use crate::typed::contract::{
    ContractLink, ContractUse, Member, Named, Place, SourceContract,
    SourceExpression, UseSite,
};

#[cfg(test)]
mod capture_requirements_tests;
#[cfg(test)]
mod infer_interface_startup_charge_tests;
#[cfg(test)]
mod resolve_transfer_resolved_tests;
#[cfg(test)]
mod typed_binding_transfer_head_tests;
#[cfg(test)]
mod vm_merge_tests;
