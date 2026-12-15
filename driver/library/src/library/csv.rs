//! Portable CSV sources, independent of Host and platform facilities.
use super::Source;
/// The 7-module CSV-only profile.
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
    TYPES,
    PARSER,
    ENCODER,
    NUMBERS,
];

pub(super) const CSV: Source<'static> = Source {
    name: "std.codec.csv",
    text: include_str!("../../library/std/codec/csv.fipe"),
    dependencies: &[
        "std_codec_csv_types",
        "std.codec.csv.parser",
        "std.codec.csv.encoder",
        "std.codec.csv.numbers",
    ],
};

pub(super) const TYPES: Source<'static> = Source {
    name: "std_codec_csv_types",
    text: include_str!("../../library/std/codec/csv/types.fipe"),
    dependencies: &[],
};

pub(super) const PARSER: Source<'static> = Source {
    name: "std.codec.csv.parser",
    text: include_str!("../../library/std/codec/csv/parser.fipe"),
    dependencies: &["std_codec_csv_types"],
};

pub(super) const ENCODER: Source<'static> = Source {
    name: "std.codec.csv.encoder",
    text: include_str!("../../library/std/codec/csv/encoder.fipe"),
    dependencies: &["std_codec_csv_types"],
};

pub(super) const NUMBERS: Source<'static> = Source {
    name: "std.codec.csv.numbers",
    text: include_str!("../../library/std/codec/csv/numbers.fipe"),
    dependencies: &["std_codec_csv_types"],
};
