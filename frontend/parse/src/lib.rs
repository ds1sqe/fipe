//! Parsing Fipe tokens into a syntax tree.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::{ast, documentation};
use fipe_base::token;
use fipe_lex::lex;

pub mod parse;
