//! Admission of checked Fipe programs.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::{ast, documentation};
use fipe_base::{codec, meter, token};
use fipe_capture::capture;
use fipe_check::check;
use fipe_compile::compile;
use fipe_embed::embed;
use fipe_hir::hir;
use fipe_lex::lex;
use fipe_library::library;
use fipe_lowering::lowering;
use fipe_mir::mir;
use fipe_parse::parse;
use fipe_semantic::{decl, infer, resolve, typed, types};
use fipe_session::session;
use fipe_value::value;
use fipe_vm::vm;

pub mod admission;
