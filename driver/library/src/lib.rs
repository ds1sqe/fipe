//! The Fipe library loader.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::ast;
use fipe_base::token;
use fipe_check::check;
#[cfg(test)]
use fipe_embed::embed;
#[cfg(test)]
use fipe_hir::hir;
use fipe_lex::lex;
#[cfg(test)]
use fipe_lowering::lowering;
use fipe_parse::parse;
use fipe_semantic::{decl, resolve};
#[cfg(test)]
use fipe_semantic::{infer, typed};
#[cfg(test)]
use fipe_value::value;

pub mod library;
