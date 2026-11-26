//! Bounded byte stream declarations, without stream or budget handlers.

use super::Source;

/// Original Host type and effect declarations, in required registration order.
///
/// Register each `(namespace, text)` with [`crate::decl::Declarations::module`]
/// before preparing [`IO`]: `io_types` first, then `io_effects`, whose
/// signatures import those types. Registration grants no effects.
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

/// The original io source descriptor, for composing one explicit facade.
///
/// Its Host imports require [`DECLARATIONS`] registered in order; they are not
/// source dependencies and install no stream or budget implementation.
pub const IO: Source<'static> = Source {
    name: "std.io",
    text: include_str!("../../library/std/io.fipe"),
    dependencies: &[],
};
