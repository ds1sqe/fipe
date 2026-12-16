//! The words a reader reads for a Fault.

use super::Reason;
use crate::hir;
use alloc::{
    format,
    string::{String, ToString},
};

impl Reason {
    /// The reason in words, with what only the run's tables know: a
    /// refuted entry names its limit, and a refuted divisor test reads
    /// as a division by zero. Other reasons read as their `Display`.
    #[must_use]
    pub fn describe(&self, tables: &hir::Tables) -> String {
        match self {
            Self::Failed { entry, value } => {
                let entry = &tables.entries[*entry];
                if matches!(entry.predicate, hir::Predicate::Nonzero { .. }) {
                    format!("division by zero: divisor is {value}")
                } else {
                    format!("refuted entry against {}: {value}", entry.label)
                }
            }
            Self::Budget
            | Self::DivideByZero
            | Self::NotFinite
            | Self::NotExact { .. }
            | Self::Cast
            | Self::Defect(_)
            | Self::Host(_)
            | Self::Message(_) => self.to_string(),
        }
    }
}
