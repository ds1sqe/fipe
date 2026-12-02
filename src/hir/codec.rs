use crate::codec::{codec_enum, codec_struct};

codec_struct!(super::Pattern { span, kind });
codec_enum!(super::CastRow {
    Number,
    Read,
    Show,
    Codec,
    Bytes
});
codec_enum!(super::Phase {
    Compile,
    Init,
    Eval
});
codec_enum!(super::Frequency {
    Once,
    PerCall,
    PerElement
});
codec_enum!(super::Reason {
    UnknownInput,
    NoRule,
    CompileTimeEvaluation,
    CompileBudget,
});
codec_enum!(super::Ingress {
    Ordinary,
    Data,
    Carried,
    Unknown
});
codec_struct!(super::Assessment {
    ingress,
    namespace,
    span
});
codec_enum!(super::InstantiationTarget {
    Slot(a),
    Definition(a)
});
codec_enum!(super::Type {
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
codec_enum!(super::Predicate {
    Nonzero { when_integer },
    Function { parameter, result },
    All(a),
    Any(a),
    Not(a),
    Test { index, meanings },
});
codec_enum!(super::PatternKind {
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
codec_struct!(super::owned::Forest { 0 });
codec_struct!(super::owned::Predicates { 0 });
codec_enum!(super::host::BodyUse {
    Node(a),
    Row(a)
});
