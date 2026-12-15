//! All three portable codecs under one std facade.
use super::{csv, json, yaml, Source};
/// All 21 modules for the combined JSON, YAML and CSV profile.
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
    json::TYPES,
    json::SCAN,
    json::PARSER,
    json::ENCODER,
    json::NUMBERS,
    yaml::YAML,
    yaml::TYPES,
    yaml::SCALARS,
    yaml::SCAN,
    yaml::BLOCK_TEXT,
    yaml::PARSER,
    yaml::ENCODER,
    yaml::NUMBERS,
    csv::CSV,
    csv::TYPES,
    csv::PARSER,
    csv::ENCODER,
    csv::NUMBERS,
];
