//! Lowering the typed tree to the checked tree.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::ast;
use fipe_base::{meter, token};
use fipe_hir::hir;
#[cfg(test)]
use fipe_lex::lex;
#[cfg(test)]
use fipe_parse::parse;
use fipe_semantic::{decl, infer, limits, resolve, typed, types};

#[doc(hidden)]
pub mod lowering;
