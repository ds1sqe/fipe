//! Run results and the data an embedder exchanges.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::token;
use fipe_hir::hir;
use fipe_mir::mir;
use fipe_value::value;

pub mod embed;
