#![deny(clippy::wildcard_enum_match_arm)]

use super::Reason;
use fipe_base::error::{dcl, Entry, Kind};

impl Reason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_semantic::decl::Reason;
    /// assert_eq!(Reason::ResourceForm.entry().code, "decl.resource-form");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::ModuleName { .. } => &dcl::MODULE_NAME,
            Self::ModuleConflict { .. } => &dcl::MODULE_CONFLICT,
            Self::Spots { .. } => &dcl::SPOTS,
            Self::ClaimBlock { .. } => &dcl::CLAIM_BLOCK,
            Self::UnknownDocSpot { .. } => &dcl::UNKNOWN_DOC_SPOT,
            Self::Syntax(inner) => inner.entry(),
            Self::NotDeclaration => &dcl::NOT_DECLARATION,
            Self::ResourceForm => &dcl::RESOURCE_FORM,
            Self::Duplicate { .. } => &dcl::DUPLICATE,
            Self::ConstructorCollision { .. } => &dcl::CONSTRUCTOR_COLLISION,
            Self::NotYetChecked { .. } => &dcl::NOT_YET_CHECKED,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_semantic::decl::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::ResourceForm.kind(), Kind::Type);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

#[cfg(test)]
#[path = "catalogue_tests.rs"]
mod tests;
