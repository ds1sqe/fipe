//! Checked, indexed input to a backend. Names here are display labels;
//! every executable reference is a table index or a value slot.
mod codec;
pub(crate) mod owned;
pub(crate) mod resource_cache;
use crate::token::{Magnitude, Span};
pub use crate::typed::lowering::{
    ConversionMode, Derived, Mode, Projection, Rebuild,
};
use alloc::{
    boxed::Box, collections::BTreeMap, rc::Rc, string::String, vec::Vec,
};
use core::cell::{Ref, RefCell};

/// A closed transport can supply data at an opaque nominal position. An
/// arbitrary Value provider can also return a packed value there. Carried
/// marks a resource meaning at closed positions only; it is priced in full.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Ingress {
    Ordinary,
    Data,
    Carried,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Assessment {
    pub(crate) ingress: Ingress,
    pub(crate) namespace: usize,
    pub(crate) span: Span,
}

/// One compilation unit. Session units share append-only indexed tables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    pub(crate) tables: Rc<RefCell<Tables>>,
    /// Computed only by whole-file checking, before the unit escapes.
    pub(crate) assessment: Option<Assessment>,
    /// Member definitions added by this session line, delivered even when
    /// only a callable stored by an earlier line can select them. Shared with
    /// source executables for re-targeting; never included in transfer packets.
    pub(crate) written_members: Option<Rc<Vec<usize>>>,
    pub parameters: Vec<usize>,
    pub main: Vec<usize>,
    /// Actual executable open entries. Caller diagnostic projections remain
    /// in `typed::Typed::checks` and do not add duplicate plan entries.
    pub plan: Vec<Entry>,
    /// The entry testing host input against the limit of the last line's
    /// one open spot, when that spot's type has a test.
    pub input: Option<usize>,
}

impl Unit {
    /// Read the tables, including meaning slots filled by later session lines.
    #[must_use]
    pub fn tables(&self) -> Ref<'_, Tables> {
        self.tables.borrow()
    }
}

/// What a withdrawn line had added to the tables: the values and module
/// inits a machine forgets with [`crate::vm::Machine::withdraw`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Withdrawn {
    pub(crate) definitions: usize,
    pub(crate) modules: usize,
    pub(crate) tests: usize,
}

/// Indexed data consumed by a backend without source trees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    pub(crate) instantiations: Vec<Instantiation>,
    pub(crate) host_targets: Vec<IndexedTarget>,
    pub(crate) host_uses: Vec<IndexedUse>,
    pub(crate) host_rows: Vec<IndexedRow>,
    pub(crate) host_checked: Vec<crate::typed::DeclaredExpression>,
    pub(crate) resource_cache: crate::ir::resource_cache::ResourceCache,
    /// Any marked Host declaration, including private and unused types.
    pub has_resources: bool,
    /// Display labels; native authority comes from `prelude_namespace`.
    pub namespaces: Vec<String>,
    /// The actual builtin Prelude namespace, set by checked lowering.
    /// Hand-built tables must set this explicitly to enable builtin semantics.
    pub prelude_namespace: Option<usize>,
    pub keys: Vec<String>,
    pub meanings: Vec<Meaning>,
    pub dispatch: Vec<Dispatch>,
    pub definitions: Vec<Definition>,
    pub declarations: Vec<Declaration>,
    pub modules: Vec<Module>,
    pub tests: Vec<Test>,
    /// Shared entry identities used by Enter nodes across session units.
    pub entries: Vec<Entry>,
    pub nodes: Vec<Node>,
    pub slots: Vec<Slot>,
    /// None is an unfixed session meaning, distinct from a generic parameter.
    pub session_meanings: Vec<Option<Type>>,
    /// The value the compile phase prepared for a node, by node index: a
    /// backend reads it in place of evaluating the node.
    pub prepared: BTreeMap<usize, Constant>,
}

/// Original source use evidence; it never changes hidden-driven evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Instantiation {
    pub(crate) node: usize,
    pub(crate) target: InstantiationTarget,
    pub(crate) row: Option<(usize, usize)>,
    pub(crate) bindings: Rc<InstantiationBindings>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InstantiationTarget {
    Slot(usize),
    Definition(usize),
}
/// Shared immutable roots make ordinary index forks shallow at this seam.
#[derive(Default)]
pub(crate) struct InstantiationBindings {
    pub(crate) parameters: Vec<usize>,
    pub(crate) arguments: crate::ir::owned::Forest,
}
impl core::fmt::Debug for InstantiationBindings {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InstantiationBindings")
            .field("parameters", &self.parameters)
            .field("arguments", &self.arguments.0.len())
            .finish()
    }
}
impl PartialEq for InstantiationBindings {
    fn eq(&self, other: &Self) -> bool {
        self.parameters == other.parameters
            && self.arguments.0.len() == other.arguments.0.len()
            && self
                .arguments
                .0
                .iter()
                .zip(&other.arguments.0)
                .all(|(a, b)| crate::ir::owned::type_equal(a, b))
    }
}
impl Eq for InstantiationBindings {}

/// A value prepared at compile time, as data: no closure, no witness.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Constant {
    Unit,
    Integer {
        negative: bool,
        magnitude: Magnitude,
    },
    /// An `F32` by its bits.
    F32(u32),
    /// An `F64` by its bits.
    F64(u64),
    Text(String),
    /// A `Vec`, a `Deque` or an array.
    Sequence(Vec<Self>),
    Tuple(Vec<Self>),
    Record {
        meaning: usize,
        constructor: usize,
        fields: Vec<Self>,
    },
    /// Resource-free packed data; no checked membership evidence is retained.
    Packed {
        source: Rc<crate::ir::owned::Meaning>,
        target: Rc<crate::ir::owned::Meaning>,
        value: Box<Self>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Slot {
    pub ty: Type,
    pub parameters: Vec<usize>,
    pub hidden: Vec<usize>,
    pub definition: Option<usize>,
    /// The name the source binds this slot to, as the namespace of its
    /// source and the name's span; `None` for a slot the checker made
    /// for a call's spot, a selector's input or a piped value.
    pub name: Option<(usize, Span)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Unit,
    Parameter(usize),
    Session(usize),
    Number(Magnitude),
    Meaning {
        index: usize,
        arguments: Vec<Self>,
    },
    Tuple(Vec<Self>),
    Array {
        element: Box<Self>,
        length: Box<Self>,
    },
    Function {
        parameter: Box<Self>,
        result: Box<Self>,
    },
    Packed(Vec<Self>),
    All(Vec<Self>),
    Not(Box<Self>),
    Sum(Vec<Self>),
}

impl Type {
    /// This type with each of `parameters` replaced by the argument at
    /// its position; a parameter without an argument stays.
    #[must_use]
    pub fn substituted(
        &self,
        parameters: &[usize],
        arguments: &[Self],
    ) -> Self {
        let each = |parts: &[Self]| {
            parts
                .iter()
                .map(|part| part.substituted(parameters, arguments))
                .collect()
        };
        let one =
            |part: &Self| Box::new(part.substituted(parameters, arguments));
        match self {
            Self::Parameter(parameter) => parameters
                .iter()
                .position(|known| known == parameter)
                .and_then(|position| arguments.get(position))
                .map_or_else(|| self.clone(), Clone::clone),
            Self::Unit | Self::Session(_) | Self::Number(_) => self.clone(),
            Self::Meaning {
                index,
                arguments: inner,
            } => Self::Meaning {
                index: *index,
                arguments: each(inner),
            },
            Self::Tuple(parts) => Self::Tuple(each(parts)),
            Self::Packed(parts) => Self::Packed(each(parts)),
            Self::All(parts) => Self::All(each(parts)),
            Self::Sum(parts) => Self::Sum(each(parts)),
            Self::Array { element, length } => Self::Array {
                element: one(element),
                length: one(length),
            },
            Self::Function { parameter, result } => Self::Function {
                parameter: one(parameter),
                result: one(result),
            },
            Self::Not(inner) => Self::Not(one(inner)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meaning {
    pub resource: bool,
    /// Original declaration roles, aligned with parameters; never display-derived.
    pub parameter_kinds: Vec<bool>,
    pub label: String,
    pub namespace: usize,
    pub parameters: Vec<usize>,
    pub constructors: Vec<Constructor>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constructor {
    pub label: String,
    pub fields: Vec<Field>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub ty: Type,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Definition {
    /// Set by lowering for a checked derived-default body; dispatch selection
    /// reads it so a later written member can replace this fallback.
    pub derived_default: bool,
    pub namespace: usize,
    pub label: String,
    pub span: Span,
    pub parameters: Vec<usize>,
    pub hidden: Vec<usize>,
    pub ty: Type,
    pub body: usize,
    pub slot: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Declaration {
    pub namespace: usize,
    pub index: usize,
    pub label: String,
    pub ty: Type,
    /// The entry testing each host reply against the declared result's
    /// own limit; `None` for a prelude native, a generic declaration or
    /// a result without a test.
    pub reply: Option<usize>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    pub label: String,
    pub lines: Vec<usize>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    pub parameters: Vec<usize>,
    pub namespace: usize,
    pub span: Span,
    pub body: usize,
    pub self_slot: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: Vec<crate::typed::lowering::Projection>,
    pub span: Span,
    pub namespace: usize,
    pub label: String,
    pub predicate: Predicate,
    pub phase: Phase,
    pub frequency: Frequency,
    pub reason: Reason,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Compile,
    Init,
    Eval,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frequency {
    Once,
    PerCall,
    PerElement,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    UnknownInput,
    NoRule,
    CompileTimeEvaluation,
    /// The compile phase ran out of its budget: the entry stays open.
    CompileBudget,
}

impl core::fmt::Display for Reason {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::UnknownInput => "unknown input",
            Self::NoRule => "no rule",
            Self::CompileTimeEvaluation => "compile-time evaluation",
            Self::CompileBudget => "compile budget exhausted",
        })
    }
}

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CastRow {
    Number,
    Read,
    Show,
    Codec,
    Bytes,
}

/// A member's indexed runtime choices; labels are for diagnostics only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatch {
    pub label: String,
    pub rows: Vec<DispatchRow>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DispatchRow {
    /// Declared input places in receiver-first adapter order; no reply limit.
    pub input_contract: Option<usize>,
    /// Exact checked callable prototype (projected value for a field).
    pub ty: Type,
    /// Original protocol formal count, only for a declaration.
    pub declared_arity: Option<usize>,
    pub receiver: Type,
    pub receiver_spot: Option<usize>,
    pub argument: Option<Type>,
    pub target: Implementation,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Implementation {
    Field(usize),
    Definition {
        index: usize,
        meanings: Vec<Type>,
    },
    Declared(usize),
    Derived {
        kind: crate::typed::lowering::Derived,
        ty: Type,
    },
}
impl Implementation {
    /// A matching written member replaces a derived fallback, including a
    /// generated default body. A generated body replaces a type-only fallback.
    /// `tables` identifies generated bodies by their definition's flag.
    /// Other ties retain their original order; fields have priority in selection.
    #[must_use]
    pub fn replaces_derived(&self, earlier: &Self, tables: &Tables) -> bool {
        let priority = |target: &Self| match target {
            Self::Derived { .. } => 0,
            Self::Definition { index, .. }
                if tables.definitions[*index].derived_default =>
            {
                1
            }
            _ => 2,
        };
        priority(self) > priority(earlier)
    }
}

/// A generic member reads a value tag or a supplied hidden meaning.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Receiver {
    Value(usize),
    Meaning(Type),
}

/// A gate's checked test composition, including inherited limits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Predicate {
    Nonzero {
        when_integer: bool,
    },
    Function {
        parameter: Box<Self>,
        result: Box<Self>,
    },
    All(Vec<Self>),
    Any(Vec<Self>),
    Not(Box<Self>),
    Test {
        index: usize,
        meanings: Vec<Type>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedUse {
    pub node: usize,
    pub origin: crate::resolve::Origin,
    pub site: crate::typed::contract::UseSite,
    pub usage: crate::typed::contract::ContractUse,
    pub callable: Type,
    pub meanings: Vec<Type>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedTarget {
    pub origin: crate::resolve::Origin,
    pub site: Span,
    pub target: Implementation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IndexedRow {
    pub dispatch: usize,
    pub row: usize,
    pub usage: crate::typed::contract::ContractUse,
    pub callable: Type,
    pub meanings: Vec<Type>,
}
