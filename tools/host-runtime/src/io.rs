//! The Rust owner behind `std.io`: caller budgets over the shared Books.
//!
//! With `native-io`, the inline Reader/Writer endpoint is here too; the
//! engine's `io_effects` entries use it.
mod budget;
pub use budget::Budget;
pub(crate) use budget::Caller;
#[cfg(feature = "native-io")]
mod endpoint;
#[cfg(feature = "native-io")]
pub use endpoint::Endpoint;
#[cfg(feature = "native-io")]
pub(crate) use endpoint::{stop, Failure};

use crate::buffer::Dimension;

/// The `io_types.Kind` error kinds, in declaration order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Unavailable,
    Denied,
    Closed,
    Busy,
    InvalidRange,
    Limit(Dimension),
    WouldBlock,
    NoProgress,
    Interrupted,
    UnexpectedEof,
    Native,
    Cancelled,
    TimedOut,
    Protocol,
}

/// The `io_types.Read` outcome: nonempty data, or end of input.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Read {
    Data(Vec<u8>),
    Eof,
}

/// The `io_types.Progress` an error reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    None,
    ReadPrefix { bytes: Vec<u8>, uncertain: bool },
    WritePrefix { accepted: usize, uncertain: bool },
}

/// The `io_types.Error` record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IoError {
    pub kind: Kind,
    pub progress: Progress,
    // Private so that every message passes the cap.
    message: String,
}
impl IoError {
    /// Keep at most 256 bytes of `message`, cut at a UTF-8 boundary.
    // Only the native-io endpoint builds errors so far.
    #[cfg_attr(not(feature = "native-io"), allow(dead_code))]
    pub(crate) fn new(kind: Kind, progress: Progress, message: &str) -> Self {
        let end = message.floor_char_boundary(256);
        Self {
            kind,
            progress,
            message: message[..end].to_owned(),
        }
    }
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}
