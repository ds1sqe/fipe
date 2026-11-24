//! The natives: the prelude's operations, chosen once per tables by
//! label and, where a label is shared, by the declared type. One that
//! needs no call computes at once; one that calls back is a state in a
//! native frame, moved by [`Pending::step`].
use super::calls::Invoke;
use crate::{
    ir, mir,
    value::{Prelude, Reason, Value},
};
use alloc::vec::Vec;

/// What a native did at one move: the call it waits on, its value,
/// its Fault, or (from the first move only) the frame it becomes.
pub(super) enum Step {
    Call(Invoke),
    /// One private ordered argument guard, using its creator's witnesses.
    AdmitArgument {
        value: Value,
        guard: super::pending::GuardJob,
    },
    Done(Value),
    Fault(Reason),
    Start(super::pending::Pending),
}

/// Original callback families share their invocation slot and supplied arity
/// with admission; selection remains owned by the actual Native enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Callback {
    Map,
    Then,
    Fold,
    Filter,
    Sort,
}
impl Callback {
    pub(crate) const fn parameter(self) -> usize {
        match self {
            Self::Fold => 1,
            _ => 0,
        }
    }
    pub(crate) const fn arity(self) -> usize {
        match self {
            Self::Fold => 2,
            _ => 1,
        }
    }
}

/// What a native reads besides its arguments.
pub(super) struct Ctx<'a> {
    pub(super) program: &'a mir::Program,
    pub(super) tables: &'a ir::Tables,
    pub(super) prelude: &'a Prelude,
    pub(super) natives: &'a Natives,
    pub(super) globals: &'a [Option<Value>],
    /// The type of the call's destination, witnesses in place.
    pub(super) result: Option<&'a ir::Type>,
    /// Full checked invocation, distinct from an ordinary result-only hint.
    pub(super) shape: Option<&'a super::admission::InvocationShape>,
    /// Internal Walk frames can be checked without owning an invocation shape.
    pub(super) checked: bool,
    pub(super) work: &'a super::resource::Work,
}

impl Ctx<'_> {
    pub(super) const fn has_checked_context(&self) -> bool {
        self.checked || self.work.is_bounded()
    }

    pub(super) fn call_function(
        &self,
        function: Value,
        args: Vec<Value>,
        callback: Callback,
    ) -> Step {
        let mut args = crate::value::resource::Values(args);
        debug_assert_eq!(args.0.len(), callback.arity());
        let shape = if self.has_checked_context() {
            let result = (|| {
                let callable = self
                    .shape
                    .and_then(|shape| {
                        shape.parameters().get(callback.parameter())
                    })
                    .ok_or_else(|| {
                        Reason::Host("missing native callback shape".into())
                    })?;
                super::admission::InvocationShape::from_callable(
                    callable,
                    args.0.len(),
                    self.tables,
                    &self.work.independent(),
                )
            })();
            match result {
                Ok(shape) => Some(shape),
                Err(reason) => return Step::Fault(reason),
            }
        } else {
            None
        };
        Step::Call(Invoke::Function(
            function,
            core::mem::take(&mut args.0),
            shape,
        ))
    }

    pub(super) fn parameter(
        &self,
        index: usize,
    ) -> Result<Option<crate::value::resource::Forest>, Reason> {
        if !self.has_checked_context() {
            return Ok(None);
        }
        let ty = self
            .shape
            .and_then(|shape| shape.parameters().get(index))
            .ok_or_else(|| {
                Reason::Host("missing native argument shape".into())
            })?;
        super::resource::materialize(
            ty,
            &[],
            &[],
            self.tables,
            &self.work.independent(),
            &mut Ok,
        )
        .map(Some)
    }
}

/// The meaning a shared label is declared for, where the value alone
/// cannot tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Of {
    Integer,
    F32,
    F64,
    Text,
    Bytes,
    Seq,
    Maybe,
    Result,
    Other,
}

/// One native, by what it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Native {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Cmp,
    Show,
    Len,
    Not,
    Concat,
    Literal(Of),
    Read(Of),
    Zero(Of),
    Default(Of),
    Round,
    Trunc,
    Floor,
    Ceil,
    Sqrt,
    Sin,
    Cos,
    Atan2,
    Hypot,
    Map,
    Pure(Of),
    Then,
    Empty,
    Or,
    Fold,
    Filter,
    Sum,
    First,
    Head,
    Take,
    Fault,
    Log,
    Sequence,
    /// `to` and `try` written as function values (`map to<U8>`): the
    /// value passes, or passes in `Ok`; the target's limits ride on the
    /// function entry the checker attaches, checked at each call.
    To,
    Try,
    Bytes,
    Utf8,
    Lines,
    Words,
    Split,
    Join,
    Lower,
    Upper,
    Flatten,
    Collect,
    Count,
    Sort,
    Drop,
    Last,
    Nth,
    Reverse,
    Enumerate,
    Zip,
    Contains,
    StartsWith,
    EndsWith,
    Replace,
}

/// The dispatch members a walk by tag consults, by index.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Members {
    pub(super) eq: Option<usize>,
    pub(super) cmp: Option<usize>,
    pub(super) show: Option<usize>,
    pub(super) default: Option<usize>,
    pub(super) add: Option<usize>,
    pub(super) zero: Option<usize>,
    pub(super) len: Option<usize>,
    pub(super) read: Option<usize>,
    pub(super) concat: Option<usize>,
}

/// The natives of one tables, by declaration index.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Natives {
    table: Vec<Option<Native>>,
    pub(super) members: Members,
    pub(super) dispatches: usize,
    checked: bool,
}

#[derive(Debug)]
pub enum CheckedNativeError {
    InvalidReference(usize),
    Unknown(usize),
    /// Work was refused; the shared run meter records the cause.
    Work(()),
}

impl Natives {
    /// Construct only the reached intrinsic subset after source correspondence.
    /// Unused declarations are deliberately left uninstalled; runtime uses this
    /// exact table rather than subsequently invoking the legacy eager constructor.
    pub(super) fn checked(
        tables: &ir::Tables,
        used: &[usize],
        work: &super::resource::Work,
    ) -> Result<Self, CheckedNativeError> {
        work.nodes(tables.declarations.len())
            .map_err(|_| CheckedNativeError::Work(()))?;
        work.edges(tables.declarations.len())
            .map_err(|_| CheckedNativeError::Work(()))?;
        let mut table = alloc::vec![None; tables.declarations.len()];
        for &index in used {
            let native = Self::checked_one(tables, index, work)?;
            table[index] = Some(native);
        }
        work.pay(
            u64::try_from(tables.dispatch.len())
                .unwrap_or(u64::MAX)
                .saturating_mul(8),
        )
        .map_err(|_| CheckedNativeError::Work(()))?;
        Ok(Self {
            table,
            members: members(tables),
            dispatches: tables.dispatch.len(),
            checked: true,
        })
    }

    pub(super) fn checked_one(
        tables: &ir::Tables,
        index: usize,
        work: &super::resource::Work,
    ) -> Result<Native, CheckedNativeError> {
        work.pay(1).map_err(|_| CheckedNativeError::Work(()))?;
        let declaration = tables
            .declarations
            .get(index)
            .filter(|declaration| {
                Some(declaration.namespace) == tables.prelude_namespace
            })
            .ok_or(CheckedNativeError::InvalidReference(index))?;
        let mut ty = &declaration.ty;
        while let ir::Type::Function { result, .. } = ty {
            work.nodes(1).map_err(|_| CheckedNativeError::Work(()))?;
            ty = result;
        }
        let kind = checked_of_type(ty, tables)
            .ok_or(CheckedNativeError::InvalidReference(index))?;
        work.pay(u64::try_from(declaration.label.len()).unwrap_or(u64::MAX))
            .map_err(|_| CheckedNativeError::Work(()))?;
        by_label(&declaration.label, kind)
            .ok_or(CheckedNativeError::Unknown(index))
    }

    /// The natives for every declaration of the prelude's namespace.
    ///
    /// # Panics
    /// On a prelude declaration no native answers, a crate defect.
    #[must_use]
    pub fn new(tables: &ir::Tables) -> Self {
        let prelude = tables.prelude_namespace;
        let table = tables
            .declarations
            .iter()
            .map(|declaration| {
                (Some(declaration.namespace) == prelude)
                    .then(|| choose(declaration, tables))
            })
            .collect();
        Self {
            table,
            members: members(tables),
            dispatches: tables.dispatch.len(),
            checked: false,
        }
    }

    /// Whether every prelude declaration has a native.
    #[must_use]
    pub fn covers(&self, tables: &ir::Tables) -> bool {
        let prelude = tables.prelude_namespace;
        tables.declarations.iter().zip(&self.table).all(
            |(declaration, native)| {
                (Some(declaration.namespace) == prelude) == native.is_some()
            },
        )
    }

    /// The native of a declaration; `None` for a host's.
    pub(super) fn get(&self, op: usize) -> Option<Native> {
        self.table.get(op).copied().flatten()
    }

    pub(super) fn of(&self, op: usize) -> Native {
        self.table[op].expect("a prelude declaration")
    }

    pub(super) fn routed(
        &self,
        op: usize,
        tables: &ir::Tables,
    ) -> Result<Option<Native>, Reason> {
        if let Some(native) = self.get(op) {
            return Ok(Some(native));
        }
        if self.checked {
            let declaration = tables.declarations.get(op).ok_or_else(|| {
                Reason::Host("invalid checked intrinsic reference".into())
            })?;
            if Some(declaration.namespace) == tables.prelude_namespace {
                return Err(Reason::Host(
                    "unavailable checked intrinsic".into(),
                ));
            }
        }
        Ok(None)
    }
    pub(super) fn required(
        &self,
        op: usize,
        tables: &ir::Tables,
    ) -> Result<Native, Reason> {
        if !self.checked {
            return Ok(self.of(op));
        }
        self.routed(op, tables)?
            .ok_or_else(|| Reason::Host("expected a checked intrinsic".into()))
    }

    /// Run a native: its value at once, or the frame it starts as.
    ///
    /// # Errors
    /// The reason the native Faults.
    pub(super) fn call(
        &self,
        op: usize,
        args: Vec<Value>,
        ctx: &Ctx<'_>,
    ) -> Result<Step, Reason> {
        super::immediate::immediate(self.of(op), args, ctx)
    }
}

pub(super) fn cmp_member(
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<Option<usize>, Reason> {
    work.proof(
        u64::try_from(tables.dispatch.len())
            .map_err(|_| work.overflow())?
            .checked_mul(8)
            .ok_or_else(|| work.overflow())?,
    )?;
    Ok(members(tables).cmp)
}

pub(super) fn default_member(
    tables: &ir::Tables,
    work: &super::resource::Work,
) -> Result<Option<usize>, Reason> {
    work.proof(
        u64::try_from(tables.dispatch.len())
            .map_err(|_| work.overflow())?
            .checked_mul(8)
            .ok_or_else(|| work.overflow())?,
    )?;
    Ok(members(tables).default)
}

fn members(tables: &ir::Tables) -> Members {
    let member = |label: &str| {
        tables
            .dispatch
            .iter()
            .position(|member| member.label == label)
    };
    Members {
        eq: member("eq"),
        cmp: member("cmp"),
        show: member("show"),
        default: member("default"),
        add: member("add"),
        zero: member("zero"),
        len: member("len"),
        read: member("read"),
        concat: member("concat"),
    }
}

/// The meaning of the last result of a declared type, by label.
fn result_of(ty: &ir::Type, tables: &ir::Tables) -> Of {
    let mut ty = ty;
    while let ir::Type::Function { result, .. } = ty {
        ty = result;
    }
    of_type(ty, tables)
}

pub(super) fn of_type(ty: &ir::Type, tables: &ir::Tables) -> Of {
    checked_of_type(ty, tables).expect("a checked native result type")
}
fn checked_of_type(ty: &ir::Type, tables: &ir::Tables) -> Option<Of> {
    let ir::Type::Meaning { index, arguments } = ty else {
        return Some(Of::Other);
    };
    let label = tables.meanings.get(*index)?.label.as_str();
    Some(match label {
        "Integer" => Of::Integer,
        "F32" => Of::F32,
        "F64" => Of::F64,
        "String" => Of::Text,
        "Maybe" => Of::Maybe,
        "Result" => Of::Result,
        "Vec" | "Deque" => {
            if let [ir::Type::Meaning { index, .. }] = arguments.as_slice() {
                if tables.meanings.get(*index)?.label == "U8" {
                    Of::Bytes
                } else {
                    Of::Seq
                }
            } else {
                Of::Seq
            }
        }
        _ => Of::Other,
    })
}

/// The native of a prelude declaration.
fn choose(declaration: &ir::Declaration, tables: &ir::Tables) -> Native {
    let of = result_of(&declaration.ty, tables);
    by_label(&declaration.label, of).unwrap_or_else(|| {
        unreachable!("no native for the prelude's {}", declaration.label)
    })
}

impl Native {
    pub(super) const fn callback(self) -> Option<Callback> {
        match self {
            Self::Map => Some(Callback::Map),
            Self::Then => Some(Callback::Then),
            Self::Fold => Some(Callback::Fold),
            Self::Filter => Some(Callback::Filter),
            Self::Sort => Some(Callback::Sort),
            _ => None,
        }
    }
}

impl Natives {
    /// Whether a prelude label has a native; the coverage test asks
    /// for every label the prelude declares.
    #[must_use]
    pub fn known(label: &str) -> bool {
        by_label(label, Of::Other).is_some()
    }
}

/// The native a label names, its shared-label kind given.
fn by_label(label: &str, of: Of) -> Option<Native> {
    Some(match label {
        "add" => Native::Add,
        "sub" => Native::Sub,
        "mul" => Native::Mul,
        "div" => Native::Div,
        "rem" => Native::Rem,
        "eq" => Native::Eq,
        "cmp" => Native::Cmp,
        "show" => Native::Show,
        "len" => Native::Len,
        "not" => Native::Not,
        "concat" => Native::Concat,
        "literal" => Native::Literal(of),
        "read" => Native::Read(of),
        "zero" => Native::Zero(of),
        "default" => Native::Default(of),
        "round" => Native::Round,
        "trunc" => Native::Trunc,
        "floor" => Native::Floor,
        "ceil" => Native::Ceil,
        "sqrt" => Native::Sqrt,
        "sin" => Native::Sin,
        "cos" => Native::Cos,
        "atan2" => Native::Atan2,
        "hypot" => Native::Hypot,
        "map" => Native::Map,
        "pure" => Native::Pure(of),
        "then" => Native::Then,
        "empty" => Native::Empty,
        "or" => Native::Or,
        "fold" => Native::Fold,
        "filter" => Native::Filter,
        "sum" => Native::Sum,
        "first" => Native::First,
        "head" => Native::Head,
        "take" => Native::Take,
        "fault" => Native::Fault,
        "log" => Native::Log,
        "sequence" | "from" => Native::Sequence,
        "to" => Native::To,
        "try" => Native::Try,
        "bytes" => Native::Bytes,
        "utf8" => Native::Utf8,
        "lines" => Native::Lines,
        "words" => Native::Words,
        "split" => Native::Split,
        "join" => Native::Join,
        "lower" => Native::Lower,
        "upper" => Native::Upper,
        "flatten" => Native::Flatten,
        "collect" => Native::Collect,
        "count" => Native::Count,
        "sort" => Native::Sort,
        "drop" => Native::Drop,
        "last" => Native::Last,
        "nth" => Native::Nth,
        "reverse" => Native::Reverse,
        "enumerate" => Native::Enumerate,
        "zip" => Native::Zip,
        "contains" => Native::Contains,
        "starts_with" => Native::StartsWith,
        "ends_with" => Native::EndsWith,
        "replace" => Native::Replace,
        _ => return None,
    })
}

#[cfg(test)]
mod checked_table_tests {
    use super::*;
    use crate::admission::{RunLimits, RunMeter};
    use alloc::rc::Rc;

    #[test]
    fn checked_table_uses_actual_selected_subset_and_refuses_unknown() {
        let source = "pub type Integer\npub add: Integer -> Integer -> Integer\npub unknown: () -> Integer\n";
        let mut declarations = crate::decl::Declarations::new();
        declarations.prelude =
            crate::decl::Namespace::parse("prelude", source).unwrap();
        let module = crate::parse::parse(crate::lex::lex(
            "add (unknown ()) (unknown ())",
        ))
        .unwrap();
        let unit = crate::check::check(
            &module,
            &declarations,
            &[],
            crate::check::Options::default(),
        )
        .unwrap();
        let tables = unit.tables();
        let add = tables
            .declarations
            .iter()
            .position(|declaration| declaration.label == "add")
            .unwrap();
        let unknown = tables
            .declarations
            .iter()
            .position(|declaration| declaration.label == "unknown")
            .unwrap();
        let work = super::super::resource::Work::bounded(Rc::new(
            RunMeter::new(RunLimits::default()),
        ));
        let natives = Natives::checked(&tables, &[add], &work).ok().unwrap();
        assert_eq!(natives.get(add), Some(Native::Add));
        assert_eq!(natives.get(unknown), None);
        assert!(
            matches!(Natives::checked(&tables, &[unknown], &work), Err(CheckedNativeError::Unknown(index)) if index == unknown)
        );
    }
}
