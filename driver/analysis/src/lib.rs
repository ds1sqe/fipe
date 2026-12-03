//! Analysis of Fipe source.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::{ast, documentation};
use fipe_base::token;
use fipe_check::check;
#[cfg(test)]
use fipe_semantic::types;
use fipe_semantic::{decl, infer, resolve, typed};
use fipe_value::value;

pub mod analysis;
