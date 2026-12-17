//! REPL outputs, request and boundary IDs, run ends, refusals and driver-supplied host functions.

#![deny(clippy::wildcard_enum_match_arm)]

use alloc::{rc::Rc, string::String, vec::Vec};
use core::fmt;
use fipe_admit::admit::{
    CallId, CheckedDeclarations, CheckedMachine, Offers, RunError, RunLimits,
};
use fipe_base::error::{rep, Entry, Kind};
use fipe_embed::embed::Reply;
use fipe_hir::hir::Tables;
use fipe_vm::vm::Fault;

/// The identity of one pending file request or host call.
///
/// Cloning preserves identity; only the REPL can create a fresh request.
#[derive(Clone)]
pub struct RequestId(Rc<()>);

impl RequestId {
    pub(super) fn new() -> Self {
        Self(Rc::new(()))
    }
}

impl PartialEq for RequestId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for RequestId {}

impl core::fmt::Debug for RequestId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RequestId(..)")
    }
}

/// The identity of one ordinary executable unit.
///
/// Cloning preserves identity; only the REPL creates a fresh identity.
#[derive(Clone)]
pub struct RunId(Rc<()>);

impl RunId {
    pub(super) fn new() -> Self {
        Self(Rc::new(()))
    }
}
impl PartialEq for RunId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for RunId {}
impl core::fmt::Debug for RunId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("RunId(..)")
    }
}

/// The identity of one pending execution boundary.
///
/// Cloning preserves identity; only the REPL creates a fresh identity.
#[derive(Clone)]
pub struct ResumeId(Rc<()>);

impl ResumeId {
    pub(super) fn new() -> Self {
        Self(Rc::new(()))
    }
}
impl PartialEq for ResumeId {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for ResumeId {}
impl core::fmt::Debug for ResumeId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("ResumeId(..)")
    }
}

/// The actual VM terminal, before presentation and language withdrawal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// VM success, including a language-level `Err` value.
    Success,
    /// A source-located VM failure.
    Fault(Fault),
    /// The driver stopped an unfinished run; prior effects are not rolled back.
    Abandoned,
}

/// Why the driver must dispose its session owner before resuming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetReason {
    HostReplacement,
    Exit,
}

/// A driver operation refused without changing the pending request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveError {
    /// No request of this kind, identity and path is pending.
    WrongRequest,
    /// No boundary with this continuation identity is pending.
    WrongContinuation,
    /// A request or boundary must be handled before this operation.
    Busy,
    /// The instance has completed its exit protocol.
    Closed,
}

impl DriveError {
    /// The catalogue entry for this driver refusal.
    ///
    /// ```
    /// use fipe_repl_core::DriveError;
    /// assert_eq!(DriveError::WrongRequest.entry().id, "REP001");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::WrongRequest => &rep::WRONG_REQUEST,
            Self::WrongContinuation => &rep::WRONG_CONTINUATION,
            Self::Busy => &rep::BUSY,
            Self::Closed => &rep::CLOSED,
        }
    }

    /// The diagnostic kind of this refusal.
    ///
    /// ```
    /// use fipe_base::error::Kind;
    /// use fipe_repl_core::DriveError;
    /// assert_eq!(DriveError::Closed.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }

    /// The catalogue label and the reason for the refusal.
    ///
    /// ```
    /// use fipe_repl_core::DriveError;
    /// assert_eq!(DriveError::WrongContinuation.diagnostic().to_string(),
    ///     "error[REP002] repl.wrong-continuation: no pending boundary matches this continuation");
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        fmt::from_fn(move |f| write!(f, "{}: {self}", self.entry().label()))
    }
}

/// The reason alone, for a driver that supplies its own label.
///
/// ```
/// use fipe_repl_core::DriveError;
/// assert_eq!(DriveError::Closed.to_string(), "the REPL has already exited");
/// ```
impl fmt::Display for DriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::WrongRequest => {
                "no pending request matches the reply kind, ID and any file path"
            }
            Self::WrongContinuation => {
                "no pending boundary matches this continuation"
            }
            Self::Busy => "a request, boundary or replay is still pending",
            Self::Closed => "the REPL has already exited",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Out {
    Write(Vec<u8>),
    /// Runtime execution waits for the driver to acknowledge this start.
    Start {
        run: RunId,
        resume: ResumeId,
    },
    /// The driver handles this terminal before acknowledging presentation/next input.
    End {
        run: RunId,
        result: RunEnd,
        resume: ResumeId,
    },
    /// The driver reads this path and answers with [`Repl::file`](crate::Repl::file).
    File {
        id: RequestId,
        path: String,
    },
    /// A host call of the line's run, which the driver lets the host
    /// answer with [`Repl::answer`](crate::Repl::answer); only when it hosts the session
    /// ([`Repl::with_host`](crate::Repl::with_host)).
    Call {
        id: RequestId,
    },
    /// The host parked the call of [`Out::Call`] `id`, which stays
    /// owed: the driver waits ([`Parking::wait`]) and answers it again
    /// with [`Repl::answer`](crate::Repl::answer); only with [`Repl::with_parking`](crate::Repl::with_parking).
    Parked {
        id: RequestId,
    },
    /// Dispose the old session owner before acknowledging this reset;
    /// with [`Repl::with_parking`](crate::Repl::with_parking), run [`Parking::drain`] on the host
    /// first, so its stopped work is joined and the next session binds
    /// afresh.
    Reset {
        reason: ResetReason,
        resume: ResumeId,
    },
    Exit,
}

/// Build the host's offers for each set of checked declarations.
/// See [`Repl::with_host`](crate::Repl::with_host).
pub type OffersOf<H> =
    fn(CheckedDeclarations) -> Result<Offers<'static, H, Reply>, RunError>;

/// [`Parking::dispatch`]: the owed call, and its reply unless parked.
type Dispatch<H> = fn(
    &mut H,
    &mut CheckedMachine<'static, H, Reply>,
    RunLimits,
) -> Result<(CallId, Option<Reply>), RunError>;

/// How a host parks a call instead of blocking the line's run, as
/// functions of the host, as [`OffersOf`] is: [`Repl::with_parking`](crate::Repl::with_parking).
pub struct Parking<H> {
    /// Dispatch the owed call to its handler. Return `None` if the host
    /// parked the call, leaving it owed.
    pub dispatch: Dispatch<H>,
    /// The parked call's reply, over the run's tables, once it is ready.
    pub poll: fn(&mut H, &Tables) -> Option<Reply>,
    /// Block until the parked call may be ready: the driver's, before
    /// it answers [`Out::Parked`].
    pub wait: fn(&H),
    /// Stop the parked operation, whose call is not answered.
    pub abandon: fn(&mut H),
    /// Join the host's stopped work and drop its session bindings: the
    /// driver's, before it resumes [`Out::Reset`].
    pub drain: fn(&mut H),
}

impl<H> Clone for Parking<H> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<H> Copy for Parking<H> {}
