//! Shipped portable JSON sources, with no path or platform dependency.
use super::Source;
/// A JSON-only `std` facade, codec facade and ordinary Fipe implementation.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.codec",
        dependencies: &["std.codec"],
    },
    Source {
        name: "std.codec",
        text: "pub use self.json",
        dependencies: &["std.codec.json"],
    },
    Source {
        name: "std.codec.json",
        text: include_str!("../../library/std/codec/json.fipe"),
        dependencies: &[],
    },
];
