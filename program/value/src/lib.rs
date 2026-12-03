//! Runtime values and their metered type work.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_base::{codec, meter, token};
use fipe_hir::hir;

pub mod value;
