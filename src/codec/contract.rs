use super::{
    codec_enum, codec_struct, Codec, DecodeError, Reader, Result, Writer,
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
codec_struct!(crate::meter::Charges {
    nodes,
    edges,
    members,
    work
});
codec_struct!(crate::token::Affixed {
    prefix,
    form,
    suffix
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
