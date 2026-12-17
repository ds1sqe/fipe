//! The words a reader reads for a Fault.

#![deny(clippy::wildcard_enum_match_arm)]

use super::Reason;
use crate::hir;
use alloc::{
    format,
    string::{String, ToString},
};
use fipe_base::error::needs_field_escape;

impl Reason {
    /// The catalogue label and detail for a fault during execution.
    /// Keep tabs, showing other controls and line separators as escapes.
    /// Use [`Self::describe`] for the original detail.
    ///
    /// ```
    /// use fipe_value::value::Reason;
    /// let reason = Reason::Message("host: no\nentry".into());
    /// assert_eq!(reason.labelled(&Default::default()),
    ///     r"error[RUN009] run.message: host: no\nentry");
    /// assert_eq!(reason.describe(&Default::default()), "host: no\nentry");
    /// ```
    #[must_use]
    pub fn labelled(&self, tables: &hir::Tables) -> String {
        let mut line = format!("{}: ", self.entry().label());
        for ch in self.describe(tables).chars() {
            if ch != '\t' && needs_field_escape(ch) {
                line.extend(ch.escape_default());
            } else {
                line.push(ch);
            }
        }
        line
    }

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

#[cfg(test)]
#[path = "fault_description_tests.rs"]
mod tests;
