//! Mid-level intermediate representation of program bodies.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::{codec, meter};
use fipe_hir::hir;
use fipe_value::value;

/// Catalogue items for native backends that take MIR as their input.
///
/// ```
/// use fipe_mir::{nat, Entry, Kind};
/// let entry: &Entry = &nat::DUPLICATE_SYMBOL;
/// assert_eq!(entry.kind, Kind::Name);
/// ```
pub use fipe_base::error::{nat, Entry, Kind};

pub mod mir;
