//! Facade over the four Fipe program crates.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub use fipe_embed::embed;
pub use fipe_hir::hir;
pub use fipe_mir::mir;
pub use fipe_value::value;
