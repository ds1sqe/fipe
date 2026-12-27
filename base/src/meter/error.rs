#![deny(clippy::wildcard_enum_match_arm)]

//! Guarded execution error and locator boundary. No executable indexes are permits.
use super::{declarations::Error, RunBound};
use crate::error::{adm, Entry, Kind};
use crate::token::Span;
use core::fmt;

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
    /// The catalogue label and detail, without a tool or source prefix.
    ///
    /// ```
    /// use fipe_base::meter::PrepareError;
    /// let error = PrepareError::InvalidState;
    /// assert_eq!(
    ///     error.diagnostic().to_string(),
    ///     "error[ADM001] admission.invalid-state: the operation is not valid \
    ///      in the current state"
    /// );
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        labelled(self.entry(), self)
    }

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
    IncompatibleDeclaration {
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
    InvalidOffer {
        selector: usize,
    },
    DuplicateOffer {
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
    /// The catalogue label and detail, without a tool or source prefix.
    ///
    /// ```
    /// use fipe_base::meter::RunError;
    /// let error = RunError::InputArity { spots: 1 };
    /// assert_eq!(
    ///     error.diagnostic().to_string(),
    ///     "error[ADM010] admission.input-arity: one open spot requires an input value"
    /// );
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        labelled(self.entry(), self)
    }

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
            Self::IncompatibleDeclaration { .. } => {
                &adm::INCOMPATIBLE_HOST_DECLARATION
            }
            Self::MissingIntrinsic { .. } => &adm::MISSING_INTRINSIC,
            Self::IncompatibleIntrinsic { .. } => &adm::INCOMPATIBLE_INTRINSIC,
            Self::UnsupportedTransport { .. } => &adm::UNSUPPORTED_TRANSPORT,
            Self::Incomplete { .. } => &adm::INCOMPLETE,
            Self::InvalidOffer { .. } => &adm::INVALID_OFFER,
            Self::DuplicateOffer { .. } => &adm::DUPLICATE_OFFER,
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

pub(super) fn labelled<'a>(
    entry: &'static Entry,
    detail: &'a dyn fmt::Display,
) -> impl fmt::Display + 'a {
    fmt::from_fn(move |f| write!(f, "{}: {detail}", entry.label()))
}

impl fmt::Display for RunBound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Nodes => "nodes",
            Self::Edges => "edges",
            Self::Members => "members",
            Self::Work => "work",
        })
    }
}

impl fmt::Display for PrepareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidDeclarations(error) => error.fmt(f),
            Self::InvalidState => {
                f.write_str("the operation is not valid in the current state")
            }
            Self::InvalidTicket => f.write_str(
                "this ticket or checkpoint does not fit the session",
            ),
            Self::InvalidSource { site } if site.start >= site.end => {
                f.write_str("cannot prepare the source")
            }
            Self::InvalidSource { site } => write!(
                f,
                "cannot prepare the source at bytes {}..{}",
                site.start, site.end
            ),
            Self::LimitExceeded { bound } => {
                write!(f, "the preparation limit on {bound} is exceeded")
            }
            Self::RevisionExhausted => {
                f.write_str("the producer cannot allocate another revision")
            }
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingProducer => {
                f.write_str("the producer's published catalogue is missing")
            }
            Self::StaleContext { .. } => {
                f.write_str("the code or value is no longer current in this context")
            }
            Self::InvalidContract { .. } => {
                f.write_str("the call does not fit its checked contract")
            }
            Self::InvalidReference { .. } => f.write_str(
                "a reference to code or data cannot be resolved in this context",
            ),
            Self::InputArity { spots: 0 } => {
                f.write_str("input was supplied but there are no open spots")
            }
            Self::InputArity { spots: 1 } => {
                f.write_str("one open spot requires an input value")
            }
            Self::InputArity { spots } => write!(
                f,
                "this function has {spots} open spots but input fills exactly one"
            ),
            Self::InputMismatch { .. } => {
                f.write_str("the input value's type does not fit the open spot")
            }
            Self::InvalidInputReference { .. } => f.write_str(
                "admission cannot verify the input's code, captured \
                 values or resource references",
            ),
            Self::ValueProof { .. } => f.write_str(
                "admission cannot prove an internal value's type or \
                 provenance",
            ),
            Self::MissingMember { required, .. } => write!(
                f, "the host does not implement required member {required}"
            ),
            Self::IncompatibleDeclaration { required, .. } => write!(
                f, "no single host declaration of required member {required} fits"
            ),
            Self::MissingIntrinsic { declaration, .. } => write!(
                f, "this runtime lacks the intrinsic for declaration {declaration}"
            ),
            Self::IncompatibleIntrinsic { declaration, .. } => write!(
                f, "this runtime does not recognize the intrinsic's name \
                    or signature at declaration {declaration}"
            ),
            Self::UnsupportedTransport { required, .. } => write!(
                f, "the host cannot carry the values of required member {required}"
            ),
            Self::Incomplete { .. } => f.write_str(
                "admission cannot follow every call this code may make",
            ),
            Self::InvalidOffer { selector } => write!(
                f,
                "the offer for selector {selector} does not match the \
                 host declarations"
            ),
            Self::DuplicateOffer { selector } => write!(
                f,
                "more than one handler was offered for selector {selector}"
            ),
            Self::InvalidCall => f.write_str(
                "the machine cannot accept this operation in its \
                 current state",
            ),
            Self::AlreadyDispatched => f.write_str(
                "the handler has already been called for this request",
            ),
            Self::InvalidReply => f.write_str(
                "the machine cannot accept this reply to the pending call",
            ),
            Self::InvalidWithdrawal => {
                f.write_str("this machine cannot withdraw the specified line")
            }
            Self::RunPaused => f.write_str(
                "the machine has an unfinished run or an unconsumed result",
            ),
            Self::LimitExceeded { bound, .. } => {
                write!(f, "the admission limit on {bound} is exceeded")
            }
        }
    }
}
