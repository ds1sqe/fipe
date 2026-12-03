#![no_std]
#![forbid(unsafe_code)]
#![doc = include_str!("../README.md")]

extern crate alloc;

pub mod admission;
pub mod analysis;
pub use fipe_base::artifact;
pub mod ast;
mod capture;
pub mod check;
use fipe_base::{codec, meter};
pub mod compile;
pub mod decl;
pub mod documentation;
pub mod embed;
pub mod format;
mod frame;
pub mod hir;
pub mod infer;
pub mod lex;
pub mod library;
pub mod limits;
mod lowering;
pub mod mir;
pub mod parse;
pub mod resolve;
pub mod session;
pub use fipe_base::token;
pub mod typed;
pub mod types;
pub mod value;
/// Run accepted session lines in order on the same [`vm::Machine`]: later
/// lines rely on values and member bodies delivered by earlier runs.
/// Lines may be checked ahead of their runs.
///
pub mod vm;
