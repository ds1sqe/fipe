#![deny(clippy::wildcard_enum_match_arm)]

use super::IssueReason;
use fipe_base::error::{doc, Entry, Kind};

impl IssueReason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_ast::documentation::IssueReason;
    /// assert_eq!(IssueReason::DecreasingDepth.entry().code, "doc.decreasing-depth");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::UnknownParameter(_) => &doc::UNKNOWN_PARAMETER,
            Self::AmbiguousParameter(_) => &doc::AMBIGUOUS_PARAMETER,
            Self::MissingParameter(_) => &doc::MISSING_PARAMETER,
            Self::DuplicateParameter => &doc::DUPLICATE_PARAMETER,
            Self::DecreasingDepth => &doc::DECREASING_DEPTH,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_ast::documentation::IssueReason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(IssueReason::DecreasingDepth.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}
