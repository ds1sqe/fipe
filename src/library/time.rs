//! Portable time arithmetic and declarations, without clock or timer handlers.

use super::Source;

/// Original Host type and effect declarations, in required registration order.
///
/// Register each `(namespace, text)` with [`crate::decl::Declarations::module`]
/// before preparing [`SOURCES`]: `time_types` first, then `time_effects`, whose
/// signatures import those types. Registration grants no effects.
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
