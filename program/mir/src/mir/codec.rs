use crate::codec::codec_enum;

codec_enum!(super::ReceiverComparison { Other, Eq, Cmp });
codec_enum!(super::Operand {
    Local(a),
    Const(a),
    Capture(a),
    Global(a),
    Hidden(a),
});
codec_enum!(super::Length {
    Fixed(a),
    Hidden(a)
});
