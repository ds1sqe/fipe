use crate::codec::{codec_enum, codec_struct};

codec_struct!(super::ExprId { 0 });
codec_struct!(super::PatternId { 0 });
codec_struct!(super::TypeId { 0 });
codec_enum!(super::CallStyle {
    Space,
    Parenthesized
});
codec_enum!(super::BinaryOp {
    Add,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Concat,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
});
codec_enum!(super::PipeOp {
    Plain,
    Good,
    Bad,
    Or,
    And
});
codec_enum!(super::Literal {
    Unit,
    Int {
        negative,
        magnitude,
        radix,
        digits
    },
    Float(a),
    Str { value, raw },
    Affixed(a),
});
