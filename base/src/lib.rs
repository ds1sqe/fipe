//! Tokens, the error catalogue, metering, codecs, and artifacts.

#![no_std]
#![forbid(unsafe_code)]
// These lints fire on metering and codec methods made public by the move out of the root crate.
#![allow(clippy::missing_errors_doc, clippy::must_use_candidate)]

extern crate alloc;

pub mod artifact;
pub mod codec;
pub mod error;
pub mod meter;
pub mod token;
