use crate::codec::{codec_enum, codec_struct};
use crate::typed::lowering::{ConversionMode, Derived, Mode, Rebuild};

codec_struct!(crate::typed::Warning { span, style });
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
codec_enum!(crate::typed::CastRow {
    Number,
    Read,
    Show,
    Codec,
    Bytes,
    Pack,
});
codec_enum!(crate::typed::plan::Frequency {
    Once,
    PerCall,
    PerElement
});
codec_enum!(crate::typed::plan::CheckRole {
    Local,
    CallerReport
});
codec_enum!(crate::typed::plan::Reason {
    UnknownInput,
    NoRule,
    CompileTimeEvaluation,
    CompileBudget,
});
codec_enum!(crate::typed::known::Failure {
    Fault,
    Dependency,
    Never
});
codec_enum!(crate::typed::known::Feed {
    Value(a),
    Returns(a, b),
    Element(a),
});
codec_enum!(super::UseSite {
    Callee(a),
    Access(a, b),
    Pattern(a),
    Cast(a),
    Member(a, b),
    Default(a, b),
});
codec_enum!(crate::typed::plan::Place {
    Binding(a),
    Parameter(a),
    Result,
    Field { owner, name },
    Element,
    Part(a),
    Payload,
});
