use super::{CastRow, Phase, Predicate, Receiver, Type};
use crate::token::{Magnitude, Span};
use alloc::{boxed::Box, string::String, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub namespace: usize,
    pub span: Span,
    pub ty: Type,
    pub kind: Kind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Timing {
        phase: Phase,
        value: usize,
    },
    /// Callable adapter for a statically selected explicit conversion.
    Convert {
        callee: Option<usize>,
        mode: crate::typed::lowering::ConversionMode,
        from: Type,
        to: Type,
        parameter: Predicate,
        target: Predicate,
    },
    Literal {
        form: Form,
        reader: Option<usize>,
    },
    Local {
        slot: usize,
        meanings: Vec<Type>,
    },
    Capture {
        slot: usize,
        meanings: Vec<Type>,
    },
    Definition {
        index: usize,
        meanings: Vec<Type>,
    },
    Declared(usize),
    Derived {
        kind: crate::typed::lowering::Derived,
        ty: Type,
    },
    Construct {
        meaning: usize,
        constructor: usize,
        fields: Vec<usize>,
    },
    Constructor {
        meaning: usize,
        constructor: usize,
        /// Physical field index for each callable spot.
        fields: Vec<usize>,
    },
    Ordering {
        value: usize,
        accepted: Vec<usize>,
    },
    Field {
        value: usize,
        index: usize,
    },
    Tuple(Vec<usize>),
    Array(Vec<usize>),
    Repeat {
        value: usize,
        length: Type,
    },
    Dispatch {
        receiver: Receiver,
        member: usize,
    },
    Call {
        callee: usize,
        slots: Vec<usize>,
        supplies: Vec<Supply>,
        defaults: Vec<(usize, usize)>,
        open: Vec<usize>,
    },
    Function {
        parameters: Vec<usize>,
        hidden: Vec<usize>,
        captures: Vec<usize>,
        arms: Vec<Arm>,
    },
    If {
        condition: usize,
        then_body: usize,
        else_body: usize,
    },
    Block(Vec<usize>),
    Bind {
        pattern: Pattern,
        value: usize,
    },
    With {
        key: usize,
        value: usize,
        body: usize,
    },
    Lift {
        pattern: Pattern,
        value: usize,
        body: usize,
        rebuild: crate::typed::lowering::Rebuild,
    },
    Pipe {
        left: usize,
        stage: usize,
    },
    Marked {
        good: bool,
        left: usize,
        stage: usize,
        rebuild: crate::typed::lowering::Rebuild,
    },
    Or {
        mode: crate::typed::lowering::Mode,
        left: usize,
        right: usize,
    },
    And {
        mode: crate::typed::lowering::Mode,
        rebuild: Option<crate::typed::lowering::Rebuild>,
        left: usize,
        right: usize,
    },
    Cast {
        operation: Option<usize>,
        row: CastRow,
        from: Type,
        to: Type,
        value: usize,
    },
    Pack {
        tag: Type,
        value: usize,
    },
    Enter {
        entry: usize,
        value: usize,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Supply {
    pub spot: usize,
    pub value: usize,
    pub element: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arm {
    pub span: Span,
    pub patterns: Vec<Pattern>,
    pub guard: Option<usize>,
    pub body: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern {
    pub span: Span,
    pub kind: PatternKind,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PatternKind {
    Any,
    Slot(usize),
    Literal {
        value: usize,
        equality: usize,
        self_spot: usize,
    },
    Constructor {
        meaning: usize,
        constructor: usize,
        parts: Vec<Pattern>,
    },
    Record {
        meaning: usize,
        constructor: usize,
        fields: Vec<(usize, Pattern)>,
    },
    Side {
        good: bool,
        payload: Option<Box<Pattern>>,
    },
    Gate {
        predicate: Predicate,
        payload: Box<Pattern>,
    },
    Tag {
        meaning: usize,
        payload: Box<Pattern>,
    },
    List(Vec<Pattern>),
    Tuple(Vec<Pattern>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    Unit,
    Whole {
        negative: bool,
        magnitude: Magnitude,
        radix: u8,
        digits: usize,
    },
    Fraction {
        negative: bool,
        digits: Magnitude,
        exponent_negative: bool,
        exponent: Magnitude,
    },
    Text(String),
    Bytes(Vec<u8>),
}
