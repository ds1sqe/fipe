//! Checking and compiling Fipe programs.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::ast;
use fipe_base::{meter, token};
use fipe_capture::capture;
use fipe_compile::compile;
use fipe_embed::embed;
use fipe_hir::hir;
#[cfg(test)]
use fipe_lex::lex;
use fipe_lowering::lowering;
use fipe_mir::mir;
#[cfg(test)]
use fipe_parse::parse;
#[cfg(test)]
use fipe_semantic::types;
use fipe_semantic::{decl, frame, infer, resolve, typed};
use fipe_value::value;
use fipe_vm::vm;

pub mod check;
