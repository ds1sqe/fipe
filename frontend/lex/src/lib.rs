//! Lexical analysis of Fipe source.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod lex;
use fipe_ast::documentation;
use fipe_base::token;
