//! Fipe execution sessions.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::{ast, documentation};
use fipe_base::{meter, token};
use fipe_capture::capture;
use fipe_check::check;
#[cfg(test)]
use fipe_compile::compile;
use fipe_embed::embed;
use fipe_hir::hir;
use fipe_lex::lex;
use fipe_library::library;
use fipe_lowering::lowering;
#[cfg(test)]
use fipe_mir::mir;
use fipe_parse::parse;
use fipe_semantic::{decl, frame, infer, resolve, typed, types};
use fipe_value::value;
#[cfg(test)]
use fipe_vm::vm;

pub mod session;
