use crate::codec::{codec_enum, codec_struct};

codec_enum!(super::BodyUse {
    Node(a),
    Row(a)
});
codec_struct!(super::copier::Patterns { 0 });
