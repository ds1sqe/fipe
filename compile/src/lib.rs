//! Compilation from the checked tree to MIR bodies.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::{meter, token};
use fipe_hir::hir;
use fipe_mir::mir;
use fipe_value::value;

pub mod compile;
