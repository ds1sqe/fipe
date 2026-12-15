//! Portable bounded source collections with no mandatory Host dependency.
use super::{json, Source};

const DS: Source<'static> = Source {
    name: "std.ds",
    text: "pub use ds_limits as limits\npub use self.dict\npub use self.set\npub use self.queue\npub use self.heap",
    dependencies: &["ds_limits", "std.ds.dict", "std.ds.set", "std.ds.queue", "std.ds.heap"],
};
const LIMITS: Source<'static> = Source {
    name: "ds_limits",
    text: include_str!("../../library/std/ds/limits.fipe"),
    dependencies: &[],
};
const DICT: Source<'static> = Source {
    name: "std.ds.dict",
    text: include_str!("../../library/std/ds/dict.fipe"),
    dependencies: &["ds_limits"],
};
const SET: Source<'static> = Source {
    name: "std.ds.set",
    text: include_str!("../../library/std/ds/set.fipe"),
    dependencies: &["ds_limits"],
};
const QUEUE: Source<'static> = Source {
    name: "std.ds.queue",
    text: include_str!("../../library/std/ds/queue.fipe"),
    dependencies: &["ds_limits"],
};
const HEAP: Source<'static> = Source {
    name: "std.ds.heap",
    text: include_str!("../../library/std/ds/heap.fipe"),
    dependencies: &["ds_limits"],
};

/// Exact seven-module collection profile; prepare the `std` root.
pub const SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.ds",
        dependencies: &["std.ds"],
    },
    DS,
    LIMITS,
    DICT,
    SET,
    QUEUE,
    HEAP,
];
/// The 14-module collections and JSON profile with one `std` facade.
pub const JSON_SOURCES: &[Source<'static>] = &[
    Source {
        name: "std",
        text: "pub use self.ds\npub use self.codec",
        dependencies: &["std.ds", "std.codec"],
    },
    DS,
    LIMITS,
    DICT,
    SET,
    QUEUE,
    HEAP,
    json::CODEC,
    json::JSON,
    json::TYPES,
    json::SCAN,
    json::PARSER,
    json::ENCODER,
    json::NUMBERS,
];
