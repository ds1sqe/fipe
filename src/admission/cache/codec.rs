pub(crate) use crate::codec::{codec_enum, codec_struct};
pub use crate::codec::{
    Codec, DecodeError, Reader, Result, Writer, DEPTH, FORMAT,
};
use alloc::vec::Vec;

// Only the canonical spelling, with no high zero limb, decodes.
impl Codec for crate::token::Magnitude {
    fn put(&self, out: &mut Writer) {
        self.limbs.put(out);
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        let limbs = Vec::<u64>::get(input)?;
        if limbs.last() == Some(&0) {
            return Err(DecodeError::Malformed);
        }
        Ok(Self { limbs })
    }
}

codec_struct!(crate::token::Span { start, end });
codec_struct!(crate::ast::ExprId { 0 });
codec_struct!(crate::ast::PatternId { 0 });
codec_struct!(crate::ast::TypeId { 0 });
codec_struct!(crate::types::Var { 0 });
codec_struct!(crate::types::TypeName { origin, name });
codec_struct!(crate::admission::Charges {
    nodes,
    edges,
    members,
    work
});
codec_struct!(crate::compile::admission::HiddenRole {
    length,
    receiver,
    callable
});
codec_struct!(crate::token::Affixed {
    prefix,
    form,
    suffix
});
codec_struct!(crate::ir::Pattern { span, kind });
codec_struct!(crate::typed::Warning { span, style });
codec_enum!(crate::ast::CallStyle {
    Space,
    Parenthesized
});
codec_enum!(crate::ast::BinaryOp {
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
codec_enum!(crate::ast::PipeOp {
    Plain,
    Good,
    Bad,
    Or,
    And
});
codec_enum!(crate::ir::Derived {
    Eq,
    Cmp,
    Show,
    Default
});
codec_enum!(crate::ir::Mode {
    Bool,
    Family,
    Payload
});
codec_enum!(crate::ir::Rebuild {
    Direct,
    Wrap,
    Discard
});
codec_enum!(crate::ir::CastRow {
    Number,
    Read,
    Show,
    Codec,
    Bytes
});
codec_enum!(crate::ir::ConversionMode {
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
codec_enum!(crate::limits::Phase {
    Compile,
    Init,
    Eval
});
codec_enum!(crate::limits::Frequency {
    Once,
    PerCall,
    PerElement
});
codec_enum!(crate::limits::CheckRole {
    Local,
    CallerReport
});
codec_enum!(crate::limits::Reason {
    UnknownInput,
    NoRule,
    CompileTimeEvaluation,
    CompileBudget,
});
codec_enum!(crate::ir::Phase {
    Compile,
    Init,
    Eval
});
codec_enum!(crate::ir::Frequency {
    Once,
    PerCall,
    PerElement
});
codec_enum!(crate::ir::Reason {
    UnknownInput,
    NoRule,
    CompileTimeEvaluation,
    CompileBudget,
});
codec_enum!(crate::mir::ReceiverComparison { Other, Eq, Cmp });
codec_enum!(crate::ir::Ingress {
    Ordinary,
    Data,
    Carried,
    Unknown
});
codec_struct!(crate::ir::Assessment {
    ingress,
    namespace,
    span
});
codec_enum!(crate::mir::Operand {
    Local(a),
    Const(a),
    Capture(a),
    Global(a),
    Hidden(a),
});
codec_enum!(crate::mir::Length {
    Fixed(a),
    Hidden(a)
});
codec_enum!(crate::limits::known::Failure {
    Fault,
    Dependency,
    Never
});
codec_enum!(crate::limits::known::Feed {
    Value(a),
    Returns(a, b),
    Element(a),
});
codec_enum!(crate::admission::UseSite {
    Callee(a),
    Access(a, b),
    Pattern(a),
    Cast(a),
    Member(a, b),
    Default(a, b),
});
codec_enum!(crate::admission::BodyUse {
    Node(a),
    Row(a)
});
codec_enum!(crate::ir::InstantiationTarget {
    Slot(a),
    Definition(a)
});
codec_enum!(crate::resolve::Origin {
    This,
    Prelude,
    Commands,
    Host(a),
    File(a),
    Line(a),
});
codec_enum!(crate::limits::Place {
    Binding(a),
    Parameter(a),
    Result,
    Field { owner, name },
    Element,
    Part(a),
    Payload,
});
codec_enum!(crate::types::Lit {
    Int { negative, magnitude },
    Float { whole },
    Text,
    Bytes,
});
codec_enum!(crate::types::Obligation {
    Claim { head, class, dot },
    Member { head, name, ty, dot },
});
codec_enum!(crate::ast::Literal {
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
codec_enum!(crate::token::Written {
    Int {
        negative,
        magnitude,
        radix,
        digits
    },
    Float(a),
    Digits { negative, digits },
    Text { value, raw },
});
codec_enum!(crate::types::Type {
    Unit,
    Number(a),
    Var(a),
    Rigid(a),
    Named { name, arguments },
    Sum(a),
    Tuple(a),
    Either(a),
    Both(a),
    Not(a),
    Limited { name, meaning },
    Array { element, length },
    Function { parameter, result },
});
codec_enum!(crate::ir::Type {
    Unit,
    Parameter(a),
    Session(a),
    Number(a),
    Meaning { index, arguments },
    Tuple(a),
    Array { element, length },
    Function { parameter, result },
    Packed(a),
    All(a),
    Not(a),
    Sum(a),
});
codec_enum!(crate::ir::Predicate {
    Nonzero { when_integer },
    Function { parameter, result },
    All(a),
    Any(a),
    Not(a),
    Test { index, meanings },
});
codec_enum!(crate::ir::PatternKind {
    Any,
    Slot(a),
    Literal {
        value,
        equality,
        self_spot
    },
    Constructor {
        meaning,
        constructor,
        parts
    },
    Record {
        meaning,
        constructor,
        fields
    },
    Side { good, payload },
    Gate { predicate, payload },
    Tag { meaning, payload },
    List(a),
    Tuple(a),
});
codec_struct!(crate::types::SourceTypes { 0 });
codec_struct!(crate::value::resource::Forest { 0 });
codec_struct!(crate::value::resource::Predicates { 0 });
codec_struct!(crate::admission::producer::Patterns { 0 });
