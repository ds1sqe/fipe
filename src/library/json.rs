//! Shipped portable JSON sources, with no path or platform dependency.
use super::Source;
/// A JSON-only `std` facade, codec facade and ordinary Fipe implementation.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.codec",
        dependencies: &["std.codec"],
    },
    CODEC,
    JSON,
];

/// The codec facade over [`JSON`] alone, for composing one explicit facade.
pub const CODEC: Source<'static> = Source {
    name: "std.codec",
    text: "pub use self.json",
    dependencies: &["std.codec.json"],
};

/// The original JSON implementation descriptor, for composing one explicit facade.
pub const JSON: Source<'static> = Source {
    name: "std.codec.json",
    text: include_str!("../../library/std/codec/json.fipe"),
    dependencies: &[],
};
