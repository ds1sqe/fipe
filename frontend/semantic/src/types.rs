//! The type representation of [types.md]: types, schemes, substitution
//! and unification. Nothing here reads syntax; inference does.
//!
//! [types.md]: https://github.com/ds1sqe/fipe/blob/develop/Documentation/spec/03-types.md
mod codec;
mod consistency;
mod copy;
mod display;
mod unify;

pub use display::Beside;

use crate::hir::sum::{normalize_sum, SumTerm, TermKind, TypeLimit, TypeWork};
use crate::{resolve::Origin, token::Span};
use alloc::{boxed::Box, string::String, vec::Vec};
#[cfg(test)]
use copy::equal_types;
use copy::{contains_type, copy_type};

/// An inference variable, an index into a [`Subst`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Var(pub u32);

/// A declared type's identity: where it was declared and its name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct TypeName {
    pub origin: Origin,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Unit,
    /// A literal number argument of a holding or container.
    Number(crate::token::Magnitude),
    Var(Var),
    /// A rigid variable, written in an annotation.
    Rigid(String),
    Named {
        name: TypeName,
        arguments: Vec<Self>,
    },
    /// Canonical sum: sorted variables followed by a nonzero constant.
    Sum(Vec<Self>),
    Tuple(Vec<Self>),
    Either(Vec<Self>),
    Both(Vec<Self>),
    Not(Box<Self>),
    Limited {
        name: Box<Self>,
        meaning: Box<Self>,
    },
    Array {
        element: Box<Self>,
        length: Box<Self>,
    },
    Function {
        parameter: Box<Self>,
        result: Box<Self>,
    },
}

#[derive(Default)]
#[doc(hidden)]
pub struct SourceTypes(pub Vec<Type>);
impl SourceTypes {
    pub fn drain(ty: &mut Type) {
        drop(Self(alloc::vec![core::mem::replace(ty, Type::Unit)]));
    }
}
impl Drop for SourceTypes {
    fn drop(&mut self) {
        use Type as T;
        while let Some(ty) = self.0.pop() {
            match ty {
                T::Named { arguments, .. }
                | T::Sum(arguments)
                | T::Tuple(arguments)
                | T::Either(arguments)
                | T::Both(arguments) => self.0.extend(arguments),
                T::Not(inner) => self.0.push(*inner),
                T::Limited { name, meaning } => {
                    self.0.push(*name);
                    self.0.push(*meaning);
                }
                T::Array { element, length } => {
                    self.0.push(*element);
                    self.0.push(*length);
                }
                T::Function { parameter, result } => {
                    self.0.push(*parameter);
                    self.0.push(*result);
                }
                T::Unit | T::Number(_) | T::Var(_) | T::Rigid(_) => {}
            }
        }
    }
}

impl AsMut<Vec<Type>> for SourceTypes {
    fn as_mut(&mut self) -> &mut Vec<Type> {
        &mut self.0
    }
}

impl SumTerm for Type {
    fn classify(&self) -> TermKind<'_> {
        match self {
            Self::Sum(parts) => TermKind::Sum(parts.len()),
            Self::Number(number) => TermKind::Number(number),
            Self::Rigid(name) => TermKind::Other(name.len()),
            _ => TermKind::Other(1),
        }
    }

    fn into_parts(self) -> Vec<Self> {
        let Self::Sum(parts) = self else {
            unreachable!("sum term")
        };
        parts
    }

    fn from_number(number: crate::token::Magnitude) -> Self {
        Self::Number(number)
    }

    fn from_sum(parts: Vec<Self>) -> Self {
        Self::Sum(parts)
    }

    fn number_order(&self, other: &Self) -> core::cmp::Ordering {
        number_order(self, other)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum LengthState {
    Settled,
    Ambiguous,
    Inconsistent,
}

impl Type {
    pub(crate) fn children(&self) -> impl DoubleEndedIterator<Item = &Self> {
        let (parts, first, second): (&[Self], _, _) = match self {
            Self::Named { arguments, .. }
            | Self::Sum(arguments)
            | Self::Tuple(arguments)
            | Self::Either(arguments)
            | Self::Both(arguments) => (arguments, None, None),
            Self::Function { parameter, result } => {
                (&[], Some(parameter.as_ref()), Some(result.as_ref()))
            }
            Self::Array { element, length } => {
                (&[], Some(element.as_ref()), Some(length.as_ref()))
            }
            Self::Limited { name, meaning } => {
                (&[], Some(name.as_ref()), Some(meaning.as_ref()))
            }
            Self::Not(inner) => (&[], Some(inner.as_ref()), None),
            Self::Unit | Self::Var(_) | Self::Number(_) | Self::Rigid(_) => {
                (&[], None, None)
            }
        };
        parts.iter().chain(first).chain(second)
    }

    /// Normalize addition without evaluating a program.
    ///
    /// # Panics
    ///
    /// Never: ordinary type work has no quota.
    #[must_use]
    pub fn sum(parts: Vec<Self>) -> Self {
        normalize_sum(SourceTypes(parts), &mut TypeWork::ordinary())
            .expect("ordinary type operations have no quota")
            .0
            .pop()
            .expect("one sum")
    }

    /// A constant number argument, when this number has no variables.
    #[must_use]
    pub const fn number(&self) -> Option<&crate::token::Magnitude> {
        if let Self::Number(n) = self {
            Some(n)
        } else {
            None
        }
    }
    #[must_use]
    pub fn named(origin: Origin, name: &str, arguments: Vec<Self>) -> Self {
        Self::Named {
            name: TypeName {
                origin,
                name: String::from(name),
            },
            arguments,
        }
    }

    #[must_use]
    pub fn function(parameter: Self, result: Self) -> Self {
        Self::Function {
            parameter: Box::new(parameter),
            result: Box::new(result),
        }
    }

    /// The meaning used when binding an inference variable. Limits belong
    /// to declared places, including places nested inside a container.
    ///
    /// # Panics
    ///
    /// Never: ordinary type work has no quota.
    #[must_use]
    pub fn without_limits(&self) -> Self {
        copy_type(self, None, true, &mut TypeWork::ordinary())
            .expect("ordinary type operations have no quota")
            .0
            .pop()
            .expect("one copied type")
    }

    /// The inference variables in this type, in order of appearance.
    pub fn variables(&self, out: &mut Vec<Var>) {
        match self {
            Self::Unit | Self::Number(_) | Self::Rigid(_) => {}
            Self::Var(var) => {
                if !out.contains(var) {
                    out.push(*var);
                }
            }
            Self::Named { arguments, .. } => {
                for argument in arguments {
                    argument.variables(out);
                }
            }
            Self::Not(inner) => inner.variables(out),
            Self::Sum(parts)
            | Self::Tuple(parts)
            | Self::Either(parts)
            | Self::Both(parts) => {
                for p in parts {
                    p.variables(out);
                }
            }
            Self::Limited { name, .. } => name.variables(out),
            Self::Array { element, length } => {
                element.variables(out);
                length.variables(out);
            }
            Self::Function { parameter, result } => {
                parameter.variables(out);
                result.variables(out);
            }
        }
    }

    /// This type with the declarations of the module it was typed in,
    /// `Origin::This`, named by `origin`: how a file module's or an
    /// accepted line's types keep their identity outside it.
    #[must_use]
    pub fn rehome(&self, origin: &Origin) -> Self {
        self.renamed(&Origin::This, origin)
    }

    /// The inverse of [`Self::rehome`]: `origin`'s declarations named
    /// as its own module names them, for an expression typed in it.
    #[must_use]
    pub fn unhome(&self, origin: &Origin) -> Self {
        self.renamed(origin, &Origin::This)
    }

    fn renamed(&self, from: &Origin, to: &Origin) -> Self {
        let renamed = |ty: &Self| ty.renamed(from, to);
        match self {
            Self::Named { name, arguments } => Self::Named {
                name: TypeName {
                    origin: if name.origin == *from {
                        to.clone()
                    } else {
                        name.origin.clone()
                    },
                    name: name.name.clone(),
                },
                arguments: arguments.iter().map(renamed).collect(),
            },
            Self::Sum(parts) => Self::sum(parts.iter().map(renamed).collect()),
            Self::Tuple(parts) => {
                Self::Tuple(parts.iter().map(renamed).collect())
            }
            Self::Either(parts) => {
                Self::Either(parts.iter().map(renamed).collect())
            }
            Self::Both(parts) => {
                Self::Both(parts.iter().map(renamed).collect())
            }
            Self::Not(inner) => Self::Not(Box::new(renamed(inner))),
            Self::Limited { name, meaning } => Self::Limited {
                name: Box::new(renamed(name)),
                meaning: Box::new(renamed(meaning)),
            },
            Self::Array { element, length } => Self::Array {
                element: Box::new(renamed(element)),
                length: Box::new(renamed(length)),
            },
            Self::Function { parameter, result } => {
                Self::function(renamed(parameter), renamed(result))
            }
            Self::Unit | Self::Number(_) | Self::Var(_) | Self::Rigid(_) => {
                self.clone()
            }
        }
    }

    /// Whether `var` occurs in this type.
    ///
    /// # Panics
    ///
    /// Never: ordinary type work has no quota.
    #[must_use]
    pub fn contains(&self, var: Var) -> bool {
        contains_type(self, var, &mut TypeWork::ordinary())
            .expect("ordinary type operations have no quota")
    }
}

/// A member required of a type not yet known, `a.name: t`, found at
/// the dot `dot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Obligation {
    Claim {
        head: Type,
        class: Type,
        dot: Span,
    },
    Member {
        head: Type,
        name: String,
        ty: Type,
        dot: Span,
    },
}

impl Obligation {
    /// The head whose member is required.
    #[must_use]
    pub const fn subject(&self) -> &Type {
        match self {
            Self::Member { head: ty, .. } | Self::Claim { head: ty, .. } => ty,
        }
    }

    /// The same obligation with `f` applied to each of its types.
    #[must_use]
    pub fn map(&self, mut f: impl FnMut(&Type) -> Type) -> Self {
        match self {
            Self::Claim { head, class, dot } => Self::Claim {
                head: f(head),
                class: f(class),
                dot: *dot,
            },
            Self::Member {
                head,
                name,
                ty,
                dot,
            } => Self::Member {
                head: f(head),
                name: name.clone(),
                ty: f(ty),
                dot: *dot,
            },
        }
    }

    /// The inference variables of its types, in order of appearance.
    pub fn variables(&self, out: &mut Vec<Var>) {
        match self {
            Self::Claim { head, class, .. } => {
                head.variables(out);
                class.variables(out);
            }
            Self::Member { head, ty, .. } => {
                head.variables(out);
                ty.variables(out);
            }
        }
    }
}

/// A numeric literal whose type is left to a variable or a rigid name.
#[derive(Clone, Debug, PartialEq, Eq)]
#[doc(hidden)]
pub enum Lit {
    /// `magnitude` is `None` past `u64`, outside every width.
    Int {
        negative: bool,
        magnitude: crate::token::Magnitude,
    },
    /// `whole` is the integer the spelling denotes exactly, if any.
    Float {
        whole: Option<(bool, crate::token::Magnitude)>,
    },
    Text,
    Bytes,
}

impl Lit {
    /// The form of a written literal; `None` for `()` and an affix that
    /// is not bytes.
    pub(crate) fn of(literal: &crate::ast::Literal) -> Option<Self> {
        use crate::ast::Literal;
        Some(match literal {
            Literal::Int {
                negative,
                magnitude,
                ..
            } => Self::Int {
                negative: *negative,
                magnitude: magnitude.clone(),
            },
            Literal::Float(text) => Self::Float {
                whole: crate::token::Magnitude::whole_of_fraction(text),
            },
            Literal::Str { .. } => Self::Text,
            Literal::Affixed(a) if crate::resolve::bytes(a).is_some() => {
                Self::Bytes
            }
            Literal::Unit | Literal::Affixed(_) => return None,
        })
    }
}

/// `∀ variables. obligations ⇒ ty`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scheme {
    pub variables: Vec<Var>,
    pub obligations: Vec<Obligation>,
    #[doc(hidden)]
    pub literals: Vec<(Type, Lit, Span)>,
    pub ty: Type,
}

impl Scheme {
    /// A type quantified over nothing.
    #[must_use]
    pub const fn mono(ty: Type) -> Self {
        Self {
            variables: Vec::new(),
            obligations: Vec::new(),
            literals: Vec::new(),
            ty,
        }
    }

    /// The scheme with its module's declarations named by `origin`
    /// ([`Type::rehome`]).
    #[must_use]
    pub fn rehome(&self, origin: &Origin) -> Self {
        Self {
            variables: self.variables.clone(),
            obligations: self
                .obligations
                .iter()
                .map(|obligation| obligation.map(|ty| ty.rehome(origin)))
                .collect(),
            literals: self
                .literals
                .iter()
                .map(|(ty, form, span)| {
                    (ty.rehome(origin), form.clone(), *span)
                })
                .collect(),
            ty: self.ty.rehome(origin),
        }
    }

    /// Quantify over every variable of the applied type and obligations
    /// that is not free in the environment (BIND).
    #[must_use]
    pub fn generalize(
        ty: &Type,
        obligations: &[Obligation],
        environment: &[Var],
        subst: &Subst,
    ) -> Self {
        let ty = subst.apply(ty);
        let obligations: Vec<_> = obligations
            .iter()
            .map(|obligation| obligation.map(|ty| subst.apply(ty)))
            .collect();
        let mut variables = Vec::new();
        ty.variables(&mut variables);
        for obligation in &obligations {
            obligation.variables(&mut variables);
        }
        variables.retain(|var| !environment.contains(var));
        Self {
            variables,
            obligations,
            literals: Vec::new(),
            ty,
        }
    }

    /// Replace every quantified variable with a fresh one (VAR).
    #[must_use]
    pub fn instantiate(&self, subst: &mut Subst) -> (Type, Vec<Obligation>) {
        let fresh: Vec<_> = self
            .variables
            .iter()
            .map(|var| (*var, Type::Var(subst.fresh())))
            .collect();
        let ty = replace(&self.ty, &fresh);
        let obligations = self
            .obligations
            .iter()
            .map(|obligation| obligation.map(|ty| replace(ty, &fresh)))
            .collect();
        (ty, obligations)
    }
}

/// `ty` with each listed variable replaced.
#[doc(hidden)]
#[must_use]
pub fn replace(ty: &Type, fresh: &[(Var, Type)]) -> Type {
    match ty {
        Type::Var(var) => fresh
            .iter()
            .find(|(old, _)| old == var)
            .map_or_else(|| ty.clone(), |(_, new)| new.clone()),
        Type::Unit | Type::Number(_) | Type::Rigid(_) => ty.clone(),
        Type::Named { name, arguments } => Type::Named {
            name: name.clone(),
            arguments: arguments.iter().map(|a| replace(a, fresh)).collect(),
        },
        Type::Sum(parts) => {
            Type::sum(parts.iter().map(|p| replace(p, fresh)).collect())
        }
        Type::Tuple(parts) => {
            Type::Tuple(parts.iter().map(|p| replace(p, fresh)).collect())
        }
        Type::Either(parts) => {
            Type::Either(parts.iter().map(|p| replace(p, fresh)).collect())
        }
        Type::Both(parts) => {
            Type::Both(parts.iter().map(|p| replace(p, fresh)).collect())
        }
        Type::Not(inner) => Type::Not(Box::new(replace(inner, fresh))),
        Type::Limited { name, meaning } => Type::Limited {
            name: Box::new(replace(name, fresh)),
            meaning: Box::new(replace(meaning, fresh)),
        },
        Type::Array { element, length } => Type::Array {
            element: Box::new(replace(element, fresh)),
            length: Box::new(replace(length, fresh)),
        },
        Type::Function { parameter, result } => {
            Type::function(replace(parameter, fresh), replace(result, fresh))
        }
    }
}

/// Why two types did not unify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mismatch {
    DepthLimit,
    Different {
        expected: Type,
        actual: Type,
    },
    /// `a` against a type containing `a`: no finite solution.
    Occurs {
        variable: Var,
        ty: Type,
    },
}

/// The solved variables so far.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Subst {
    bindings: Vec<Option<Type>>,
    lengths: Lengths,
    /// The variables solved since the outermost open mark, oldest first,
    /// so a trial can be undone without a copy of the bindings.
    trail: Vec<Var>,
    marks: usize,
}

impl Drop for Subst {
    fn drop(&mut self) {
        for binding in &mut self.bindings {
            if let Some(ty) = binding.take() {
                drop(SourceTypes(alloc::vec![ty]));
            }
        }
    }
}
// The saved equations and solutions, without live trial bookkeeping, as
// `copied_using` keeps them.
impl crate::codec::Codec for Subst {
    fn put(&self, out: &mut crate::codec::Writer) {
        self.bindings.put(out);
        self.lengths.0.put(out);
    }
    fn get(input: &mut crate::codec::Reader<'_>) -> crate::codec::Result<Self> {
        let bindings = Vec::get(input)?;
        let lengths = Lengths(Vec::get(input)?);
        Ok(Self {
            bindings,
            lengths,
            trail: Vec::new(),
            marks: 0,
        })
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Lengths(Vec<(Type, Type)>);
impl Drop for Lengths {
    fn drop(&mut self) {
        drain_lengths(&mut self.0);
    }
}
fn drain_lengths(lengths: &mut Vec<(Type, Type)>) {
    for (left, right) in lengths.drain(..) {
        drop(SourceTypes(alloc::vec![left]));
        drop(SourceTypes(alloc::vec![right]));
    }
}

/// Where a trial of a [`Subst`] began ([`Subst::mark`]).
pub(crate) struct SubstMark {
    count: usize,
    trail: usize,
    lengths: Lengths,
}

impl Subst {
    /// A substitution over `bindings`, one per variable from `Var(0)`.
    #[must_use]
    pub(crate) const fn from_bindings(bindings: Vec<Option<Type>>) -> Self {
        Self {
            bindings,
            lengths: Lengths(Vec::new()),
            trail: Vec::new(),
            marks: 0,
        }
    }

    /// Begin a trial: what is solved or made from here can be undone by
    /// [`Self::restore`] or kept by [`Self::keep`], in nesting order.
    pub(crate) fn mark(&mut self) -> SubstMark {
        self.marks += 1;
        SubstMark {
            count: self.bindings.len(),
            trail: self.trail.len(),
            lengths: self.lengths.clone(),
        }
    }

    /// Keep what a trial solved.
    pub(crate) fn keep(&mut self, _mark: SubstMark) {
        self.marks -= 1;
        if self.marks == 0 {
            self.trail.clear();
        }
    }

    /// Undo what a trial solved and made.
    pub(crate) fn restore(&mut self, mut mark: SubstMark) {
        for var in self.trail.drain(mark.trail..) {
            if let Some(binding) = self.bindings.get_mut(var.0 as usize) {
                if let Some(ty) = binding.take() {
                    drop(SourceTypes(alloc::vec![ty]));
                }
            }
        }
        for ty in self.bindings.drain(mark.count..).flatten() {
            drop(SourceTypes(alloc::vec![ty]));
        }
        self.lengths = core::mem::take(&mut mark.lengths);
        self.marks -= 1;
        if self.marks == 0 {
            self.trail.clear();
        }
    }

    /// Solve `var`, unsolved so far, as `ty`.
    fn bind(&mut self, var: Var, ty: Type) {
        if self.marks > 0 {
            self.trail.push(var);
        }
        self.bindings[var.0 as usize] = Some(ty);
    }

    /// Each variable's solution, from `Var(0)`.
    #[must_use]
    #[doc(hidden)]
    pub fn bindings(&self) -> &[Option<Type>] {
        &self.bindings
    }

    /// Deferred numeric equations, without live trial bookkeeping.
    #[doc(hidden)]
    #[must_use]
    pub fn saved_lengths(&self) -> &[(Type, Type)] {
        &self.lengths.0
    }

    /// How many variables it has made.
    #[must_use]
    pub(crate) fn count(&self) -> u32 {
        u32::try_from(self.bindings.len()).unwrap_or(u32::MAX)
    }

    /// Which variables are solved, from `Var(0)`.
    #[must_use]
    pub(crate) fn solved(&self) -> Vec<bool> {
        self.bindings.iter().map(Option::is_some).collect()
    }

    /// The solutions made since `solved` was taken, with the module's
    /// own declarations named by `origin` ([`Type::rehome`]): what an
    /// expression typed inside that module solved for its user.
    pub(crate) fn rehome_since(&mut self, solved: &[bool], origin: &Origin) {
        for (index, binding) in self.bindings.iter_mut().enumerate() {
            if solved.get(index).copied().unwrap_or(false) {
                continue;
            }
            if let Some(ty) = binding {
                *ty = ty.rehome(origin);
            }
        }
    }

    /// A new inference variable.
    ///
    /// # Panics
    ///
    /// Never: ordinary type work has no quota.
    pub fn fresh(&mut self) -> Var {
        self.fresh_using(&mut TypeWork::ordinary())
            .expect("ordinary type operations have no quota")
    }

    /// The type with every solved variable replaced, to a fixed point.
    ///
    /// # Panics
    ///
    /// Never: ordinary type work has no quota.
    #[must_use]
    pub fn apply(&self, ty: &Type) -> Type {
        copy_type(ty, Some(self), false, &mut TypeWork::ordinary())
            .expect("ordinary type operations have no quota")
            .0
            .pop()
            .expect("one applied type")
    }

    #[doc(hidden)]
    pub fn fresh_using(
        &mut self,
        work: &mut TypeWork<'_>,
    ) -> Result<Var, TypeLimit> {
        let index = if work.charge.is_some() {
            u32::try_from(self.bindings.len()).map_err(|_| TypeLimit)?
        } else {
            u32::try_from(self.bindings.len()).unwrap_or(u32::MAX)
        };
        work.reserve(1, 1, 1)?;
        self.bindings.push(None);
        Ok(Var(index))
    }
    #[doc(hidden)]
    pub fn apply_using(
        &self,
        ty: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<SourceTypes, TypeLimit> {
        copy_type(ty, Some(self), false, work)
    }

    /// Byte literal defaulting retains its nested U8 place shape.
    /// Ordinary variable binding still erases limits.
    pub(crate) fn default_bytes(&mut self, var: Var, ty: Type) {
        debug_assert_eq!(self.apply(&Type::Var(var)), Type::Var(var));
        self.bind(var, ty);
    }

    fn get(&self, var: Var) -> Option<&Type> {
        self.bindings.get(var.0 as usize).and_then(Option::as_ref)
    }
}

fn number_order(a: &Type, b: &Type) -> core::cmp::Ordering {
    match (a, b) {
        (Type::Var(a), Type::Var(b)) => a.cmp(b),
        (Type::Rigid(a), Type::Rigid(b)) => a.cmp(b),
        (Type::Var(_), _) => core::cmp::Ordering::Less,
        (_, Type::Var(_)) => core::cmp::Ordering::Greater,
        _ => core::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
#[path = "types_source_operation_tests.rs"]
mod source_operation_tests;

#[cfg(test)]
#[path = "types_consistency_query_tests.rs"]
mod consistency_query_tests;
