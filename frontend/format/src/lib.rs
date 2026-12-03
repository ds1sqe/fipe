//! Formatting Fipe source.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

use fipe_ast::{ast, documentation};
use fipe_base::token;
use fipe_lex::lex;
use fipe_parse::parse;

pub mod format;
