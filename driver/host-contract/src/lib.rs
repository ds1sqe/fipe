//! An offer pairs a checked declaration with a handler and specifies the
//! transport for its reply. A host groups its offers for admission and
//! dispatch. Each handler receives a [`HostCall`](offers::HostCall).
//! The dispatched reply carries the call's identity. Admission, checking
//! and the virtual machine live in other crates.
//!
//! This example builds a greeting offer and adds it to the host's offers.
//!
//! ```
//! use fipe_base::meter::{declarations::Limits, OfferLimits};
//! use fipe_host_contract::{
//!     offers::{Offer, Offers, Transport},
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
//! let offer = Offer::new(greet, Transport::Value, |_: &mut (), call| {
//!     call.arguments()[0].clone()
//! });
//! assert!(Offers::new(
//!     checked_declarations, vec![offer], OfferLimits::default()
//! ).is_ok());
//! ```
//!
//! The [`declarations`] module holds the standard library's time, io and
//! environment effect declarations.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::meter::declarations::Limits;
use fipe_base::meter::{OfferLimits, RunError};
use fipe_base::{meter, token};
use fipe_hir::hir;
use fipe_semantic::{infer, resolve, types};
use fipe_value::value;

pub mod declarations;
pub mod function;
pub mod offers;

/// The declaration an offer serves, selected from [`CheckedDeclarations`].
pub use fipe_semantic::infer::catalog::CheckedDeclaration;
/// The checked declarations used to validate the host's offers.
pub use fipe_semantic::infer::catalog::CheckedDeclarations;
