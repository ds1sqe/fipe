pub(super) mod source_types;
pub mod tables;

use crate::value::copy::tables::TableCopy;
use alloc::{string::String, vec::Vec};

pub struct WithdrawalPreview {
    pub(crate) tables: TableCopy,
    pub(crate) files: Vec<(String, crate::ast::Module)>,
    pub(crate) source: String,
}

#[cfg(test)]
mod copy_tests;

#[cfg(test)]
mod table_tests;
