use crate::codec::codec_enum;
use alloc::string::String;

/// Where a declaration lives.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The module being resolved.
    This,
    Prelude,
    /// The host's command namespace.
    Commands,
    /// A host module, by name.
    Host(String),
    /// A file module supplied to `resolve`, by stem.
    File(String),
    /// A declaration of a session's accepted line, by its index.
    Line(usize),
}

codec_enum!(Origin {
    This,
    Prelude,
    Commands,
    Host(a),
    File(a),
    Line(a),
});
