//! A total byte codec for frozen transfer graphs. Numbers and lengths are
//! LEB128, strings are interned per entry in first-use order, and every
//! read is bounds-checked: malformed input is an error, never a panic.
use alloc::{boxed::Box, string::String, vec::Vec};

/// The entry layout version, header and payload; another is refused.
pub const FORMAT: u64 = 3;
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
    Thaw(crate::admission::TransferError),
}

pub type Result<T> = core::result::Result<T, DecodeError>;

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
    pub const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            depth: 0,
            failed: false,
            strings: Vec::new(),
            slots: Vec::new(),
        }
    }
    pub fn byte(&mut self, value: u8) {
        self.bytes.push(value);
    }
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

pub struct Reader<'a> {
    bytes: &'a [u8],
    depth: usize,
    strings: Vec<String>,
    /// Decoded text bytes still allowed; `None` for the trusted cache.
    text: Option<usize>,
}
impl<'a> Reader<'a> {
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            depth: 0,
            strings: Vec::new(),
            text: None,
        }
    }
    /// A reader that refuses to decode more than `text` bytes of text,
    /// counting each repeated text again, before it copies them.
    #[cfg(feature = "checkpoint")]
    pub const fn bounded(bytes: &'a [u8], text: usize) -> Self {
        Self {
            bytes,
            depth: 0,
            strings: Vec::new(),
            text: Some(text),
        }
    }
    /// The decoded text bytes a bounded reader still allows.
    #[cfg(feature = "checkpoint")]
    pub const fn text_left(&self) -> Option<usize> {
        self.text
    }
    fn spend(&mut self, length: usize) -> Result<()> {
        if let Some(left) = &mut self.text {
            *left = left.checked_sub(length).ok_or_else(|| {
                DecodeError::Thaw(
                    crate::admission::TransferError::LimitExceeded {
                        bound: crate::admission::TransferBound::Payload,
                        at: crate::admission::Locator::default(),
                    },
                )
            })?;
        }
        Ok(())
    }
    pub const fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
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
    pub fn text(&mut self) -> Result<String> {
        let index = self.size()?;
        if index > 0 {
            let length = self
                .strings
                .get(index - 1)
                .ok_or(DecodeError::Malformed)?
                .len();
            self.spend(length)?;
            return Ok(self.strings[index - 1].clone());
        }
        let length = self.length()?;
        self.spend(length)?;
        let (text, rest) = self.bytes.split_at(length);
        self.bytes = rest;
        let text =
            core::str::from_utf8(text).map_err(|_| DecodeError::Malformed)?;
        self.strings.push(String::from(text));
        Ok(String::from(text))
    }
}

/// One byte form per owned value. `get` accepts exactly what `put` writes.
pub trait Codec: Sized {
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
macro_rules! codec_struct {
    ($ty:path { $($field:tt),* $(,)? $(; $($skipped:ident),+)? }) => {
        impl $crate::admission::cache::Codec for $ty {
            #[allow(unused_variables)]
            fn put(&self, out: &mut $crate::admission::cache::Writer) {
                out.nest(|out| {
                    $($crate::admission::cache::Codec::put(&self.$field, out);)*
                });
            }
            #[allow(unused_variables)]
            fn get(
                input: &mut $crate::admission::cache::Reader<'_>,
            ) -> $crate::admission::cache::codec::Result<Self> {
                input.nest(|input| Ok(Self {
                    $($field: $crate::admission::cache::Codec::get(input)?,)*
                    $($($skipped: Default::default(),)+)?
                }))
            }
        }
    };
}
pub(crate) use codec_struct;

/// Variants in declaration order; the tag is the variant's position. The
/// encoder's match is exhaustive, so a new variant fails to compile.
macro_rules! codec_enum {
    ($ty:path { $($variant:ident $(($($item:ident),+))? $({$($field:ident),+})?),+ $(,)? }) => {
        impl $crate::admission::cache::Codec for $ty {
            fn put(&self, out: &mut $crate::admission::cache::Writer) {
                #[allow(
                    non_camel_case_types,
                    clippy::upper_case_acronyms,
                    clippy::enum_variant_names
                )]
                enum Tag { $($variant),+ }
                out.nest(|out| match self {
                    $(Self::$variant $(($($item),+))? $({$($field),+})? => {
                        out.uint(Tag::$variant as u64);
                        $($($crate::admission::cache::Codec::put($item, out);)+)?
                        $($($crate::admission::cache::Codec::put($field, out);)+)?
                    })+
                });
            }
            fn get(
                input: &mut $crate::admission::cache::Reader<'_>,
            ) -> $crate::admission::cache::codec::Result<Self> {
                #[allow(
                    non_camel_case_types,
                    clippy::upper_case_acronyms,
                    clippy::enum_variant_names
                )]
                enum Tag { $($variant),+ }
                input.nest(|input| {
                    let tag = input.uint()?;
                    $(if tag == Tag::$variant as u64 {
                        $($(let $item = $crate::admission::cache::Codec::get(input)?;)+)?
                        $($(let $field = $crate::admission::cache::Codec::get(input)?;)+)?
                        return Ok(Self::$variant $(($($item),+))? $({$($field),+})?);
                    })+
                    Err($crate::admission::cache::DecodeError::Malformed)
                })
            }
        }
    };
}
pub(crate) use codec_enum;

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
codec_enum!(crate::compile::resources::Ingress {
    Ordinary,
    Data,
    Carried,
    Unknown
});
codec_struct!(crate::compile::resources::Assessment {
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
