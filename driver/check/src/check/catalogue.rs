#![deny(clippy::wildcard_enum_match_arm)]

use super::Error;
use crate::{resolve::Origin, token::Span};
use alloc::{format, string::String};
use core::fmt;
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

    /// The source, span in that source and labelled message. The caller
    /// locates the span in its own source map.
    ///
    /// ```
    /// use fipe_check::check::Error;
    /// use fipe_semantic::resolve::{self, Origin};
    /// let error = Error::Resolve(resolve::Error {
    ///     span: Default::default(),
    ///     reason: resolve::Reason::UnknownName,
    /// });
    /// let (origin, _, message) = error.diagnostic();
    /// assert_eq!(origin, Origin::This);
    /// assert_eq!(message, "error[RES003] resolve.unknown-name: unknown name");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> (Origin, Span, String) {
        let label = self.entry().label();
        let message = |detail: &dyn fmt::Display| format!("{label}: {detail}");
        match self {
            Self::Syntax(e) => (Origin::This, e.span, message(&e.reason)),
            Self::Resolve(e) => (Origin::This, e.span, message(&e.reason)),
            Self::Type(e) => (Origin::This, e.span, message(&e.reason)),
            Self::File { stem, error } => (
                Origin::File(stem.clone()),
                error.span,
                message(&error.reason),
            ),
            Self::FileResolve { stem, error } => (
                Origin::File(stem.clone()),
                error.span,
                message(&error.reason),
            ),
            Self::FileType { stem, error } => (
                Origin::File(stem.clone()),
                error.span,
                message(&error.reason),
            ),
            Self::Compile {
                origin,
                span,
                what,
                reason,
            } => (origin.clone(), *span, message(&what.describe(reason))),
        }
    }
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
