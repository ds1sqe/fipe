//! Guarded execution error and locator boundary. No executable indexes are permits.
use super::{Error, RunBound};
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

/// Admission refusals precede effects and remain distinct from runtime Fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    MissingProducer,
    StaleContext { at: Locator },
    InvalidContract { at: Locator },
    InvalidReference { at: Locator },
    InputArity { spots: usize },
    InputMismatch { at: Locator },
    InvalidInputReference { at: Locator },
    MissingMember { required: usize, at: Locator },
    IncompatibleInterface { required: usize, at: Locator },
    MissingIntrinsic { declaration: usize, at: Locator },
    IncompatibleIntrinsic { declaration: usize, at: Locator },
    UnsupportedTransport { required: usize, at: Locator },
    InvalidProfile { selector: usize },
    DuplicateEntry { selector: usize },
    InvalidCall,
    AlreadyDispatched,
    InvalidReply,
    InvalidWithdrawal,
    LimitExceeded { bound: RunBound, at: Locator },
}
impl From<RunBound> for RunError {
    fn from(bound: RunBound) -> Self {
        Self::LimitExceeded {
            bound,
            at: Locator::default(),
        }
    }
}
