#![deny(clippy::wildcard_enum_match_arm)]

use super::{Binding, Error};
use fipe_base::error::{lib, Entry, Kind};

/// Why an explicit source binding was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindingError {
    InvalidName,
    Duplicate,
    MissingOwner,
    MissingTarget,
    Collision,
}

impl BindingError {
    /// The entry for this binding rule.
    ///
    /// ```
    /// use fipe_library::library::BindingError;
    /// assert_eq!(BindingError::MissingOwner.entry().id, "LIB011");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::InvalidName => &lib::BINDING_INVALID_NAME,
            Self::Duplicate => &lib::BINDING_DUPLICATE,
            Self::MissingOwner => &lib::BINDING_MISSING_OWNER,
            Self::MissingTarget => &lib::BINDING_MISSING_TARGET,
            Self::Collision => &lib::BINDING_COLLISION,
        }
    }

    /// The kind of this binding diagnostic.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_library::library::BindingError;
    /// assert_eq!(BindingError::Collision.kind(), Kind::Name);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }

    pub(super) const fn detail(self) -> &'static str {
        match self {
            Self::InvalidName => "invalid name in a library binding",
            Self::Duplicate => "repeated local name for this owner",
            Self::MissingOwner => "missing binding owner",
            Self::MissingTarget => "missing binding target",
            Self::Collision => "local name already in use",
        }
    }
}

pub(super) fn error(row: Binding<'_>, reason: BindingError) -> Error {
    Error::Binding {
        owner: row.owner.into(),
        local: row.local.into(),
        target: row.target.into(),
        reason,
    }
}

pub(super) fn bytes(row: Binding<'_>) -> Option<usize> {
    row.owner
        .len()
        .checked_add(row.local.len())?
        .checked_add(row.target.len())
}
