#![deny(clippy::wildcard_enum_match_arm)]

//! Guarded execution error and locator boundary. No executable indexes are permits.
use super::{interface::Error, RunBound};
use crate::error::{adm, Entry, Kind};
use crate::token::Span;

/// Bounded original-source coordinates, without copied source or value dumps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Locator {
    pub body: Option<usize>,
    pub block: Option<usize>,
    pub node: Option<usize>,
    pub source: Option<usize>,
    pub member: Option<usize>,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PrepareError {
    InvalidDeclarations(Error),
    InvalidState,
    InvalidTicket,
    InvalidSource { site: Span },
    LimitExceeded { bound: RunBound },
    RevisionExhausted,
}

impl PrepareError {
    /// The catalogue entry for this error.
    ///
    /// ```
    /// use fipe_base::meter::PrepareError;
    /// let error = PrepareError::InvalidTicket;
    /// assert_eq!(error.entry().code, "admission.invalid-ticket");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::InvalidDeclarations(inner) => inner.entry(),
            Self::InvalidState => &adm::INVALID_STATE,
            Self::InvalidTicket => &adm::INVALID_TICKET,
            Self::InvalidSource { .. } => &adm::INVALID_SOURCE,
            Self::LimitExceeded { .. } => &adm::PREPARATION_LIMIT,
            Self::RevisionExhausted => &adm::REVISION_EXHAUSTED,
        }
    }

    /// The diagnostic kind of this error.
    ///
    /// ```
    /// use fipe_base::meter::PrepareError;
    /// use fipe_base::error::Kind;
    /// let error = PrepareError::InvalidTicket;
    /// assert_eq!(error.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

/// Admission refusals precede effects and remain distinct from runtime Fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    MissingProducer,
    StaleContext {
        at: Locator,
    },
    InvalidContract {
        at: Locator,
    },
    InvalidReference {
        at: Locator,
    },
    InputArity {
        spots: usize,
    },
    InputMismatch {
        at: Locator,
    },
    InvalidInputReference {
        at: Locator,
    },
    /// Admission cannot validate an internal value's type or provenance.
    /// This is a program proof refusal, independent of supplied launch input.
    /// `at` preserves the proof's locator and may have no source location.
    ValueProof {
        at: Locator,
    },
    MissingMember {
        required: usize,
        at: Locator,
    },
    IncompatibleInterface {
        required: usize,
        at: Locator,
    },
    MissingIntrinsic {
        declaration: usize,
        at: Locator,
    },
    IncompatibleIntrinsic {
        declaration: usize,
        at: Locator,
    },
    UnsupportedTransport {
        required: usize,
        at: Locator,
    },
    /// The graph cannot model a walk the run may take, so it cannot prove
    /// every call the run reaches; `at` is the first such traced call.
    Incomplete {
        at: Locator,
    },
    InvalidProfile {
        selector: usize,
    },
    DuplicateEntry {
        selector: usize,
    },
    InvalidCall,
    AlreadyDispatched,
    InvalidReply,
    InvalidWithdrawal,
    /// A run is in progress, or its terminal result is still queued.
    RunPaused,
    LimitExceeded {
        bound: RunBound,
        at: Locator,
    },
}

impl RunError {
    /// The catalogue entry for this error.
    ///
    /// ```
    /// use fipe_base::meter::RunError;
    /// let error = RunError::AlreadyDispatched;
    /// assert_eq!(error.entry().code, "admission.already-dispatched");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::MissingProducer => &adm::DEFECT,
            Self::StaleContext { .. } => &adm::STALE_CONTEXT,
            Self::InvalidContract { .. } => &adm::INVALID_CONTRACT,
            Self::InvalidReference { .. } => &adm::INVALID_REFERENCE,
            Self::InputArity { .. } => &adm::INPUT_ARITY,
            Self::InputMismatch { .. } => &adm::INPUT_MISMATCH,
            Self::InvalidInputReference { .. } => &adm::INVALID_INPUT_REFERENCE,
            Self::ValueProof { .. } => &adm::VALUE_PROOF,
            Self::MissingMember { .. } => &adm::MISSING_MEMBER,
            Self::IncompatibleInterface { .. } => &adm::INCOMPATIBLE_INTERFACE,
            Self::MissingIntrinsic { .. } => &adm::MISSING_INTRINSIC,
            Self::IncompatibleIntrinsic { .. } => &adm::INCOMPATIBLE_INTRINSIC,
            Self::UnsupportedTransport { .. } => &adm::UNSUPPORTED_TRANSPORT,
            Self::Incomplete { .. } => &adm::INCOMPLETE,
            Self::InvalidProfile { .. } => &adm::INVALID_PROFILE,
            Self::DuplicateEntry { .. } => &adm::DUPLICATE_ENTRY,
            Self::InvalidCall => &adm::INVALID_CALL,
            Self::AlreadyDispatched => &adm::ALREADY_DISPATCHED,
            Self::InvalidReply => &adm::INVALID_REPLY,
            Self::InvalidWithdrawal => &adm::INVALID_WITHDRAWAL,
            Self::RunPaused => &adm::RUN_PAUSED,
            Self::LimitExceeded { .. } => &adm::RUN_LIMIT,
        }
    }

    /// The diagnostic kind of this error.
    ///
    /// ```
    /// use fipe_base::meter::RunError;
    /// use fipe_base::error::Kind;
    /// let error = RunError::AlreadyDispatched;
    /// assert_eq!(error.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

impl From<RunBound> for RunError {
    fn from(bound: RunBound) -> Self {
        Self::LimitExceeded {
            bound,
            at: Locator::default(),
        }
    }
}
