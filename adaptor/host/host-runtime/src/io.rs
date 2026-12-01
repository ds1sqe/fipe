//! The Rust owner behind `std.io`: caller budgets over the shared Books.
//! Reader and Writer endpoints and the engine entries are not here yet.
mod budget;
pub use budget::Budget;
pub(crate) use budget::Caller;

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
