//! Portable YAML sources, independent of Host and platform facilities.
use super::Source;
/// The three-module YAML-only profile.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.codec",
        dependencies: &["std.codec"],
    },
    Source {
        name: "std.codec",
        text: "pub use self.yaml",
        dependencies: &["std.codec.yaml"],
    },
    YAML,
];
pub(super) const YAML: Source<'static> = Source {
    name: "std.codec.yaml",
    text: include_str!("../../library/std/codec/yaml.fipe"),
    dependencies: &[],
};
