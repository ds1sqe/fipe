#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

extern crate alloc;

pub mod admission;
pub use fipe_analysis::analysis;
pub use fipe_ast::ast;
pub use fipe_ast::documentation;
pub use fipe_base::artifact;
use fipe_base::{codec, meter};
use fipe_capture::capture;
pub use fipe_check::check;
pub use fipe_compile::compile;
pub use fipe_embed::embed;
pub use fipe_format::format;
pub use fipe_hir::hir;
pub use fipe_lex::lex;
pub use fipe_library::library;
use fipe_lowering::lowering;
pub use fipe_mir::mir;
pub use fipe_parse::parse;
pub use fipe_semantic::decl;
use fipe_semantic::frame;
pub use fipe_semantic::infer;
pub use fipe_semantic::limits;
pub use fipe_semantic::resolve;
pub mod session;
pub use fipe_base::token;
pub use fipe_semantic::typed;
pub use fipe_semantic::types;
pub use fipe_value::value;
pub use fipe_vm::vm;
