#![deny(clippy::wildcard_enum_match_arm)]

use super::Error;
use fipe_base::error::Entry;

impl Error {
    /// The catalogue entry for the underlying reason, independent of its source.
    ///
    /// ```
    /// use fipe_check::check::Error;
    /// use fipe_semantic::resolve;
    /// let error = Error::Resolve(resolve::Error {
    ///     span: Default::default(),
    ///     reason: resolve::Reason::UnknownName,
    /// });
    /// assert_eq!(error.entry().id, "RES003");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Syntax(error) | Self::File { error, .. } => {
                error.reason.entry()
            }
            Self::Resolve(error) | Self::FileResolve { error, .. } => {
                error.reason.entry()
            }
            Self::Type(error) | Self::FileType { error, .. } => {
                error.reason.entry()
            }
            Self::Compile { reason, .. } => reason.check_entry(),
        }
    }
}
