#![deny(clippy::wildcard_enum_match_arm)]

use super::Reason;
use fipe_base::error::{chk, Entry, Kind};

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
            Self::Unreachable => &chk::UNREACHABLE,
            Self::Host(_) => &chk::HOST,
            Self::Message(_) => &chk::MESSAGE,
        }
    }

    /// The diagnostic kind of this reason during checking.
    ///
    /// ```
    /// use fipe_value::value::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::DivideByZero.kind(), Kind::Check);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.check_entry().kind
    }
}
