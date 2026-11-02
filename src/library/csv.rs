//! Portable CSV sources, independent of Host and platform facilities.
use super::Source;
/// The three-module CSV-only profile.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.codec",
        dependencies: &["std.codec"],
    },
    Source {
        name: "std.codec",
        text: "pub use self.csv",
        dependencies: &["std.codec.csv"],
    },
    CSV,
];
pub(super) const CSV: Source<'static> = Source {
    name: "std.codec.csv",
    text: include_str!("../../library/std/codec/csv.fipe"),
    dependencies: &[],
};
