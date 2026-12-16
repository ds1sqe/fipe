#![deny(clippy::wildcard_enum_match_arm)]

use super::Reason;
use fipe_base::error::{chk, run, Entry, Kind};

impl Reason {
    /// The catalogue entry when this fault occurs during checking.
    ///
    /// ```
    /// use fipe_value::value::Reason;
    /// assert_eq!(Reason::DivideByZero.check_entry().code, "check.divide-by-zero");
    /// ```
    #[must_use]
    pub const fn check_entry(&self) -> &'static Entry {
        match self {
            Self::Budget => &chk::BUDGET,
            Self::DivideByZero => &chk::DIVIDE_BY_ZERO,
            Self::NotFinite => &chk::NOT_FINITE,
            Self::NotExact { .. } => &chk::NOT_EXACT,
            Self::Failed { .. } => &chk::REFUTED,
            Self::Cast => &chk::CAST,
            Self::Defect(_) => &chk::UNREACHABLE,
            Self::Host(_) => &chk::HOST,
            Self::Message(_) => &chk::MESSAGE,
        }
    }

    /// The catalogue entry for this fault during execution.
    ///
    /// ```
    /// use fipe_value::value::Reason;
    /// assert_eq!(Reason::DivideByZero.entry().code, "run.divide-by-zero");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Budget => &run::BUDGET,
            Self::DivideByZero => &run::DIVIDE_BY_ZERO,
            Self::NotFinite => &run::NOT_FINITE,
            Self::NotExact { .. } => &run::NOT_EXACT,
            Self::Failed { .. } => &run::REFUTED,
            Self::Cast => &run::CAST,
            Self::Defect(_) => &run::DEFECT,
            Self::Host(_) => &run::HOST,
            Self::Message(_) => &run::MESSAGE,
        }
    }

    /// The diagnostic kind during execution. For checking, use
    /// [`Self::check_entry`]'s kind.
    ///
    /// ```
    /// use fipe_value::value::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::DivideByZero.kind(), Kind::Fault);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
