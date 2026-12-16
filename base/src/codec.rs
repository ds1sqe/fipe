//! A total byte codec for frozen transfer graphs.
//!
//! Numbers and lengths are LEB128, strings are interned per entry in
//! first-use order, and every read is bounds-checked: malformed input is
//! an error, never a panic.
mod contract;
pub mod sha256;

use alloc::{boxed::Box, string::String, vec::Vec};

/// The entry layout version, header and payload; another is refused.
///
/// ```
/// assert_eq!(fipe_base::codec::FORMAT, 4);
/// ```
pub const FORMAT: u64 = 4;
/// Nested products and trees deeper than this neither encode nor decode, so
/// the recursive codec cannot exhaust the stack.
pub const DEPTH: usize = 128;

/// Why bytes were refused. A refusal is a cache miss, never a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The input ended inside a value.
    Truncated,
    /// A tag, length, number or text is out of range or not canonical.
    Malformed,
    /// The payload was written by another layout version.
    Format,
    /// The entry was encoded against a base of another length.
    Base,
    /// Bytes follow the root.
    Trailing,
    /// Nesting exceeds the codec's bound.
    Depth,
    /// The decoded graph failed the transfer reconstruction checks.
    Thaw(crate::meter::transfer::TransferError),
}

/// Result of decoding a value from a frozen transfer graph.
pub type Result<T> = core::result::Result<T, DecodeError>;

/// Encodes values into one byte stream with a shared table of strings.
#[derive(Default)]
pub struct Writer {
    bytes: Vec<u8>,
    depth: usize,
    failed: bool,
    /// The texts written so far, in first-use order.
    strings: Vec<String>,
    /// An open-addressed index into `strings`: zero is empty, else the
    /// position plus one. Its length is a power of two, at least twice
    /// the number of texts.
    slots: Vec<usize>,
}
impl Writer {
    /// Starts an empty stream with no interned strings.
    pub const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            depth: 0,
            failed: false,
            strings: Vec::new(),
            slots: Vec::new(),
        }
    }
    /// Appends one literal byte.
    pub fn byte(&mut self, value: u8) {
        self.bytes.push(value);
    }
    /// Writes an unsigned integer in its shortest LEB128 encoding.
    pub fn uint(&mut self, mut value: u64) {
        loop {
            let low = value.to_le_bytes()[0] & 0x7f;
            value >>= 7;
            if value == 0 {
                self.bytes.push(low);
                return;
            }
            self.bytes.push(low | 0x80);
        }
    }
    /// Encodes a nested value, marking the stream as failed at the depth limit.
    pub fn nest(&mut self, put: impl FnOnce(&mut Self)) {
        if self.depth >= DEPTH {
            self.failed = true;
            return;
        }
        self.depth += 1;
        put(self);
        self.depth -= 1;
    }
    /// A repeated text is written as its table index plus one; zero
    /// introduces a new text.
    pub fn text(&mut self, value: &str) {
        if self.slots.len() < 2 * (self.strings.len() + 1) {
            self.rehash();
        }
        let mask = self.slots.len() - 1;
        let mut at = text_hash(value) & mask;
        while let Some(index) = self.slots[at].checked_sub(1) {
            if self.strings[index] == value {
                self.uint(index as u64 + 1);
                return;
            }
            at = (at + 1) & mask;
        }
        self.slots[at] = self.strings.len() + 1;
        self.uint(0);
        self.uint(value.len() as u64);
        self.bytes.extend_from_slice(value.as_bytes());
        self.strings.push(String::from(value));
    }
    fn rehash(&mut self) {
        let size = (4 * (self.strings.len() + 1)).next_power_of_two();
        self.slots.clear();
        self.slots.resize(size, 0);
        for (index, text) in (1..).zip(&self.strings) {
            let mut at = text_hash(text) & (size - 1);
            while self.slots[at] != 0 {
                at = (at + 1) & (size - 1);
            }
            self.slots[at] = index;
        }
    }
    /// Bytes another writer finished, behind their length.
    pub fn blob(&mut self, bytes: &[u8]) {
        self.uint(bytes.len() as u64);
        self.bytes.extend_from_slice(bytes);
    }
    /// Mark the entry as not encodable, as an unfinished graph node is.
    pub const fn fail(&mut self) {
        self.failed = true;
    }
    /// The bytes, unless a value could not be encoded.
    pub fn finish(self) -> Option<Vec<u8>> {
        (!self.failed).then_some(self.bytes)
    }
}

/// FNV-1a; the index only spreads texts, equality decides.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a hash may drop its high bits"
)]
fn text_hash(text: &str) -> usize {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    });
    (hash ^ (hash >> 32)) as usize
}

/// Decodes values in order and remembers previously decoded strings.
pub struct Reader<'a> {
    bytes: &'a [u8],
    depth: usize,
    strings: Vec<String>,
}
impl<'a> Reader<'a> {
    /// Starts reading at the first byte with an empty string table.
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            depth: 0,
            strings: Vec::new(),
        }
    }
    /// Returns whether the input has been consumed completely.
    pub const fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
    /// Consumes the next literal byte.
    pub fn byte(&mut self) -> Result<u8> {
        let (&first, rest) =
            self.bytes.split_first().ok_or(DecodeError::Truncated)?;
        self.bytes = rest;
        Ok(first)
    }
    /// Only the shortest spelling of each number is accepted.
    pub fn uint(&mut self) -> Result<u64> {
        let mut value = 0_u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            let part = u64::from(byte & 0x7f);
            if shift == 63 && part > 1 {
                return Err(DecodeError::Malformed);
            }
            value |= part << shift;
            if byte & 0x80 == 0 {
                if byte == 0 && shift > 0 {
                    return Err(DecodeError::Malformed);
                }
                return Ok(value);
            }
        }
        Err(DecodeError::Malformed)
    }
    /// Decodes an unsigned integer that fits the platform's index size.
    pub fn size(&mut self) -> Result<usize> {
        usize::try_from(self.uint()?).map_err(|_| DecodeError::Malformed)
    }
    /// A count of items that each take at least one byte.
    pub fn length(&mut self) -> Result<usize> {
        let length = self.size()?;
        if length > self.bytes.len() {
            return Err(DecodeError::Truncated);
        }
        Ok(length)
    }
    /// Decodes a nested value within the codec's depth limit.
    pub fn nest<T>(
        &mut self,
        get: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        if self.depth >= DEPTH {
            return Err(DecodeError::Depth);
        }
        self.depth += 1;
        let value = get(self);
        self.depth -= 1;
        value
    }
    /// The bytes [`Writer::blob`] wrote, undecoded.
    pub fn blob(&mut self) -> Result<&'a [u8]> {
        let length = self.length()?;
        let (bytes, rest) = self.bytes.split_at(length);
        self.bytes = rest;
        Ok(bytes)
    }
    /// Reads an interned string reference or introduces a UTF-8 string.
    pub fn text(&mut self) -> Result<String> {
        let index = self.size()?;
        if index > 0 {
            return self
                .strings
                .get(index - 1)
                .cloned()
                .ok_or(DecodeError::Malformed);
        }
        let length = self.length()?;
        let (text, rest) = self.bytes.split_at(length);
        self.bytes = rest;
        let text =
            core::str::from_utf8(text).map_err(|_| DecodeError::Malformed)?;
        self.strings.push(String::from(text));
        Ok(String::from(text))
    }
}

/// One byte form per owned value. `get` accepts exactly what `put` writes.
#[doc(hidden)]
pub trait Codec: Sized {
    /// Appends the encoded value to the stream.
    fn put(&self, out: &mut Writer);
    /// # Errors
    ///
    /// Truncated, malformed or too deeply nested input.
    fn get(input: &mut Reader<'_>) -> Result<Self>;
}

impl Codec for () {
    fn put(&self, _: &mut Writer) {}
    fn get(_: &mut Reader<'_>) -> Result<Self> {
        Ok(())
    }
}
impl Codec for u8 {
    fn put(&self, out: &mut Writer) {
        out.byte(*self);
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        input.byte()
    }
}
impl Codec for bool {
    fn put(&self, out: &mut Writer) {
        out.byte(u8::from(*self));
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        match input.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(DecodeError::Malformed),
        }
    }
}
impl Codec for u64 {
    fn put(&self, out: &mut Writer) {
        out.uint(*self);
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        input.uint()
    }
}
impl Codec for u32 {
    fn put(&self, out: &mut Writer) {
        out.uint(u64::from(*self));
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        Self::try_from(input.uint()?).map_err(|_| DecodeError::Malformed)
    }
}
impl Codec for usize {
    fn put(&self, out: &mut Writer) {
        out.uint(*self as u64);
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        input.size()
    }
}
impl Codec for i64 {
    fn put(&self, out: &mut Writer) {
        // Zigzag keeps small negative numbers short.
        out.uint(((*self << 1) ^ (*self >> 63)).cast_unsigned());
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        let value = input.uint()?;
        Ok((value >> 1).cast_signed() ^ -(value & 1).cast_signed())
    }
}
impl Codec for String {
    fn put(&self, out: &mut Writer) {
        out.text(self);
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        input.text()
    }
}
impl<T: Codec> Codec for Vec<T> {
    fn put(&self, out: &mut Writer) {
        out.uint(self.len() as u64);
        for value in self {
            value.put(out);
        }
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        let length = input.length()?;
        let mut values = Self::with_capacity(length);
        for _ in 0..length {
            values.push(T::get(input)?);
        }
        Ok(values)
    }
}
impl<T: Codec> Codec for Box<T> {
    fn put(&self, out: &mut Writer) {
        (**self).put(out);
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        T::get(input).map(Self::new)
    }
}
impl<T: Codec> Codec for Option<T> {
    fn put(&self, out: &mut Writer) {
        out.byte(u8::from(self.is_some()));
        if let Some(value) = self {
            value.put(out);
        }
    }
    fn get(input: &mut Reader<'_>) -> Result<Self> {
        Ok(if bool::get(input)? {
            Some(T::get(input)?)
        } else {
            None
        })
    }
}
macro_rules! tuple {
    ($($name:ident:$index:tt),+) => {
        impl<$($name: Codec),+> Codec for ($($name,)+) {
            fn put(&self, out: &mut Writer) {
                $(self.$index.put(out);)+
            }
            fn get(input: &mut Reader<'_>) -> Result<Self> {
                Ok(($($name::get(input)?,)+))
            }
        }
    };
}
tuple!(A:0, B:1);
tuple!(A:0, B:1, C:2);
tuple!(A:0, B:1, C:2, D:3);

/// Fields in declaration order. Fields after `;` are not encoded and decode
/// as their default; a new field fails to compile until it is listed.
#[doc(hidden)]
#[macro_export]
macro_rules! codec_struct {
    ($ty:path { $($field:tt),* $(,)? $(; $($skipped:ident),+)? }) => {
        impl $crate::codec::Codec for $ty {
            #[allow(unused_variables)]
            fn put(&self, out: &mut $crate::codec::Writer) {
                out.nest(|out| {
                    $($crate::codec::Codec::put(&self.$field, out);)*
                });
            }
            #[allow(unused_variables)]
            fn get(
                input: &mut $crate::codec::Reader<'_>,
            ) -> $crate::codec::Result<Self> {
                input.nest(|input| Ok(Self {
                    $($field: $crate::codec::Codec::get(input)?,)*
                    $($($skipped: Default::default(),)+)?
                }))
            }
        }
    };
}
/// Implements the codec for a struct in the listed field order.
#[doc(hidden)]
pub use crate::codec_struct;

/// Variants in declaration order; the tag is the variant's position. The
/// encoder's match is exhaustive, so a new variant fails to compile.
#[doc(hidden)]
#[macro_export]
macro_rules! codec_enum {
    ($ty:path { $($variant:ident $(($($item:ident),+))? $({$($field:ident),+})?),+ $(,)? }) => {
        impl $crate::codec::Codec for $ty {
            fn put(&self, out: &mut $crate::codec::Writer) {
                #[allow(
                    non_camel_case_types,
                    clippy::upper_case_acronyms,
                    clippy::enum_variant_names
                )]
                enum Tag { $($variant),+ }
                out.nest(|out| match self {
                    $(Self::$variant $(($($item),+))? $({$($field),+})? => {
                        out.uint(Tag::$variant as u64);
                        $($($crate::codec::Codec::put($item, out);)+)?
                        $($($crate::codec::Codec::put($field, out);)+)?
                    })+
                });
            }
            fn get(
                input: &mut $crate::codec::Reader<'_>,
            ) -> $crate::codec::Result<Self> {
                #[allow(
                    non_camel_case_types,
                    clippy::upper_case_acronyms,
                    clippy::enum_variant_names
                )]
                enum Tag { $($variant),+ }
                input.nest(|input| {
                    let tag = input.uint()?;
                    $(if tag == Tag::$variant as u64 {
                        $($(let $item = $crate::codec::Codec::get(input)?;)+)?
                        $($(let $field = $crate::codec::Codec::get(input)?;)+)?
                        return Ok(Self::$variant $(($($item),+))? $({$($field),+})?);
                    })+
                    Err($crate::codec::DecodeError::Malformed)
                })
            }
        }
    };
}
/// Implements the codec for an enum using its variant order as tags.
#[doc(hidden)]
pub use crate::codec_enum;
