//! Portable YAML sources, independent of Host and platform facilities.
use super::Source;
/// The 10-module YAML-only profile.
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
    TYPES,
    SCALARS,
    SCAN,
    BLOCK_TEXT,
    PARSER,
    ENCODER,
    NUMBERS,
];

pub(super) const YAML: Source<'static> = Source {
    name: "std.codec.yaml",
    text: include_str!("../../library/std/codec/yaml.fipe"),
    dependencies: &[
        "std_codec_yaml_types",
        "std.codec.yaml.parser",
        "std.codec.yaml.encoder",
        "std.codec.yaml.numbers",
    ],
};

pub(super) const TYPES: Source<'static> = Source {
    name: "std_codec_yaml_types",
    text: include_str!("../../library/std/codec/yaml/types.fipe"),
    dependencies: &[],
};

pub(super) const SCALARS: Source<'static> = Source {
    name: "std_codec_yaml_scalars",
    text: include_str!("../../library/std/codec/yaml/scalars.fipe"),
    dependencies: &["std_codec_yaml_types"],
};

pub(super) const SCAN: Source<'static> = Source {
    name: "std_codec_yaml_scan",
    text: include_str!("../../library/std/codec/yaml/scan.fipe"),
    dependencies: &["std_codec_yaml_types", "std_codec_yaml_scalars"],
};

pub(super) const BLOCK_TEXT: Source<'static> = Source {
    name: "std.codec.yaml.parser.block_text",
    text: include_str!("../../library/std/codec/yaml/parser/block_text.fipe"),
    dependencies: &[
        "std_codec_yaml_types",
        "std_codec_yaml_scalars",
        "std_codec_yaml_scan",
    ],
};

pub(super) const PARSER: Source<'static> = Source {
    name: "std.codec.yaml.parser",
    text: include_str!("../../library/std/codec/yaml/parser.fipe"),
    dependencies: &[
        "std_codec_yaml_types",
        "std_codec_yaml_scan",
        "std.codec.yaml.parser.block_text",
    ],
};

pub(super) const ENCODER: Source<'static> = Source {
    name: "std.codec.yaml.encoder",
    text: include_str!("../../library/std/codec/yaml/encoder.fipe"),
    dependencies: &["std_codec_yaml_types", "std_codec_yaml_scalars"],
};

pub(super) const NUMBERS: Source<'static> = Source {
    name: "std.codec.yaml.numbers",
    text: include_str!("../../library/std/codec/yaml/numbers.fipe"),
    dependencies: &["std_codec_yaml_types", "std_codec_yaml_scalars"],
};
