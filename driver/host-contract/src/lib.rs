//! A host provider offers an entry, groups its entries in a profile, and receives
//! an invocation. A dispatched reply carries the call's identity, and the entry
//! specifies the reply's transport. Admission, the checker and the virtual
//! machine live in other crates.
//!
//! This example builds a profile for a greeting provider.
//!
//! ```
//! use fipe_base::meter::{interface::Limits, ProfileLimits};
//! use fipe_host_contract::{
//!     profile::{Entry, Profile, Transport},
//!     CheckedDeclaration, CheckedDeclarations,
//! };
//! use fipe_semantic::decl::Declarations;
//!
//! let mut declarations = Declarations::new();
//! declarations
//!     .module("app.greetings", "## Greet a name.\npub greet: String -> String")
//!     .unwrap();
//! let checked_declarations =
//!     CheckedDeclarations::check(&declarations, &[], Limits::default()).unwrap();
//! let selector = checked_declarations.members().iter()
//!     .position(|source| source.member.name == "greet").unwrap();
//! let greet: CheckedDeclaration =
//!     checked_declarations.declaration(selector).unwrap();
//! let entry = Entry::new(greet, Transport::Value, |_: &mut (), call| {
//!     call.arguments()[0].clone()
//! });
//! assert!(Profile::new(
//!     checked_declarations, vec![entry], ProfileLimits::default()
//! ).is_ok());
//! ```
//!
//! The [`declarations`] module holds the standard library's time, io and
//! environment effect declarations.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::meter::interface::Limits;
use fipe_base::meter::{ProfileLimits, RunError};
use fipe_base::{meter, token};
use fipe_hir::hir;
use fipe_semantic::{infer, resolve};
use fipe_value::value;

pub mod declarations;
pub mod profile;

/// The external declaration an entry serves, selected from [`CheckedDeclarations`].
pub use fipe_semantic::infer::catalog::CheckedDeclaration;
/// The checked declarations a profile is built against.
pub use fipe_semantic::infer::catalog::CheckedDeclarations;
