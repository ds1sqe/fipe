//! The words a reader reads for a Fault.

use super::Reason;
use crate::ir;
use alloc::{
    format,
    string::{String, ToString},
};

impl Reason {
    /// The reason in words, with what only the run's tables know: a
    /// refuted entry names its limit, and a refuted divisor test reads
    /// as a division by zero. Other reasons read as their `Display`.
    #[must_use]
    pub fn describe(&self, tables: &ir::Tables) -> String {
        match self {
            Self::Failed { entry, value } => {
                let entry = &tables.entries[*entry];
                if matches!(entry.predicate, ir::Predicate::Nonzero { .. }) {
                    format!("division by zero: divisor is {value}")
                } else {
                    format!("refuted entry against {}: {value}", entry.label)
                }
            }
            other => other.to_string(),
        }
    }
}
