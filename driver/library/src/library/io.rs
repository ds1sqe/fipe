//! Bounded byte stream declarations, without stream or budget handlers.

use super::Source;

pub use fipe_host_contract::declarations::io::DECLARATIONS;

/// The original io source descriptor, for composing one explicit facade.
///
/// Its Host imports require [`DECLARATIONS`] registered in order; they are not
/// source dependencies and install no stream or budget implementation.
pub const IO: Source<'static> = Source {
    name: "std.io",
    text: include_str!("../../library/std/io.fipe"),
    dependencies: &[],
};
