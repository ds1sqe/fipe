//! Host requirements of a checked unit.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::ast;
use fipe_base::{meter, token};
use fipe_hir::hir;
use fipe_semantic::{resolve, typed, types};
use fipe_value::value;

#[doc(hidden)]
pub mod capture;
