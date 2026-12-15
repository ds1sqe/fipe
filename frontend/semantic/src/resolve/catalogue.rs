#![deny(clippy::wildcard_enum_match_arm)]

use super::Reason;
use fipe_base::error::{res, Entry, Kind};

impl Reason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_semantic::resolve::Reason;
    /// assert_eq!(Reason::UnknownName.entry().code, "resolve.unknown-name");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::DefaultScope => &res::DEFAULT_SCOPE,
            Self::SelfDefault => &res::SELF_DEFAULT,
            Self::UnknownName => &res::UNKNOWN_NAME,
            Self::UnknownNameIn { .. } => &res::UNKNOWN_NAME_IN,
            Self::NoGate { .. } => &res::NO_GATE,
            Self::TimingForm => &res::TIMING_FORM,
            Self::UnknownType => &res::UNKNOWN_TYPE,
            Self::CaseRule { .. } => &res::CASE_RULE,
            Self::Duplicate { .. } => &res::DUPLICATE,
            Self::DeclarationForm => &res::DECLARATION_FORM,
            Self::SelfOutsideBody => &res::SELF_OUTSIDE_BODY,
            Self::UnknownModule => &res::UNKNOWN_MODULE,
            Self::NotExported => &res::NOT_EXPORTED,
            Self::UnknownMember => &res::UNKNOWN_MEMBER,
            Self::ImplOutsideModule => &res::IMPL_OUTSIDE_MODULE,
            Self::LimitedImpl => &res::LIMITED_IMPL,
            Self::UnknownField => &res::UNKNOWN_FIELD,
            Self::PrivateField { .. } => &res::PRIVATE_FIELD,
            Self::PrivateMember { .. } => &res::PRIVATE_MEMBER,
            Self::ImportCycle => &res::IMPORT_CYCLE,
            Self::NoMain => &res::NO_MAIN,
            Self::NotYetChecked { .. } => &res::NOT_YET_CHECKED,
            Self::NumericName { .. } => &res::NUMERIC_NAME,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_semantic::resolve::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::UnknownName.kind(), Kind::Name);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}
