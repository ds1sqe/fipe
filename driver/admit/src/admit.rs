//! Capture immutable source metadata for host calls before admission.

pub(crate) mod cache;
mod checked_declarations;
mod graph;
mod input;
pub(crate) mod machine;
pub(crate) mod producer;
use fipe_host_contract::offers;
mod runtime;
pub(crate) mod transfer;
pub use crate::capture::{Requirements, Use};
pub use crate::hir::host::{BodyOperation, Operation, Row};
pub use crate::infer::catalog::{CheckedDeclaration, CheckedDeclarations};
pub use crate::meter::declarations::{Bound, Error, Limits};
pub use crate::meter::transfer::{
    TransferBound, TransferCharges, TransferError, TransferLimits,
};
pub use crate::meter::{
    Charges, Locator, OfferLimits, PrepareError, ProducerLimits, RunBound,
    RunError, RunLimits,
};
pub use cache::Store;
pub use checked_declarations::check_cached;
pub use fipe_host_contract::function::{
    HandlerMismatch, HostFunction, HostValue,
};
pub use input::{AcquireError, InputDescriptor};
pub use offers::{CallId, Dispatched, HostCall, Offer, Offers, Transport};
pub use producer::{
    CheckedAccepted, CheckedReport, CheckedSession, CheckedWithdrawal,
    Executable, Scripts, SessionCheckpoint,
};
pub use runtime::{
    Admitted, CheckedMachine, Checkpoint, ExternalCall, RunView,
};
pub use transfer::{ImportFailure, TransferPacket, TransferRoot};

pub use crate::typed::contract::{
    ContractLink, ContractUse, Member, Named, Place, SourceContract,
    SourceExpression, UseSite,
};

#[cfg(test)]
mod capture_requirements_tests;
#[cfg(test)]
mod resolve_transfer_resolved_tests;
#[cfg(test)]
mod typed_binding_transfer_head_tests;
#[cfg(test)]
mod vm_merge_tests;
