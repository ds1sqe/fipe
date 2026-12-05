//! Portable time arithmetic and declarations, without clock or timer handlers.

use super::Source;

pub use fipe_host_contract::declarations::time::DECLARATIONS;

/// The time-only `std` facade and its ordinary Fipe implementation.
///
/// Register [`DECLARATIONS`] in order, then pass these sources to
/// [`super::prepare`] with the `std` root. Pure arithmetic needs no handlers;
/// reachable effects require separately installed entries.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.time",
        dependencies: &["std.time"],
    },
    TIME,
];

/// The original time source descriptor, for composing one explicit facade.
///
/// Its Host imports require [`DECLARATIONS`] registered in order; they are not
/// source dependencies and install no clock or timer implementation.
pub const TIME: Source<'static> = Source {
    name: "std.time",
    text: include_str!("../../library/std/time.fipe"),
    dependencies: &[],
};
