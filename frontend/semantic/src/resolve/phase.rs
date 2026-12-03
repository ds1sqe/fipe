use crate::codec::codec_enum;

/// When an expression is ready or an open test runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    Compile,
    Init,
    #[default]
    Eval,
}

codec_enum!(Phase {
    Compile,
    Init,
    Eval
});

impl core::fmt::Display for Phase {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Compile => "compile",
            Self::Init => "init",
            Self::Eval => "eval",
        })
    }
}
