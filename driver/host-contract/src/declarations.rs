//! Fipe declarations shared by providers and the standard library for time, io and environment effects.

pub mod time {
    /// Original Host type and effect declarations, in required registration order.
    ///
    /// Register each `(namespace, text)` with
    /// [`crate::decl::Declarations::module`](fipe_semantic::decl::Declarations::module)
    /// before preparing `fipe_library::library::time::SOURCES`: `time_types`
    /// first, then `time_effects`, whose signatures import those types.
    /// Registration grants no effects.
    pub const DECLARATIONS: &[(&str, &str)] = &[
        (
            "time_types",
            "pub type Duration: Integer where 0 <= self, self <= 18446744073709551615
pub type Timestamp: Integer where -9223372036854775808 <= self, self <= 9223372036854775807
pub type resource Instant
pub type Error: Eq & Show { Range, Overflow, Order, Domain, Retired, Denied, Unavailable, ClockRollback, Provider }",
        ),
        (
            "time_effects",
            "use time_types.[Duration, Timestamp, Instant, Error]
pub monotonic_now: () -> Result<Instant, Error>
pub wall_now: () -> Result<Timestamp, Error>
pub elapsed: Instant -> Instant -> Result<Duration, Error>
pub sleep: Duration -> Result<(), Error>",
        ),
    ];
}

pub mod io {
    /// Original Host type and effect declarations, in required registration order.
    ///
    /// Register each `(namespace, text)` with
    /// [`crate::decl::Declarations::module`](fipe_semantic::decl::Declarations::module)
    /// before preparing `fipe_library::library::io::IO`: `io_types` first, then
    /// `io_effects`, whose signatures import those types. Registration grants
    /// no effects.
    pub const DECLARATIONS: &[(&str, &str)] = &[
        (
            "io_types",
            "pub type resource Reader
pub type resource Writer
pub type resource Budget
pub type Read { Data(v: Vec<U8>), Eof }
pub type Progress { None, ReadPrefix(bytes: Vec<U8>, uncertain: Bool), WritePrefix(accepted: Natural, uncertain: Bool) }
pub type Dimension: Eq & Show { Tasks, PhysicalJobs, Backings, BackingBytes, Views, CopyBytes, InputBytes, OutputBytes, HandoffBytes, DeliveryBytes, CopiedBytes, InFlightBytes, NativeWrittenBytes, Requests }
pub type Kind: Eq & Show { Unavailable, Denied, Closed, Busy, InvalidRange, Limit(dimension: Dimension), WouldBlock, NoProgress, Interrupted, UnexpectedEof, Native, Cancelled, TimedOut, Protocol }
pub type Error { pub kind: Kind, pub progress: Progress, pub message: String }",
        ),
        (
            "io_effects",
            "use io_types.[Reader, Writer, Budget, Read, Error]
pub read: Reader -> Natural -> Budget -> Result<Read, Error>
pub write: Writer -> Vec<U8> -> Budget -> Result<Natural, Error>
pub flush: Writer -> Budget -> Result<(), Error>
pub write_all: Writer -> Vec<U8> -> Budget -> Result<(), Error>
pub read_exact: Reader -> Natural -> Budget -> Result<Vec<U8>, Error>
pub stdin: () -> Result<Reader, Error>
pub stdout: () -> Result<Writer, Error>
pub stderr: () -> Result<Writer, Error>
pub budget: () -> Result<Budget, Error>",
        ),
    ];
}

pub mod env {
    /// Register the environment namespace with
    /// [`crate::decl::Declarations::module`](fipe_semantic::decl::Declarations::module)
    /// before preparing either source profile.
    pub const DECLARATIONS: &[(&str, &str)] = &[(
        "environment",
        "pub type Error: Eq & Show {
    Unavailable, Denied, InvalidName, InvalidText,
    InvalidPath, LimitExceeded, ProviderFailure
}
pub args: () -> Result<Vec<String>, Error>
pub get: String -> Result<Maybe<String>, Error>
pub vars: () -> Result<Vec<String * String>, Error>
pub cwd: () -> Result<String, Error>",
    )];
}
