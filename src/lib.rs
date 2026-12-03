#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

extern crate alloc;

pub mod admission;
pub mod analysis;
pub use fipe_ast::ast;
pub use fipe_base::artifact;
mod capture;
pub mod check;
use fipe_base::{codec, meter};
pub use fipe_compile::compile;
pub mod decl;
pub use fipe_ast::documentation;
pub use fipe_embed::embed;
pub use fipe_format::format;
mod frame;
pub use fipe_hir::hir;
pub mod infer;
pub use fipe_lex::lex;
pub mod library;
pub mod limits;
mod lowering;
pub use fipe_mir::mir;
pub use fipe_parse::parse;
pub mod resolve;
pub mod session;
pub use fipe_base::token;
pub mod typed;
pub mod types;
pub use fipe_value::value;
/// Run accepted session lines in order on the same [`vm::Machine`]: later
/// lines rely on values and member bodies delivered by earlier runs.
/// Lines may be checked ahead of their runs.
///
pub mod vm;
