//! Controlled native byte storage and its retained accounting ownership.
pub use fipe_io::{Accounting, Dimension, Limits, Snapshot};
pub(crate) use fipe_io::{Book, Charge, Ledger};
#[cfg(feature = "native-io")]
mod native_io;
#[cfg(feature = "native-io")]
pub use native_io::Buffer;
#[cfg(feature = "native-io")]
pub(crate) use native_io::{Lease, View};
