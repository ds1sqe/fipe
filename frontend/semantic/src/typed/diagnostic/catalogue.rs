#![deny(clippy::wildcard_enum_match_arm)]

use super::Reason;
use fipe_base::error::{typ, Entry, Kind};

impl Reason {
    /// The catalogue entry shared by all instances of this reason.
    ///
    /// ```
    /// use fipe_semantic::infer::Reason;
    /// assert_eq!(Reason::NotAFunction.entry().code, "type.not-a-function");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Spots { .. } => &typ::SPOTS,
            Self::TypeDepth => &typ::TYPE_DEPTH,
            Self::CallReading { .. } => &typ::CALL_READING,
            Self::Mismatch { .. } => &typ::MISMATCH,
            Self::Occurs => &typ::OCCURS,
            Self::UnknownFamily => &typ::UNKNOWN_FAMILY,
            Self::NothingPayload => &typ::NOTHING_PAYLOAD,
            Self::OutcomeText { .. } => &typ::OUTCOME_TEXT,
            Self::NoField { .. } => &typ::NO_FIELD,
            Self::ClaimBlock { .. } | Self::TooManyTypeArguments { .. } => {
                &typ::CLAIM_BLOCK
            }
            Self::MissingClaim { .. } => &typ::MISSING_CLAIM,
            Self::MissingMember { .. } => &typ::MISSING_MEMBER,
            Self::NoCommonMeaning { .. } => &typ::NO_COMMON_MEANING,
            Self::NotAFunction => &typ::NOT_A_FUNCTION,
            Self::NotRecord => &typ::NOT_RECORD,
            Self::ResourceInFile { .. } => &typ::RESOURCE_IN_FILE,
            Self::Conversion { .. } => &typ::CONVERSION,
            Self::ConflictingConversion => &typ::CONFLICTING_CONVERSION,
            Self::ExtraArgument => &typ::EXTRA_ARGUMENT,
            Self::IfWithoutElse => &typ::IF_WITHOUT_ELSE,
            Self::LiteralApplied => &typ::LITERAL_APPLIED,
            Self::PositionalBool => &typ::POSITIONAL_BOOL,
            Self::NonBoolChaining => &typ::NON_BOOL_CHAINING,
            Self::Default { .. } => &typ::DEFAULT,
            Self::DeclarationValue { .. } => &typ::DECLARATION_VALUE,
            Self::UnknownSpot { .. } => &typ::UNKNOWN_SPOT,
            Self::FlagOperand { .. } => &typ::FLAG_OPERAND,
            Self::DuplicateSupply { .. } => &typ::DUPLICATE_SUPPLY,
            Self::FilledSpot => &typ::FILLED_SPOT,
            Self::OpenSpot => &typ::OPEN_SPOT,
            Self::NeedsMaybeOrResult => &typ::NEEDS_MAYBE_OR_RESULT,
            Self::NeedsOutcome => &typ::NEEDS_OUTCOME,
            Self::NotYetChecked { .. } => &typ::NOT_YET_CHECKED,
            Self::Discarded => &typ::DISCARDED,
            Self::MissingField { .. } => &typ::MISSING_FIELD,
            Self::OutOfRange => &typ::OUT_OF_RANGE,
            Self::NotExact { .. } => &typ::NOT_EXACT,
            Self::NoBracketForm { .. } => &typ::NO_BRACKET_FORM,
            Self::FamilyClash { .. } => &typ::FAMILY_CLASH,
            Self::NoPayload { .. } => &typ::NO_PAYLOAD,
            Self::MissingPayload { .. } => &typ::MISSING_PAYLOAD,
            Self::Limit { .. } => &typ::LIMIT,
            Self::Ambiguous { .. } => &typ::AMBIGUOUS,
            Self::GenericValue { .. } => &typ::GENERIC_VALUE,
            Self::ImportCycle => &typ::IMPORT_CYCLE,
            Self::PrivateMember { .. } => &typ::PRIVATE_MEMBER,
            Self::PrivateField { .. } => &typ::PRIVATE_FIELD,
            Self::NoConstructor { .. } => &typ::NO_CONSTRUCTOR,
        }
    }

    /// The diagnostic kind of this reason.
    ///
    /// ```
    /// use fipe_semantic::infer::Reason;
    /// use fipe_base::error::Kind;
    /// assert_eq!(Reason::NotAFunction.kind(), Kind::Type);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}
