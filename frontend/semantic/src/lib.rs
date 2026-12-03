//! Declarations, resolution, types, typing, limits, and inference.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::{ast, documentation};
use fipe_base::{codec, meter, token};
use fipe_hir::hir;
use fipe_lex::lex;
use fipe_parse::parse;

pub mod decl;
#[doc(hidden)]
pub mod frame;
pub mod infer;
pub mod limits;
pub mod resolve;
pub mod typed;
pub mod types;
