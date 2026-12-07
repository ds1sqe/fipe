//! Queries use original declarations and disposable inference/cache state.
mod check;
mod code;
mod compatible;
mod contract;
mod cost;
mod decisions;
mod preflight;
mod probe;
mod projection;
mod projector;
mod sources;
mod syntax;
mod validate;
mod work;
mod written;

pub use check::{check, check_context_bounded};
pub use compatible::{compatible, compatible_builtin_type, corresponding};
pub use preflight::{copy_files_without, preflight_declarations};
pub use projection::Projection;

use super::{contracts, count, files, last, lower, prelude, Slot};
#[cfg(test)]
use crate::{
    ast::{self, ExprId, ExprKind, PatternKind, TypeKind},
    decl::Declarations,
    meter::interface::{InterfaceMeter, Limits},
    resolve::{sources::SourceContext, Resolved, Target},
    typed::contract::{SourceContract, SourceExpression},
    types::Type,
};
use crate::{meter::interface::Error, token::Span};
#[cfg(test)]
use alloc::{rc::Rc, string::String, vec, vec::Vec};
#[cfg(test)]
use check::check_with;
#[cfg(test)]
use probe::Probes;
#[cfg(test)]
use projection::Atoms;
#[cfg(test)]
use projector::Projector;
#[cfg(test)]
use written::{binding_named, code_scope};

#[cfg(test)]
#[path = "interface_transfer_projection_tests.rs"]
mod transfer_projection_tests;

const fn invalid(module: usize, site: Span) -> Error {
    Error::InvalidContract { module, site }
}

#[cfg(test)]
#[path = "interface_interface_projection_tests.rs"]
mod interface_projection_tests;

#[cfg(test)]
#[path = "interface_name_preflight_tests.rs"]
mod name_preflight_tests;

#[cfg(test)]
#[path = "interface_intrinsic_catalog_tests.rs"]
mod intrinsic_catalog_tests;

#[cfg(test)]
#[path = "interface_probe_memo_tests.rs"]
mod probe_memo_tests;

#[cfg(test)]
#[path = "interface_resolution_memo_tests.rs"]
mod resolution_memo_tests;
