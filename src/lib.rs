#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

extern crate alloc;

// The Rust programs of the guide for hosts run as documentation tests.
#[cfg(doctest)]
#[doc = include_str!("../Documentation/embedding.md")]
struct EmbeddingGuide;

pub use fipe_admit::admit;
pub use fipe_analysis::analysis;
pub use fipe_ast::ast;
pub use fipe_ast::documentation;
pub use fipe_base::artifact;
/// Look up diagnostics by id or by code.
///
/// ```
/// assert_eq!(fipe::error::find("LEX001").unwrap().code, "lex.unterminated-quote");
/// assert_eq!(fipe::error::find("lex.stray").unwrap().id, "LEX004");
/// ```
pub use fipe_base::error;
pub use fipe_base::token;
pub use fipe_check::check;
pub use fipe_compile::compile;
pub use fipe_embed::embed;
pub use fipe_format::format;
pub use fipe_hir::hir;
pub use fipe_lex::lex;
pub use fipe_library::library;
pub use fipe_mir::mir;
pub use fipe_parse::parse;
pub use fipe_semantic::decl;
pub use fipe_semantic::infer;
pub use fipe_semantic::limits;
pub use fipe_semantic::resolve;
pub use fipe_semantic::typed;
pub use fipe_semantic::types;
pub use fipe_session::session;
pub use fipe_value::value;
pub use fipe_vm::vm;
