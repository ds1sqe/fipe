use crate::codec::codec_enum;

/// A component reached from the value at an entry site.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Projection {
    Field(usize),
    /// Visit the field only when the value has this constructor.
    CaseField {
        constructor: usize,
        field: usize,
    },
    Part(usize),
    Element,
    /// Good/left payload is zero; the bad/right payload is one.
    Payload(usize),
}

/// The rebuild selected by the checker, never rediscovered by a backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rebuild {
    Direct,
    Wrap,
    Discard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Bool,
    Family,
    Payload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Derived {
    Eq,
    Cmp,
    Show,
    Default,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversionMode {
    Direct,
    Wrap,
    Unwrap,
    Check,
    TryCheck,
}

codec_enum!(Derived {
    Eq,
    Cmp,
    Show,
    Default
});
codec_enum!(Mode {
    Bool,
    Family,
    Payload
});
codec_enum!(Rebuild {
    Direct,
    Wrap,
    Discard
});
codec_enum!(ConversionMode {
    Direct,
    Wrap,
    Unwrap,
    Check,
    TryCheck,
});
