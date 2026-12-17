#![deny(clippy::wildcard_enum_match_arm)]

use super::Error;
use fipe_base::error::{lib, nat, Entry, Kind};
use std::fmt;

impl Error {
    /// The reason for the refusal. A repeated prepared source keeps
    /// the same entry as a duplicate found by library preparation.
    ///
    /// ```
    /// use fipe_native::codec::Error;
    /// assert_eq!(Error::Short.entry().code, "native.short");
    /// assert_eq!(Error::RepeatedPrepared("math".into()).entry().id, "LIB002");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Short => &nat::SHORT,
            Self::TooLong(_) => &nat::REPLY_LENGTH,
            Self::Tag(_) => &nat::TAG,
            Self::Malformed => &nat::MALFORMED,
            Self::Opaque => &nat::OPAQUE,
            Self::RepeatedHost(_) => &nat::REPEATED_HOST,
            Self::RepeatedFile(_) => &nat::REPEATED_FILE,
            Self::RepeatedPrepared(_) => &lib::DUPLICATE,
            Self::RepeatedEntry(_) => &nat::REPEATED_ENTRY,
        }
    }

    /// The kind of the selected entry.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_native::codec::{Error, MAX_REPLY_BYTES};
    /// assert_eq!(Error::TooLong(MAX_REPLY_BYTES + 1).kind(), Kind::Limit);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }

    /// A single labelled line without a command prefix.
    ///
    /// ```
    /// use fipe_native::codec::Error;
    /// let error = Error::RepeatedFile("a\nb".into());
    /// assert_eq!(error.diagnostic().to_string(),
    ///     "error[NAT007] native.repeated-file: repeated file module 'a\\nb'");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }
}
