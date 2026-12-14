//! Load scripts and run them on the std [`Host`](fipe_host::Host).
//! [`HostRun`] runs checked or trusted scripts. [`PrepareProfile`] supplies
//! the library and checked declarations for each
//! [`SourceProfile`](fipe_host::SourceProfile).
#![forbid(unsafe_code)]

pub mod cache;
mod input;
mod load;
mod run;
mod sealed;
mod source;

pub use input::{input, read_input};
pub use load::{
    load, load_checked, load_checked_cached, load_checked_in, CheckedScript,
    Diagnostic, File, Graph, LoadError, Script,
};
pub use run::{admission_words, exit_code, refusal, HostRun, Refusal, Refused};
pub use source::PrepareProfile;

#[cfg(test)]
#[path = "lib_profile_cache_tests.rs"]
mod profile_cache_tests;
