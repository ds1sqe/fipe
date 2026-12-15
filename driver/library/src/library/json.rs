//! Shipped portable JSON sources, with no path or platform dependency.
use super::Source;
/// The 8-module JSON-only profile.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.codec",
        dependencies: &["std.codec"],
    },
    CODEC,
    JSON,
    TYPES,
    SCAN,
    PARSER,
    ENCODER,
    NUMBERS,
];

/// The codec facade over [`JSON`] alone.
pub const CODEC: Source<'static> = Source {
    name: "std.codec",
    text: "pub use self.json",
    dependencies: &["std.codec.json"],
};

/// The JSON facade. Include [`TYPES`], [`SCAN`], [`PARSER`], [`ENCODER`]
/// and [`NUMBERS`] when composing a profile.
pub const JSON: Source<'static> = Source {
    name: "std.codec.json",
    text: include_str!("../../library/std/codec/json.fipe"),
    dependencies: &[
        "std_codec_json_types",
        "std.codec.json.parser",
        "std.codec.json.encoder",
        "std.codec.json.numbers",
    ],
};

/// JSON values, limits and errors shared by all JSON sources.
///
/// ```
/// assert_eq!(fipe_library::library::json::TYPES.name, "std_codec_json_types");
/// ```
pub const TYPES: Source<'static> = Source {
    name: "std_codec_json_types",
    text: include_str!("../../library/std/codec/json/types.fipe"),
    dependencies: &[],
};

/// Shared JSON number scanner and parser state.
///
/// ```
/// assert_eq!(fipe_library::library::json::SCAN.name, "std_codec_json_scan");
/// ```
pub const SCAN: Source<'static> = Source {
    name: "std_codec_json_scan",
    text: include_str!("../../library/std/codec/json/scan.fipe"),
    dependencies: &["std_codec_json_types"],
};

/// Parser for complete JSON documents.
///
/// ```
/// assert_eq!(fipe_library::library::json::PARSER.name, "std.codec.json.parser");
/// ```
pub const PARSER: Source<'static> = Source {
    name: "std.codec.json.parser",
    text: include_str!("../../library/std/codec/json/parser.fipe"),
    dependencies: &["std_codec_json_types", "std_codec_json_scan"],
};

/// JSON output validation and rendering.
///
/// ```
/// assert_eq!(fipe_library::library::json::ENCODER.name, "std.codec.json.encoder");
/// ```
pub const ENCODER: Source<'static> = Source {
    name: "std.codec.json.encoder",
    text: include_str!("../../library/std/codec/json/encoder.fipe"),
    dependencies: &["std_codec_json_types", "std_codec_json_scan"],
};

/// Exact JSON integer conversion.
///
/// ```
/// assert_eq!(fipe_library::library::json::NUMBERS.name, "std.codec.json.numbers");
/// ```
pub const NUMBERS: Source<'static> = Source {
    name: "std.codec.json.numbers",
    text: include_str!("../../library/std/codec/json/numbers.fipe"),
    dependencies: &["std_codec_json_types", "std_codec_json_scan"],
};
