//! Checked, indexed input to a backend. Names here are display labels;
//! every executable reference is a table index or a value slot.
mod codec;
#[doc(hidden)]
pub mod host;
mod lowering;
#[doc(hidden)]
pub mod origin;
#[doc(hidden)]
pub mod owned;
#[doc(hidden)]
pub mod resource_cache;
#[doc(hidden)]
pub mod sum;
mod tree;
use crate::token::{Magnitude, Span};
use alloc::{
    boxed::Box, collections::BTreeMap, rc::Rc, string::String, vec::Vec,
};
use core::cell::{Ref, RefCell};
pub use host::HostContracts;
pub use lowering::{ConversionMode, Derived, Mode, Projection, Rebuild};
pub use tree::{Arm, Form, Kind, Node, Pattern, PatternKind, Supply};

/// A closed transport can supply data at an opaque nominal position.
/// A handler using Value transport can also return a packed value there. Carried
/// marks a resource meaning at closed positions only; it is priced in full.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[doc(hidden)]
pub enum Ingress {
    Ordinary,
    Data,
    Carried,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct Assessment {
    pub ingress: Ingress,
    pub namespace: usize,
    pub span: Span,
}

/// One compilation unit. Session units share append-only indexed tables.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unit {
    #[doc(hidden)]
    pub tables: Rc<RefCell<Tables>>,
    /// Computed only by whole-file checking, before the unit escapes.
    #[doc(hidden)]
    pub assessment: Option<Assessment>,
    /// Member definitions added by this session line, delivered even when
    /// only a callable stored by an earlier line can select them. Shared with
    /// source executables for re-targeting; never included in transfer packets.
    #[doc(hidden)]
    pub written_members: Option<Rc<Vec<usize>>>,
    /// How many file modules the tables had with this unit. A later line can
    /// add more before the unit is compiled; those are not its own to run.
    #[doc(hidden)]
    pub modules: usize,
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
/// inits a machine forgets with `vm::Machine::withdraw`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Withdrawn {
    #[doc(hidden)]
    pub definitions: usize,
    #[doc(hidden)]
    pub modules: usize,
    #[doc(hidden)]
    pub tests: usize,
}

/// Indexed data consumed by a backend without source trees.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tables {
    #[doc(hidden)]
    pub instantiations: Vec<Instantiation>,
    #[doc(hidden)]
    pub host: crate::hir::host::HostSlot,
    #[doc(hidden)]
    pub resource_cache: crate::hir::resource_cache::ResourceCache,
    /// Any marked Host declaration, including private and unused types.
    pub has_resources: bool,
    /// Display labels; native authority comes from `prelude_namespace`.
    pub namespaces: Vec<String>,
    /// The actual builtin Prelude namespace, set by checked lowering.
    /// Hand-built tables must set this explicitly to enable builtin semantics.
    pub prelude_namespace: Option<usize>,
    /// The namespace of the entry program, set by checked lowering for
    /// `Origin::This`. Its label is `main`, but a host or file module may
    /// carry that label too; only this mark tells the entry. Hand-built
    /// tables with no mark have no entry: every namespace is then an
    /// ordinary module. A session line keeps its own label and is not marked.
    pub entry_namespace: Option<usize>,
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

impl Tables {
    /// Whether this namespace is the entry program, by the mark and never by
    /// the label `main`.
    ///
    /// ```
    /// use fipe_hir::hir::Tables;
    /// let tables = Tables {
    ///     namespaces: vec!["main".into(), "main".into()],
    ///     entry_namespace: Some(0),
    ///     ..Tables::default()
    /// };
    /// assert!(tables.is_entry_namespace(0));
    /// assert!(!tables.is_entry_namespace(1));
    /// // Without a mark nothing is the entry.
    /// assert!(!Tables::default().is_entry_namespace(0));
    /// ```
    #[must_use]
    pub fn is_entry_namespace(&self, index: usize) -> bool {
        self.entry_namespace == Some(index)
    }

    /// Whether this namespace belongs to a file module. A display name
    /// alone cannot distinguish a file from the entry or a declaration.
    ///
    /// ```
    /// use fipe_hir::hir::{Module, Tables};
    /// let tables = Tables {
    ///     namespaces: vec!["main".into(), "main".into()],
    ///     modules: vec![Module { namespace: 1, label: "main".into(), lines: vec![] }],
    ///     ..Tables::default()
    /// };
    /// assert!(!tables.is_file_namespace(0));
    /// assert!(tables.is_file_namespace(1));
    /// ```
    #[must_use]
    pub fn is_file_namespace(&self, index: usize) -> bool {
        self.modules.iter().any(|module| module.namespace == index)
    }
}

/// Original source use evidence; it never changes hidden-driven evaluation.
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub struct Instantiation {
    pub node: usize,
    pub target: InstantiationTarget,
    pub row: Option<(usize, usize)>,
    pub bindings: Rc<InstantiationBindings>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum InstantiationTarget {
    Slot(usize),
    Definition(usize),
}
/// Shared immutable roots make ordinary index forks shallow at this seam.
#[derive(Default)]
#[doc(hidden)]
pub struct InstantiationBindings {
    pub parameters: Vec<usize>,
    pub arguments: crate::hir::owned::Forest,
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
                .all(|(a, b)| crate::hir::owned::type_equal(a, b))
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
        source: Rc<crate::hir::owned::Meaning>,
        target: Rc<crate::hir::owned::Meaning>,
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
    /// The file's namespace index distinguishes it from an entry or
    /// host declaration with the same label.
    ///
    /// ```
    /// use fipe_hir::hir::Module;
    /// let file = Module { namespace: 1, label: "main".into(), lines: vec![] };
    /// assert_eq!(file.namespace, 1);
    /// ```
    pub namespace: usize,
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
    pub path: Vec<crate::hir::Projection>,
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

#[deny(clippy::wildcard_enum_match_arm)]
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
    Definition { index: usize, meanings: Vec<Type> },
    Declared(usize),
    Derived { kind: crate::hir::Derived, ty: Type },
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

#[cfg(test)]
mod meter_cache_tests;
