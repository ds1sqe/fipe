#![deny(clippy::wildcard_enum_match_arm)]

use super::ResourceError;
use fipe_base::error::{run, Entry, Kind};

impl ResourceError {
    /// The diagnostic for a failed resource type lookup or projection.
    ///
    /// ```
    /// use fipe_value::value::resource::ResourceError;
    /// let reason = ResourceError::InvalidPath { step: 1 };
    /// assert_eq!(reason.entry().code, "run.resource.invalid-path");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::NotFound => &run::RESOURCE_NOT_FOUND,
            Self::Ambiguous => &run::RESOURCE_AMBIGUOUS,
            Self::NotResource => &run::NOT_RESOURCE,
            Self::NotMonomorphic => &run::NOT_MONOMORPHIC,
            Self::NoPendingCall => &run::NO_PENDING_CALL,
            Self::NotResourceResult => &run::NOT_RESOURCE_RESULT,
            Self::NonConcrete => &run::NON_CONCRETE,
            Self::InvalidPath { .. } => &run::INVALID_PATH,
            Self::Budget => &run::RESOURCE_BUDGET,
        }
    }

    /// The diagnostic kind of this resource error.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_value::value::resource::ResourceError;
    /// assert_eq!(ResourceError::Budget.kind(), Kind::Limit);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}
