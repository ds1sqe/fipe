//! All three portable codecs with the original canonical JSON identity.
use super::{csv, json, yaml, Source};
/// One facade and independent JSON, YAML and CSV source leaves.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.codec",
        dependencies: &["std.codec"],
    },
    Source {
        name: "std.codec",
        text: "pub use self.json\npub use self.yaml\npub use self.csv",
        dependencies: &["std.codec.json", "std.codec.yaml", "std.codec.csv"],
    },
    json::JSON,
    yaml::YAML,
    csv::CSV,
];
