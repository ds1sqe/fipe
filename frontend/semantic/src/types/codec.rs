use crate::codec::{codec_enum, codec_struct};

codec_struct!(super::Var { 0 });
codec_struct!(super::TypeName { origin, name });
codec_enum!(super::Lit {
    Int { negative, magnitude },
    Float { whole },
    Text,
    Bytes,
});
codec_enum!(super::Obligation {
    Claim { head, class, dot },
    Member { head, name, ty, dot },
});
codec_enum!(super::Type {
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
codec_struct!(super::SourceTypes { 0 });
