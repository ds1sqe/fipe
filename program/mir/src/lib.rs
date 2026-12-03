//! Mid-level intermediate representation of program bodies.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::{codec, meter};
use fipe_hir::hir;
use fipe_value::value;

pub mod mir;
