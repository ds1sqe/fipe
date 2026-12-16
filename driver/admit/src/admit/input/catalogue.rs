#![deny(clippy::wildcard_enum_match_arm)]

use super::AcquireError;
use fipe_base::error::{adm, Entry, Kind};

impl<E> AcquireError<E> {
    /// The catalogue entry for this error.
    ///
    /// ```
    /// use fipe_admit::admit::AcquireError;
    /// let error = AcquireError::Reader("no input");
    /// assert_eq!(error.entry().code, "admission.reader");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Refused(inner) => inner.entry(),
            Self::Reader(_) => &adm::READER,
        }
    }

    /// The diagnostic kind of this error.
    ///
    /// ```
    /// use fipe_admit::admit::AcquireError;
    /// use fipe_base::error::Kind;
    /// let error = AcquireError::Reader("no input");
    /// assert_eq!(error.kind(), Kind::Io);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
