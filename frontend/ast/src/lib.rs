//! Syntax tree and documentation.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod ast;
pub mod documentation;
use fipe_base::{codec, token};
