//! Queries use original declarations and disposable inference/cache state.
//!
//! ```
//! use fipe_base::meter::declarations::{Bound, Error, Limits};
//! use fipe_semantic::{decl::Declarations, infer::declarations::check};
//! let mut declarations = Declarations::new();
//! declarations.module("host", "pub f: (value: Integer) -> Integer").unwrap();
//! let checked = check(&declarations, &[], Limits::default()).unwrap();
//! assert_eq!(checked.members().len(), 1);
//! let small = Limits { modules: 0, ..Limits::default() };
//! assert_eq!(
//!     check(&declarations, &[], small).unwrap_err(),
//!     Error::LimitExceeded { bound: Bound::Modules },
//! );
//! ```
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
#[cfg(test)]
mod reach;
mod sources;
mod syntax;
mod validate;
mod work;
mod written;

pub use check::{check, check_context_bounded};
pub use compatible::{compatible, compatible_builtin_type, corresponding};
pub use preflight::{copy_files_without, preflight_declarations};
pub use projection::Projection;
#[cfg(test)]
pub(crate) use reach::{Reach, Subject};

#[cfg(test)]
use crate::{
    ast::{self, ExprId, ExprKind, PatternKind, TypeKind},
    decl::Declarations,
    meter::declarations::{DeclarationMeter, Limits},
    resolve::{sources::SourceContext, Resolved, Target},
    typed::contract::{SourceContract, SourceExpression},
    types::Type,
};
use crate::{meter::declarations::Error, token::Span};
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
#[path = "declarations_transfer_projection_tests.rs"]
mod transfer_projection_tests;

const fn invalid(module: usize, site: Span) -> Error {
    Error::InvalidContract { module, site }
}

#[cfg(test)]
#[path = "declarations_projection_tests.rs"]
mod projection_tests;

#[cfg(test)]
#[path = "declarations_name_preflight_tests.rs"]
mod name_preflight_tests;

#[cfg(test)]
#[path = "declarations_intrinsic_catalog_tests.rs"]
mod intrinsic_catalog_tests;

#[cfg(test)]
#[path = "declarations_probe_memo_tests.rs"]
mod probe_memo_tests;

#[cfg(test)]
#[path = "declarations_resolution_memo_tests.rs"]
mod resolution_memo_tests;

#[cfg(test)]
#[path = "declarations_reach_tests.rs"]
mod reach_tests;
