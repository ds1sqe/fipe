//! Describes compile-time refutations, Faults, and tests left unsettled when the compile budget runs out.

use super::Evaluated;
use crate::value;
use alloc::{format, string::String};

impl Evaluated {
    /// What went wrong in a compile-time evaluation that refuted its test
    /// or Faulted with `reason`, in words.
    #[must_use]
    pub fn describe(&self, reason: &value::Reason) -> String {
        match (self, reason) {
            (
                Self::Entry {
                    limit,
                    value: Some(value),
                },
                value::Reason::Failed { .. },
            ) => format!("refuted entry against {limit}: {value}"),
            (
                Self::Entry {
                    limit,
                    value: Some(value),
                },
                reason,
            ) => format!(
                "refuted entry against {limit}: the test Faults on {value}: \
                 {reason}"
            ),
            (Self::Entry { limit, value: None }, value::Reason::Budget) => {
                format!(
                    "the compile-time test of {limit} is not settled: the \
                     compile budget is exhausted"
                )
            }
            (Self::Entry { limit, value: None }, reason) => format!(
                "the value entering {limit} Faults at compile time: {reason}"
            ),
            (Self::Literal { meaning }, reason) => {
                format!("the literal Faults reading {meaning}: {reason}")
            }
            (Self::Demand, value::Reason::Budget) => String::from(
                "the value demanded at compile time is not ready: the \
                 compile budget is exhausted",
            ),
            (Self::Demand, reason) => {
                format!("the value demanded at compile time Faults: {reason}")
            }
            (Self::Sequence { meaning }, reason) => format!(
                "the sequence of {meaning} Faults on this bracket: {reason}"
            ),
        }
    }
}
