//! Describes compile-time refutations, Faults, and tests left unsettled when the compile budget runs out.

use super::Evaluated;
use crate::value;
use alloc::{format, string::String};

impl Evaluated {
    /// What went wrong in a compile-time evaluation that refuted its test
    /// or Faulted with `reason`, in words.
    #[must_use]
    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn describe(&self, reason: &value::Reason) -> String {
        use value::Reason as R;
        match self {
            Self::Entry {
                limit,
                value: Some(value),
            } => match reason {
                R::Failed { .. } => {
                    format!("refuted entry against {limit}: {value}")
                }
                R::Budget
                | R::DivideByZero
                | R::NotFinite
                | R::NotExact { .. }
                | R::Cast
                | R::Defect(_)
                | R::Host(_)
                | R::Message(_) => format!(
                    "refuted entry against {limit}: the test Faults on \
                     {value}: {reason}"
                ),
            },
            Self::Entry { limit, value: None } => match reason {
                R::Budget => format!(
                    "the compile-time test of {limit} is not settled: the \
                     compile budget is exhausted"
                ),
                R::DivideByZero
                | R::NotFinite
                | R::NotExact { .. }
                | R::Failed { .. }
                | R::Cast
                | R::Defect(_)
                | R::Host(_)
                | R::Message(_) => format!(
                    "the value entering {limit} Faults at compile time: \
                     {reason}"
                ),
            },
            Self::Literal { meaning } => {
                format!("the literal Faults reading {meaning}: {reason}")
            }
            Self::Demand => match reason {
                R::Budget => String::from(
                    "the value demanded at compile time is not ready: the \
                     compile budget is exhausted",
                ),
                R::DivideByZero
                | R::NotFinite
                | R::NotExact { .. }
                | R::Failed { .. }
                | R::Cast
                | R::Defect(_)
                | R::Host(_)
                | R::Message(_) => format!(
                    "the value demanded at compile time Faults: {reason}"
                ),
            },
            Self::Sequence { meaning } => format!(
                "the sequence of {meaning} Faults on this bracket: {reason}"
            ),
        }
    }
}
