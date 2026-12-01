//! The type representation of [types.md]: types, schemes, substitution
//! and unification. Nothing here reads syntax; inference does.
//!
//! [types.md]: https://github.com/ds1sqe/fipe/blob/develop/Documentation/spec/03-types.md

use crate::{resolve::Origin, token::Span};
use alloc::{boxed::Box, string::String, vec::Vec};
use core::fmt;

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
pub(crate) struct SourceTypes(pub(crate) Vec<Type>);
impl SourceTypes {
    pub(crate) fn drain(ty: &mut Type) {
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

/// Allocation/work policy for the original type operations, independent of a VM.
pub(crate) struct TypeWork<'a> {
    charge: Option<&'a mut dyn FnMut(usize, usize, u64) -> Result<(), ()>>,
}
impl<'a> TypeWork<'a> {
    pub(crate) fn ordinary() -> Self {
        Self { charge: None }
    }
    pub(crate) fn bounded(
        charge: &'a mut dyn FnMut(usize, usize, u64) -> Result<(), ()>,
    ) -> Self {
        Self {
            charge: Some(charge),
        }
    }
    fn reserve(
        &mut self,
        nodes: usize,
        edges: usize,
        work: u64,
    ) -> Result<(), TypeLimit> {
        self.charge.as_mut().map_or(Ok(()), |charge| {
            charge(nodes, edges, work).map_err(|()| TypeLimit)
        })
    }
    fn extent(
        &mut self,
        nodes: usize,
        edges: usize,
        work: usize,
    ) -> Result<(), TypeLimit> {
        self.reserve(nodes, edges, u64::try_from(work).map_err(|_| TypeLimit)?)
    }
}
#[derive(Debug)]
pub(crate) struct TypeLimit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LengthState {
    Settled,
    Ambiguous,
    Inconsistent,
}

#[derive(Debug)]
enum SolveFailure {
    Limit(TypeLimit),
    Mismatch(Box<Mismatch>),
}
impl From<TypeLimit> for SolveFailure {
    fn from(limit: TypeLimit) -> Self {
        Self::Limit(limit)
    }
}

fn different(
    expected: &Type,
    actual: &Type,
    work: &mut TypeWork<'_>,
) -> Result<(), SolveFailure> {
    let mut expected = copy_type(expected, None, false, work)?;
    let mut actual = copy_type(actual, None, false, work)?;
    work.reserve(1, 0, 1)?;
    Err(SolveFailure::Mismatch(Box::new(Mismatch::Different {
        expected: expected.0.pop().expect("expected type"),
        actual: actual.0.pop().expect("actual type"),
    })))
}
fn occurs(
    var: Var,
    mut ty: SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<(), SolveFailure> {
    work.reserve(1, 0, 1)?;
    Err(SolveFailure::Mismatch(Box::new(Mismatch::Occurs {
        variable: var,
        ty: ty.0.pop().expect("occurring type"),
    })))
}
fn discard_mismatch(mismatch: &mut Mismatch) {
    match mismatch {
        Mismatch::Different { expected, actual } => {
            SourceTypes::drain(expected);
            SourceTypes::drain(actual);
        }
        Mismatch::Occurs { ty, .. } => SourceTypes::drain(ty),
        Mismatch::DepthLimit => (),
    }
}

fn take_children(owner: &mut SourceTypes) {
    match owner.0.pop().expect("parent type") {
        Type::Named { arguments, .. }
        | Type::Tuple(arguments)
        | Type::Either(arguments) => owner.0 = arguments,
        Type::Function { parameter, result } => {
            owner.0.extend([*parameter, *result]);
        }
        Type::Array { element, length } => owner.0.extend([*element, *length]),
        _ => unreachable!("matched structural source type"),
    }
}

fn magnitude_work(
    left: &crate::token::Magnitude,
    right: &crate::token::Magnitude,
    work: &mut TypeWork<'_>,
) -> Result<(), TypeLimit> {
    if work.charge.is_some() {
        let limbs = left
            .bit_length()
            .max(right.bit_length())
            .div_ceil(64)
            .checked_add(1)
            .ok_or(TypeLimit)?;
        work.extent(1, limbs, limbs.checked_mul(4).ok_or(TypeLimit)?)?;
    }
    Ok(())
}
fn sum_terms(
    root: &Type,
    work: &mut TypeWork<'_>,
) -> Result<(SourceTypes, crate::token::Magnitude), TypeLimit> {
    let mut pending = copy_type(root, None, false, work)?;
    if matches!(pending.0.first(), Some(Type::Sum(_))) {
        let Type::Sum(parts) = pending.0.pop().expect("sum root") else {
            unreachable!()
        };
        pending.0 = parts;
    }
    work.reserve(1, 0, 0)?;
    let mut names = SourceTypes::default();
    let mut constant = crate::token::Magnitude::default();
    // Original terms are processed in source/canonical order, not stack order.
    work.extent(0, 0, pending.0.len())?;
    pending.0.reverse();
    while let Some(part) = pending.0.last() {
        work.reserve(0, 0, 1)?;
        let added = if let Type::Number(number) = part {
            magnitude_work(&constant, number, work)?;
            Some(constant.add(number))
        } else {
            work.reserve(0, 1, 1)?;
            None
        };
        match pending.0.pop().expect("sum term") {
            Type::Number(_) => constant = added.expect("constant term"),
            other => names.0.push(other),
        }
    }
    Ok((names, constant))
}

pub(crate) fn normalize_sum(
    mut pending: SourceTypes,
    work: &mut TypeWork<'_>,
) -> Result<SourceTypes, TypeLimit> {
    work.reserve(1, 0, 0)?;
    let mut terms = SourceTypes::default();
    let mut constant = crate::token::Magnitude::default();
    while let Some(part) = pending.0.last() {
        work.reserve(0, 0, 1)?;
        let added = match part {
            Type::Sum(parts) => {
                work.extent(0, parts.len(), parts.len())?;
                None
            }
            Type::Number(number) => {
                if work.charge.is_some() {
                    let extent = constant
                        .bit_length()
                        .max(number.bit_length())
                        .div_ceil(64)
                        .checked_add(1)
                        .ok_or(TypeLimit)?;
                    work.extent(
                        1,
                        extent,
                        extent.checked_mul(3).ok_or(TypeLimit)?,
                    )?;
                }
                Some(constant.add(number))
            }
            _ => {
                work.reserve(0, 1, 1)?;
                None
            }
        };
        match pending.0.pop().expect("pending sum term") {
            Type::Sum(parts) => pending.0.extend(parts),
            Type::Number(_) => constant = added.expect("sum constant"),
            other => terms.0.push(other),
        }
    }
    if work.charge.is_some() {
        work.extent(0, 0, terms.0.len())?;
        let width = terms
            .0
            .iter()
            .map(|term| {
                if let Type::Rigid(name) = term {
                    name.len()
                } else {
                    1
                }
            })
            .max()
            .unwrap_or(1);
        let comparisons = terms
            .0
            .len()
            .checked_mul(terms.0.len())
            .and_then(|n| n.checked_mul(width.checked_add(1)?))
            .ok_or(TypeLimit)?;
        work.extent(1, terms.0.len(), comparisons)?;
    }
    terms.0.sort_by(number_order);
    if constant != crate::token::Magnitude::default() || terms.0.is_empty() {
        work.reserve(1, 1, 1)?;
        terms.0.push(Type::Number(constant));
    }
    if terms.0.len() == 1 {
        return Ok(terms);
    }
    work.reserve(1, 1, 1)?;
    Ok(SourceTypes(alloc::vec![Type::Sum(core::mem::take(
        &mut terms.0
    ))]))
}

#[allow(
    clippy::too_many_lines,
    reason = "one worklist copy with an arm per type variant"
)]
fn copy_type<'a>(
    root: &'a Type,
    subst: Option<&'a Subst>,
    erase_limits: bool,
    work: &mut TypeWork<'_>,
) -> Result<SourceTypes, TypeLimit> {
    enum Job<'a> {
        Read(&'a Type),
        Build(&'a Type, usize),
    }
    work.reserve(2, 1, 1)?;
    let mut pending = alloc::vec![Job::Read(root)];
    let mut done = SourceTypes::default();
    while let Some(job) = pending.pop() {
        work.reserve(1, 1, 1)?;
        match job {
            Job::Read(ty) => {
                match ty {
                    Type::Var(var) => {
                        if let Some(bound) =
                            subst.and_then(|subst| subst.get(*var))
                        {
                            pending.push(Job::Read(bound));
                        } else {
                            done.0.push(Type::Var(*var));
                        }
                        continue;
                    }
                    Type::Unit => {
                        done.0.push(Type::Unit);
                        continue;
                    }
                    Type::Number(number) => {
                        let limbs = number.bit_length().div_ceil(64);
                        work.extent(1, limbs, limbs)?;
                        done.0.push(Type::Number(number.clone()));
                        continue;
                    }
                    Type::Rigid(name) => {
                        work.extent(1, name.len(), name.len())?;
                        done.0.push(Type::Rigid(name.clone()));
                        continue;
                    }
                    Type::Limited { meaning, .. } if erase_limits => {
                        work.reserve(0, 1, 1)?;
                        pending.push(Job::Read(meaning));
                        continue;
                    }
                    _ => (),
                }
                let children = ty.children();
                let count = children.size_hint().0;
                let extent = count.checked_add(1).ok_or(TypeLimit)?;
                work.extent(0, extent, extent)?;
                pending.push(Job::Build(ty, count));
                pending.extend(children.rev().map(Job::Read));
            }
            Job::Build(ty, count) => {
                work.extent(1, count.checked_add(1).ok_or(TypeLimit)?, count)?;
                // Charge identity copies before children leave their cleanup owner.
                if let Type::Named { name, .. } = ty {
                    let origin = match &name.origin {
                        Origin::Host(name) | Origin::File(name) => name.len(),
                        _ => 0,
                    };
                    let extent =
                        name.name.len().checked_add(origin).ok_or(TypeLimit)?;
                    work.extent(2, extent, extent)?;
                }
                let mut parts =
                    SourceTypes(done.0.split_off(done.0.len() - count));
                let built = match ty {
                    Type::Named { name, .. } => Type::Named {
                        name: name.clone(),
                        arguments: core::mem::take(&mut parts.0),
                    },
                    Type::Sum(_) if subst.is_some() || erase_limits => {
                        let mut normalized = normalize_sum(parts, work)?;
                        done.0.append(&mut normalized.0);
                        continue;
                    }
                    Type::Sum(_) => Type::Sum(core::mem::take(&mut parts.0)),
                    Type::Tuple(_) => {
                        Type::Tuple(core::mem::take(&mut parts.0))
                    }
                    Type::Either(_) => {
                        Type::Either(core::mem::take(&mut parts.0))
                    }
                    Type::Both(_) => Type::Both(core::mem::take(&mut parts.0)),
                    Type::Not(_) => {
                        Type::Not(Box::new(parts.0.pop().expect("one child")))
                    }
                    Type::Function { .. }
                    | Type::Array { .. }
                    | Type::Limited { .. } => {
                        let second =
                            Box::new(parts.0.pop().expect("second child"));
                        let first =
                            Box::new(parts.0.pop().expect("first child"));
                        match ty {
                            Type::Function { .. } => Type::Function {
                                parameter: first,
                                result: second,
                            },
                            Type::Array { .. } => Type::Array {
                                element: first,
                                length: second,
                            },
                            _ => Type::Limited {
                                name: first,
                                meaning: second,
                            },
                        }
                    }
                    _ => unreachable!("constructed source type"),
                };
                done.0.push(built);
            }
        }
    }
    Ok(done)
}

fn contains_type(
    root: &Type,
    var: Var,
    work: &mut TypeWork<'_>,
) -> Result<bool, TypeLimit> {
    work.reserve(1, 1, 1)?;
    let mut pending = alloc::vec![root];
    while let Some(ty) = pending.pop() {
        work.reserve(0, 0, 1)?;
        if matches!(ty,Type::Var(found) if *found==var) {
            return Ok(true);
        }
        if let Type::Limited { name, .. } = ty {
            work.reserve(0, 1, 1)?;
            pending.push(name);
            continue;
        }
        let children = ty.children();
        let count = children.size_hint().0;
        work.extent(0, count, count)?;
        pending.extend(children.rev());
    }
    Ok(false)
}

fn equal_types(
    left: &Type,
    right: &Type,
    work: &mut TypeWork<'_>,
) -> Result<bool, TypeLimit> {
    work.reserve(1, 1, 1)?;
    let mut pending = alloc::vec![(left, right)];
    while let Some((left, right)) = pending.pop() {
        work.reserve(0, 0, 1)?;
        if core::mem::discriminant(left) != core::mem::discriminant(right) {
            return Ok(false);
        }
        match (left, right) {
            (Type::Var(a), Type::Var(b)) if a != b => return Ok(false),
            (Type::Number(a), Type::Number(b)) => {
                let limbs = a.bit_length().max(b.bit_length()).div_ceil(64);
                work.extent(0, 0, limbs)?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Rigid(a), Type::Rigid(b)) => {
                work.extent(0, 0, a.len().max(b.len()))?;
                if a != b {
                    return Ok(false);
                }
            }
            (Type::Named { name: a, .. }, Type::Named { name: b, .. }) => {
                let origin = |origin: &Origin| match origin {
                    Origin::Host(name) | Origin::File(name) => name.len(),
                    _ => 0,
                };
                let extent = a
                    .name
                    .len()
                    .max(b.name.len())
                    .checked_add(origin(&a.origin).max(origin(&b.origin)))
                    .ok_or(TypeLimit)?;
                work.extent(0, 0, extent)?;
                if a != b {
                    return Ok(false);
                }
            }
            _ => (),
        }
        let a = left.children();
        let b = right.children();
        let count = a.size_hint().0;
        if count != b.size_hint().0 {
            return Ok(false);
        }
        work.extent(0, count, count)?;
        pending.extend(a.zip(b));
    }
    Ok(true)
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
pub(crate) enum Lit {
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
    pub(crate) literals: Vec<(Type, Lit, Span)>,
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
pub(crate) fn replace(ty: &Type, fresh: &[(Var, Type)]) -> Type {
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
impl crate::admission::cache::Codec for Subst {
    fn put(&self, out: &mut crate::admission::cache::Writer) {
        self.bindings.put(out);
        self.lengths.0.put(out);
    }
    fn get(
        input: &mut crate::admission::cache::Reader<'_>,
    ) -> crate::admission::cache::codec::Result<Self> {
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
    pub(crate) fn bindings(&self) -> &[Option<Type>] {
        &self.bindings
    }

    /// Deferred numeric equations, without live trial bookkeeping.
    pub(crate) fn saved_lengths(&self) -> &[(Type, Type)] {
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

    fn bind_using(
        &mut self,
        var: Var,
        value: &mut SourceTypes,
        work: &mut TypeWork<'_>,
    ) -> Result<(), TypeLimit> {
        assert!(
            self.get(var).is_none(),
            "unification fills only unsolved slots"
        );
        if self.marks > 0 {
            work.reserve(0, 1, 1)?;
        }
        self.bind(var, value.0.pop().expect("binding type"));
        Ok(())
    }
    pub(crate) fn fresh_using(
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
    pub(crate) fn apply_using(
        &self,
        ty: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<SourceTypes, TypeLimit> {
        copy_type(ty, Some(self), false, work)
    }
    /// Add an equation; delayed lengths still require `settle_using` before proof.
    pub(crate) fn unify_using(
        &mut self,
        expected: &Type,
        actual: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<bool, TypeLimit> {
        match self.unify_operation(expected, actual, work) {
            Ok(()) => Ok(true),
            Err(SolveFailure::Limit(limit)) => Err(limit),
            Err(SolveFailure::Mismatch(mut mismatch)) => {
                discard_mismatch(&mut mismatch);
                Ok(false)
            }
        }
    }
    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive match over operation pairs"
    )]
    fn unify_operation(
        &mut self,
        expected: &Type,
        actual: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<(), SolveFailure> {
        work.reserve(1, 0, 1)?;
        let mut pending = SourceTypes::default();
        let mut first = Some((expected, actual));
        loop {
            let mut pair = first.take();
            if pair.is_none() {
                if pending.0.is_empty() {
                    break;
                }
                let count = pending.0.len();
                pair = Some((&pending.0[count - 2], &pending.0[count - 1]));
            }
            let (left, right) = pair.expect("equation");
            work.reserve(0, 0, 1)?;
            if work.charge.is_none()
                && (self.too_deep(left) || self.too_deep(right))
            {
                return Err(SolveFailure::Mismatch(Box::new(
                    Mismatch::DepthLimit,
                )));
            }
            let mut expected = copy_type(left, Some(self), false, work)?;
            let mut actual = copy_type(right, Some(self), false, work)?;
            if !pending.0.is_empty() {
                work.reserve(1, 2, 2)?;
                let right = pending.0.pop().expect("actual equation");
                let left = pending.0.pop().expect("expected equation");
                drop(SourceTypes(alloc::vec![left, right]));
            }
            let left = &expected.0[0];
            let right = &actual.0[0];
            if equal_types(left, right, work)? {
                continue;
            }
            if matches!(left, Type::Sum(_)) || matches!(right, Type::Sum(_)) {
                self.unify_sum_operation(left, right, work)?;
                continue;
            }
            let count = match (left, right) {
                (Type::Var(a), Type::Var(b)) => {
                    work.reserve(1, 1, 1)?;
                    let mut value = SourceTypes(alloc::vec![Type::Var(
                        *core::cmp::min(a, b)
                    )]);
                    self.bind_using(*core::cmp::max(a, b), &mut value, work)?;
                    continue;
                }
                (Type::Var(var), other) | (other, Type::Var(var)) => {
                    if contains_type(other, *var, work)? {
                        return occurs(
                            *var,
                            copy_type(other, None, false, work)?,
                            work,
                        );
                    }
                    let mut value = copy_type(other, None, true, work)?;
                    self.bind_using(*var, &mut value, work)?;
                    continue;
                }
                (Type::Limited { .. }, _) => {
                    work.reserve(0, 3, 3)?;
                    let Type::Limited { name, meaning } =
                        expected.0.pop().expect("limited expected")
                    else {
                        unreachable!()
                    };
                    expected.0.push(*name);
                    pending.0.push(*meaning);
                    pending.0.push(actual.0.pop().expect("actual type"));
                    continue;
                }
                (_, Type::Limited { .. }) => {
                    work.reserve(0, 3, 3)?;
                    let Type::Limited { name, meaning } =
                        actual.0.pop().expect("limited actual")
                    else {
                        unreachable!()
                    };
                    actual.0.push(*name);
                    pending.0.push(*meaning);
                    pending.0.push(expected.0.pop().expect("expected type"));
                    continue;
                }
                (Type::Tuple(a), Type::Tuple(b))
                | (Type::Either(a), Type::Either(b))
                    if a.len() == b.len() =>
                {
                    a.len()
                }
                (
                    Type::Named {
                        name: a,
                        arguments: x,
                    },
                    Type::Named {
                        name: b,
                        arguments: y,
                    },
                ) => {
                    let origin = |origin: &Origin| match origin {
                        Origin::Host(name) | Origin::File(name) => name.len(),
                        _ => 0,
                    };
                    let extent = a
                        .name
                        .len()
                        .max(b.name.len())
                        .checked_add(origin(&a.origin).max(origin(&b.origin)))
                        .ok_or(TypeLimit)?;
                    work.extent(0, 0, extent)?;
                    if a != b || x.len() != y.len() {
                        return different(left, right, work);
                    }
                    x.len()
                }
                (Type::Array { .. }, Type::Array { .. })
                | (Type::Function { .. }, Type::Function { .. }) => 2,
                _ => return different(left, right, work),
            };
            let array = matches!(left, Type::Array { .. });
            let slots = count.checked_mul(4).ok_or(TypeLimit)?;
            work.extent(2, slots, slots)?;
            take_children(&mut expected);
            take_children(&mut actual);
            if array {
                expected.0.reverse();
                actual.0.reverse();
            }
            while let (Some(left), Some(right)) =
                (expected.0.pop(), actual.0.pop())
            {
                pending.0.push(left);
                pending.0.push(right);
            }
        }
        Ok(())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one exhaustive match over sum operation shapes"
    )]
    fn unify_sum_operation(
        &mut self,
        expected: &Type,
        actual: &Type,
        work: &mut TypeWork<'_>,
    ) -> Result<(), SolveFailure> {
        let (mut l, a) = sum_terms(expected, work)?;
        let (mut r, b) = sum_terms(actual, work)?;
        work.reserve(2, 0, 0)?;
        let mut left = SourceTypes::default();
        let mut right = SourceTypes::default();
        work.extent(0, 0, l.0.len().checked_add(r.0.len()).ok_or(TypeLimit)?)?;
        l.0.reverse();
        r.0.reverse();
        while let (Some(a), Some(b)) = (l.0.last(), r.0.last()) {
            let width = match (a, b) {
                (Type::Rigid(a), Type::Rigid(b)) => a.len().max(b.len()),
                _ => 1,
            };
            work.extent(0, 0, width)?;
            match number_order(a, b) {
                core::cmp::Ordering::Equal => {
                    work.reserve(1, 2, 2)?;
                    drop(SourceTypes(alloc::vec![
                        l.0.pop().expect("left canceled term"),
                        r.0.pop().expect("right canceled term")
                    ]));
                }
                core::cmp::Ordering::Less => {
                    work.reserve(0, 1, 1)?;
                    left.0.push(l.0.pop().expect("left term"));
                }
                core::cmp::Ordering::Greater => {
                    work.reserve(0, 1, 1)?;
                    right.0.push(r.0.pop().expect("right term"));
                }
            }
        }
        let remaining = l.0.len().checked_add(r.0.len()).ok_or(TypeLimit)?;
        work.extent(0, remaining, remaining.checked_mul(2).ok_or(TypeLimit)?)?;
        l.0.reverse();
        r.0.reverse();
        left.0.append(&mut l.0);
        right.0.append(&mut r.0);
        for (names, others, constant, other_constant) in
            [(&left, &right, &a, &b), (&right, &left, &b, &a)]
        {
            if let [Type::Var(var)] = names.0.as_slice() {
                magnitude_work(other_constant, constant, work)?;
                if let Some(difference) = other_constant.checked_sub(constant) {
                    let extent =
                        others.0.len().checked_add(1).ok_or(TypeLimit)?;
                    work.extent(1, extent, extent)?;
                    let mut parts = SourceTypes::default();
                    for ty in &others.0 {
                        let mut copied = copy_type(ty, None, false, work)?;
                        parts.0.append(&mut copied.0);
                    }
                    work.reserve(1, 0, 1)?;
                    parts.0.push(Type::Number(difference));
                    let mut ty = normalize_sum(parts, work)?;
                    if contains_type(&ty.0[0], *var, work)? {
                        return occurs(*var, ty, work);
                    }
                    self.bind_using(*var, &mut ty, work)?;
                    return Ok(());
                }
                if others.0.is_empty() {
                    return different(expected, actual, work);
                }
            }
        }
        work.extent(
            0,
            0,
            left.0.len().checked_add(right.0.len()).ok_or(TypeLimit)?,
        )?;
        let unknown = left
            .0
            .iter()
            .chain(&right.0)
            .any(|ty| matches!(ty, Type::Var(_)));
        if unknown {
            for (left, right) in &self.lengths.0 {
                work.reserve(0, 0, 1)?;
                if equal_types(left, expected, work)?
                    && equal_types(right, actual, work)?
                {
                    return Ok(());
                }
            }
            let mut left = copy_type(expected, None, false, work)?;
            let mut right = copy_type(actual, None, false, work)?;
            work.reserve(1, 1, 1)?;
            self.lengths.0.push((
                left.0.pop().expect("left length"),
                right.0.pop().expect("right length"),
            ));
            Ok(())
        } else {
            magnitude_work(&a, &b, work)?;
            if left.0.is_empty() && right.0.is_empty() && a == b {
                Ok(())
            } else {
                different(expected, actual, work)
            }
        }
    }

    /// Retry delayed length equations after their operands have been fixed.
    /// Returns whether any length is still ambiguous.
    ///
    /// # Errors
    /// A now-known equation has no nonnegative solution.
    pub fn settle_lengths(&mut self) -> Result<bool, Box<Mismatch>> {
        match self.settle_operation(&mut TypeWork::ordinary()) {
            Ok(ambiguous) => Ok(ambiguous),
            Err(SolveFailure::Mismatch(mismatch)) => Err(mismatch),
            Err(SolveFailure::Limit(_)) => {
                unreachable!("ordinary type operations have no quota")
            }
        }
    }
    pub(crate) fn settle_using(
        &mut self,
        work: &mut TypeWork<'_>,
    ) -> Result<LengthState, TypeLimit> {
        match self.settle_operation(work) {
            Ok(false) => Ok(LengthState::Settled),
            Ok(true) => Ok(LengthState::Ambiguous),
            Err(SolveFailure::Limit(limit)) => Err(limit),
            Err(SolveFailure::Mismatch(mut mismatch)) => {
                discard_mismatch(&mut mismatch);
                Ok(LengthState::Inconsistent)
            }
        }
    }
    fn settle_operation(
        &mut self,
        work: &mut TypeWork<'_>,
    ) -> Result<bool, SolveFailure> {
        if self.lengths.0.is_empty() {
            return Ok(false);
        }
        loop {
            work.extent(0, 0, self.bindings.len())?;
            let before = self
                .bindings
                .iter()
                .filter(|binding| binding.is_some())
                .count();
            let mut pending = core::mem::take(&mut self.lengths);
            work.extent(0, 0, pending.0.len())?;
            pending.0.reverse();
            while let Some((a, b)) = pending.0.last() {
                self.unify_operation(a, b, work)?;
                work.reserve(1, 2, 2)?;
                let (a, b) = pending.0.pop().expect("retried length");
                drop(SourceTypes(alloc::vec![a, b]));
            }
            work.extent(0, 0, self.bindings.len())?;
            let after = self
                .bindings
                .iter()
                .filter(|binding| binding.is_some())
                .count();
            // Unification fills only unsolved slots; no deep snapshot is needed.
            if after == before {
                return Ok(!self.lengths.0.is_empty());
            }
        }
    }

    pub(crate) fn copied_using(
        &self,
        work: &mut TypeWork<'_>,
    ) -> Result<Self, TypeLimit> {
        work.extent(3, self.bindings.len(), self.bindings.len())?;
        let mut copied = Self::default();
        for binding in &self.bindings {
            let value = if let Some(ty) = binding {
                copy_type(ty, None, false, work)?.0.pop()
            } else {
                None
            };
            copied.bindings.push(value);
        }
        work.extent(1, self.lengths.0.len(), self.lengths.0.len())?;
        for (left, right) in &self.lengths.0 {
            let mut left = copy_type(left, None, false, work)?;
            let mut right = copy_type(right, None, false, work)?;
            copied.lengths.0.push((
                left.0.pop().expect("left equation"),
                right.0.pop().expect("right equation"),
            ));
        }
        Ok(copied)
    }

    fn numeric_atoms(
        mut pending: SourceTypes,
        atoms: &mut Vec<String>,
        work: &mut TypeWork<'_>,
    ) -> Result<(), TypeLimit> {
        while let Some(term) = pending.0.last() {
            work.reserve(0, 0, 1)?;
            match term {
                Type::Sum(parts) => work.extent(0, parts.len(), parts.len())?,
                Type::Rigid(name) => {
                    for prior in atoms.iter() {
                        work.extent(
                            0,
                            0,
                            name.len()
                                .checked_add(prior.len())
                                .ok_or(TypeLimit)?,
                        )?;
                    }
                    work.reserve(0, 1, 1)?;
                }
                Type::Var(_) | Type::Number(_) => (),
                _ => return Err(TypeLimit),
            }
            match pending.0.pop().expect("numeric term") {
                Type::Sum(parts) => pending.0.extend(parts),
                Type::Rigid(name) if !atoms.contains(&name) => {
                    atoms.push(name);
                }
                _ => (),
            }
        }
        Ok(())
    }

    /// Existential consistency of numeric constraints, separate from inference.
    /// Trial substitutions never escape; check must validate physical obligations.
    /// Runtime admission drives `consistency_step_using` itself; this loop is
    /// the whole-enumeration driver the tests use.
    #[cfg(test)]
    pub(crate) fn consistent_using(
        &self,
        numeric: &[Var],
        rigids: &[&str],
        work: &mut TypeWork<'_>,
        mut check: impl FnMut(&Self, &mut TypeWork<'_>) -> Result<bool, TypeLimit>,
    ) -> Result<LengthState, TypeLimit> {
        let mut position = 0u64;
        loop {
            if let Some(result) = self.consistency_step_using(
                numeric, rigids, position, work, &mut check,
            )? {
                return Ok(result);
            }
            position = position.checked_add(1).ok_or(TypeLimit)?;
        }
    }

    /// One finite enumeration position. None yields without claiming refusal.
    /// Replayed positions use the same immutable problem and pure physical check.
    #[allow(
        clippy::too_many_lines,
        reason = "one enumeration step over a shared trial substitution"
    )]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    pub(crate) fn consistency_step_using(
        &self,
        numeric: &[Var],
        rigids: &[&str],
        position: u64,
        work: &mut TypeWork<'_>,
        mut check: impl FnMut(&Self, &mut TypeWork<'_>) -> Result<bool, TypeLimit>,
    ) -> Result<Option<LengthState>, TypeLimit> {
        let mut base = self.copied_using(work)?;
        let state = base.settle_using(work)?;
        if state == LengthState::Inconsistent {
            return Ok(Some(state));
        }
        if position == 0 && state == LengthState::Settled && check(&base, work)?
        {
            return Ok(Some(state));
        }
        work.reserve(2, 0, 0)?;
        let mut variables = Vec::new();
        let mut atoms: Vec<String> = Vec::new();
        for atom in rigids {
            work.reserve(0, 0, 1)?;
            for prior in &atoms {
                work.extent(
                    0,
                    0,
                    atom.len().checked_add(prior.len()).ok_or(TypeLimit)?,
                )?;
            }
            if !atoms.iter().any(|prior| prior.as_str() == *atom) {
                let extent = atom.len().checked_add(1).ok_or(TypeLimit)?;
                work.extent(1, extent, extent)?;
                atoms.push(String::from(*atom));
            }
        }
        for var in numeric {
            work.extent(
                0,
                0,
                variables.len().checked_add(1).ok_or(TypeLimit)?,
            )?;
            if var.0 as usize >= base.bindings.len() {
                return Err(TypeLimit);
            }
            let applied = base.apply_using(&Type::Var(*var), work)?;
            if let [Type::Var(var)] = applied.0.as_slice() {
                if !variables.contains(var) {
                    work.reserve(0, 1, 1)?;
                    variables.push(*var);
                }
            }
            Self::numeric_atoms(applied, &mut atoms, work)?;
        }
        for (left, right) in &base.lengths.0 {
            for root in [left, right] {
                Self::numeric_atoms(
                    base.apply_using(root, work)?,
                    &mut atoms,
                    work,
                )?;
            }
        }
        if variables.is_empty() {
            return Ok(Some(
                if state == LengthState::Settled && atoms.is_empty() {
                    LengthState::Inconsistent
                } else {
                    LengthState::Ambiguous
                },
            ));
        }
        if position == 0 {
            return Ok(None);
        }
        let mut remaining = position - 1;
        let stride = atoms.len().checked_add(2).ok_or(TypeLimit)?;
        let width = variables.len().checked_mul(stride).ok_or(TypeLimit)?;
        work.extent(1, width, width)?;
        let mut digits = alloc::vec![0usize;width];
        let mut shell = 0usize;
        loop {
            work.extent(0, 0, width)?;
            let mut canonical = true;
            let mut assigned = false;
            let mut on_shell = shell == 0;
            for row in digits.chunks_exact(stride) {
                if row[0] == 0 {
                    if row[1..].iter().any(|digit| *digit != 0) {
                        canonical = false;
                        break;
                    }
                } else {
                    assigned = true;
                    on_shell |= row[1..].contains(&shell);
                }
            }
            if remaining == 0 && canonical && assigned && on_shell {
                let mut trial = base.copied_using(work)?;
                let mut valid = true;
                for (var, row) in
                    variables.iter().zip(digits.chunks_exact(stride))
                {
                    work.reserve(0, 0, 1)?;
                    if row[0] == 0 {
                        continue;
                    }
                    work.reserve(1, 0, 0)?;
                    let mut terms = SourceTypes::default();
                    if row[1] != 0 {
                        work.reserve(1, 1, 1)?;
                        terms.0.push(Type::Number(
                            u64::try_from(row[1])
                                .map_err(|_| TypeLimit)?
                                .into(),
                        ));
                    }
                    for (atom, count) in atoms.iter().zip(&row[2..]) {
                        work.reserve(0, 0, 1)?;
                        for _ in 0..*count {
                            let extent =
                                atom.len().checked_add(1).ok_or(TypeLimit)?;
                            work.extent(1, extent, extent)?;
                            terms.0.push(Type::Rigid(atom.clone()));
                        }
                    }
                    let candidate = normalize_sum(terms, work)?;
                    if !trial.unify_using(
                        &Type::Var(*var),
                        &candidate.0[0],
                        work,
                    )? {
                        valid = false;
                        break;
                    }
                }
                if valid
                    && trial.settle_using(work)? == LengthState::Settled
                    && check(&trial, work)?
                {
                    return Ok(Some(LengthState::Settled));
                }
            }
            if remaining == 0 {
                return Ok(None);
            }
            remaining -= 1;
            // Each shell visits every partial assignment with coefficients at
            // most shell, then advances; no variable or rigid sum is starved.
            // Width>=2 and >=2(s+1) states per shell cost >=2(S+1)(S+2)
            // total work: finite u64 quotas exhaust before usize shell overflow
            // on supported 32/64-bit targets. Magnitudes themselves stay unbounded.
            let mut carry = true;
            for (index, digit) in digits.iter_mut().enumerate() {
                work.reserve(0, 0, 1)?;
                let maximum = if index % stride == 0 { 1 } else { shell };
                if *digit < maximum {
                    *digit += 1;
                    carry = false;
                    break;
                }
                *digit = 0;
            }
            if carry {
                shell = shell.checked_add(1).ok_or(TypeLimit)?;
            }
        }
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

    /// Make `expected` and `actual` equal, binding variables; nominal
    /// names must match by declaration identity, rigid variables only
    /// themselves.
    ///
    /// # Errors
    /// The first pair that cannot be made equal, after substitution.
    pub fn unify(
        &mut self,
        expected: &Type,
        actual: &Type,
    ) -> Result<(), Box<Mismatch>> {
        match self.unify_operation(expected, actual, &mut TypeWork::ordinary())
        {
            Ok(()) => Ok(()),
            Err(SolveFailure::Mismatch(mismatch)) => Err(mismatch),
            Err(SolveFailure::Limit(_)) => {
                unreachable!("ordinary type operations have no quota")
            }
        }
    }
}

/// A type in the spec's syntax; its inference variables print as `a`,
/// `b`, … in order of appearance.
impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut variables = Vec::new();
        self.variables(&mut variables);
        write(self, f, &letters(&variables), &[])
    }
}

/// A scheme in the spec's syntax: `Add<b> a => a -> b -> a`, or
/// `a.age: b => b -> a -> Bool` for a member obligation, its quantified
/// variables named `a`, `b`, … in order, and any variable it does not
/// quantify by the letters after them.
impl fmt::Display for Scheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut variables = self.variables.clone();
        for obligation in &self.obligations {
            obligation.variables(&mut variables);
        }
        self.ty.variables(&mut variables);
        let names = letters(&variables);
        let mut remaining = Vec::new();
        for obligation in &self.obligations {
            let key = obligation.map(Clone::clone);
            if !remaining.iter().any(|o: &Obligation| match (o, &key) {
                (
                    Obligation::Member {
                        head: a,
                        name: b,
                        ty: c,
                        ..
                    },
                    Obligation::Member { head, name, ty, .. },
                ) => a == head && b == name && c == ty,
                (
                    Obligation::Claim {
                        head: a, class: b, ..
                    },
                    Obligation::Claim { head, class, .. },
                ) => a == head && b == class,
                _ => false,
            }) {
                remaining.push(key);
            }
        }
        remaining.sort_by_key(|o| matches!(o, Obligation::Claim { class: Type::Named { name, .. }, .. } if name.name == "Literal"));
        for (index, obligation) in remaining.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            match obligation {
                Obligation::Member { head, name, ty, .. } => {
                    write(head, f, &names, &[])?;
                    write!(f, ".{name}: ")?;
                    write(ty, f, &names, &[])?;
                }
                Obligation::Claim { head, class, .. } => {
                    write(class, f, &names, &[])?;
                    f.write_str(" ")?;
                    write(head, f, &names, &[])?;
                }
            }
        }
        if !self.obligations.is_empty() {
            f.write_str(" => ")?;
        }
        write(&self.ty, f, &names, &[])
    }
}

/// A type written beside another in one message, as [`Type::beside`]
/// makes it.
pub struct Beside<'a> {
    ty: &'a Type,
    other: &'a Type,
}

impl Type {
    /// This type written for a message that also names `other`: a name
    /// the two give to different declarations is written with its
    /// module, `primes.Prime` against this module's `Prime`.
    #[must_use]
    pub const fn beside<'a>(&'a self, other: &'a Self) -> Beside<'a> {
        Beside { ty: self, other }
    }

    /// The declared names in this type, each with its origin.
    fn declared<'a>(&'a self, out: &mut Vec<&'a TypeName>) {
        match self {
            Self::Unit | Self::Number(_) | Self::Var(_) | Self::Rigid(_) => {}
            Self::Named { name, arguments } => {
                out.push(name);
                for argument in arguments {
                    argument.declared(out);
                }
            }
            Self::Not(inner) => inner.declared(out),
            Self::Sum(parts)
            | Self::Tuple(parts)
            | Self::Either(parts)
            | Self::Both(parts) => {
                for p in parts {
                    p.declared(out);
                }
            }
            Self::Limited { name, .. } => name.declared(out),
            Self::Array { element, length } => {
                element.declared(out);
                length.declared(out);
            }
            Self::Function { parameter, result } => {
                parameter.declared(out);
                result.declared(out);
            }
        }
    }
}

impl fmt::Display for Beside<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut declared = Vec::new();
        self.ty.declared(&mut declared);
        self.other.declared(&mut declared);
        let mut clashes: Vec<String> = Vec::new();
        for (index, a) in declared.iter().enumerate() {
            let clash = declared[index + 1..]
                .iter()
                .any(|b| a.name == b.name && a.origin != b.origin);
            if clash && !clashes.contains(&a.name) {
                clashes.push(a.name.clone());
            }
        }
        let mut variables = Vec::new();
        self.ty.variables(&mut variables);
        write(self.ty, f, &letters(&variables), &clashes)
    }
}

fn letters(variables: &[Var]) -> Vec<(Var, String)> {
    variables
        .iter()
        .enumerate()
        .map(|(index, var)| (*var, letter(index)))
        .collect()
}

fn letter(index: usize) -> String {
    let mut name = String::new();
    let letter = u8::try_from(index % 26).unwrap_or(0) + b'a';
    name.push(char::from(letter));
    if index >= 26 {
        write_number(&mut name, index / 26);
    }
    name
}

fn write_number(out: &mut String, number: usize) {
    use fmt::Write as _;
    let _ = write!(out, "{number}");
}

/// Write `ty`; a declared name among `clashes` is written with its
/// module when that is another module.
fn precedence(ty: &Type) -> u8 {
    match ty {
        Type::Limited { name, .. } => precedence(name),
        Type::Function { .. } => 0,
        Type::Either(_) => 1,
        Type::Both(_) => 2,
        Type::Tuple(_) => 3,
        Type::Not(_) => 4,
        _ => 5,
    }
}

fn write(
    ty: &Type,
    f: &mut fmt::Formatter<'_>,
    names: &[(Var, String)],
    clashes: &[String],
) -> fmt::Result {
    match ty {
        Type::Unit => f.write_str("()"),
        Type::Number(n) => write!(f, "{n}"),
        Type::Sum(parts) => {
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    f.write_str(" + ")?;
                }
                write(part, f, names, clashes)?;
            }
            Ok(())
        }
        Type::Var(var) => match names.iter().find(|(v, _)| v == var) {
            Some((_, name)) => f.write_str(name),
            // Every variable is named before writing.
            None => f.write_str("_"),
        },
        Type::Rigid(name) => f.write_str(name),
        Type::Named { name, arguments } => {
            if clashes.contains(&name.name) {
                match &name.origin {
                    Origin::File(module) | Origin::Host(module) => {
                        write!(f, "{module}.")?;
                    }
                    Origin::Prelude => f.write_str("prelude.")?,
                    Origin::Commands => f.write_str("commands.")?,
                    Origin::This => {}
                    Origin::Line(index) => {
                        write!(f, "session[{}].", index + 1)?;
                    }
                }
            }
            f.write_str(&name.name)?;
            if arguments.is_empty() {
                return Ok(());
            }
            f.write_str("<")?;
            for (index, argument) in arguments.iter().enumerate() {
                if index > 0 {
                    f.write_str(", ")?;
                }
                write(argument, f, names, clashes)?;
            }
            f.write_str(">")
        }
        Type::Not(inner) => {
            f.write_str("!")?;
            write_grouped(inner, precedence(inner) < 4, f, names, clashes)
        }
        Type::Tuple(parts) => {
            for (index, part) in parts.iter().enumerate() {
                if index > 0 {
                    f.write_str(" * ")?;
                }
                write_grouped(part, precedence(part) <= 3, f, names, clashes)?;
            }
            Ok(())
        }
        Type::Either(parts) | Type::Both(parts) => {
            for (i, p) in parts.iter().enumerate() {
                if i > 0 {
                    f.write_str(if matches!(ty, Type::Both(_)) {
                        " & "
                    } else {
                        " | "
                    })?;
                }
                write_grouped(
                    p,
                    precedence(p) < precedence(ty),
                    f,
                    names,
                    clashes,
                )?;
            }
            Ok(())
        }
        Type::Limited { name, .. } => write(name, f, names, clashes),
        Type::Array { element, length } => {
            f.write_str("[")?;
            write(element, f, names, clashes)?;
            f.write_str("; ")?;
            write(length, f, names, clashes)?;
            f.write_str("]")
        }
        Type::Function { parameter, result } => {
            write_grouped(
                parameter,
                precedence(parameter) == 0,
                f,
                names,
                clashes,
            )?;
            f.write_str(" -> ")?;
            write(result, f, names, clashes)
        }
    }
}

impl Subst {
    pub(crate) fn too_deep(&self, ty: &Type) -> bool {
        let mut stack = alloc::vec![(ty, 0)];
        while let Some((ty, depth)) = stack.pop() {
            if depth > crate::parse::MAX_NESTING {
                return true;
            }
            match ty {
                Type::Var(var) => {
                    if let Some(bound) = self.get(*var) {
                        stack.push((bound, depth));
                    }
                }
                Type::Named { arguments, .. }
                | Type::Sum(arguments)
                | Type::Tuple(arguments)
                | Type::Either(arguments)
                | Type::Both(arguments) => {
                    stack.extend(arguments.iter().map(|ty| (ty, depth + 1)));
                }
                Type::Function { parameter, result } => {
                    stack.push((parameter, depth + 1));
                    stack.push((result, depth + 1));
                }
                Type::Not(inner) => stack.push((inner, depth + 1)),
                Type::Limited { name, meaning } => {
                    stack.push((name, depth + 1));
                    stack.push((meaning, depth + 1));
                }
                Type::Array { element, length } => {
                    stack.push((element, depth + 1));
                    stack.push((length, depth + 1));
                }
                Type::Unit | Type::Number(_) | Type::Rigid(_) => {}
            }
        }
        false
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

fn write_grouped(
    ty: &Type,
    grouped: bool,
    f: &mut fmt::Formatter<'_>,
    names: &[(Var, String)],
    clashes: &[String],
) -> fmt::Result {
    if grouped {
        f.write_str("(")?;
    }
    write(ty, f, names, clashes)?;
    if grouped {
        f.write_str(")")?;
    }
    Ok(())
}

#[cfg(test)]
mod source_operation_tests {
    extern crate std;
    use super::*;

    fn copied(
        root: &Type,
        limits: (usize, usize, u64),
    ) -> (Result<SourceTypes, TypeLimit>, (usize, usize, u64)) {
        let mut used = (0usize, 0usize, 0u64);
        let mut charge = |nodes: usize, edges: usize, work: u64| {
            let next = (
                used.0.checked_add(nodes),
                used.1.checked_add(edges),
                used.2.checked_add(work),
            );
            match next {
                (Some(nodes), Some(edges), Some(work))
                    if nodes <= limits.0
                        && edges <= limits.1
                        && work <= limits.2 =>
                {
                    used = (nodes, edges, work);
                    Ok(())
                }
                _ => Err(()),
            }
        };
        let subst = Subst::default();
        let result = copy_type(
            root,
            Some(&subst),
            false,
            &mut TypeWork {
                charge: Some(&mut charge),
            },
        );
        (result, used)
    }
    #[test]
    fn original_copy_normalization_and_limits_have_independent_boundaries() {
        let ty = Type::Limited {
            name: Box::new(Type::Var(Var(0))),
            meaning: Box::new(Type::function(
                Type::named(
                    Origin::Host("owner".into()),
                    "Box",
                    alloc::vec![Type::Var(Var(1))],
                ),
                Type::Sum(alloc::vec![
                    Type::Number(2u64.into()),
                    Type::Number(3u64.into())
                ]),
            )),
        };
        assert!(ty.contains(Var(0)));
        assert!(
            !ty.contains(Var(1)),
            "ordinary Limited variable/occurs traversal follows its name only"
        );
        let (result, used) = copied(&ty, (usize::MAX, usize::MAX, u64::MAX));
        let result = result.unwrap();
        let Type::Limited { meaning, .. } = &result.0[0] else {
            panic!("original limit retained")
        };
        assert!(
            matches!(&**meaning,Type::Function {result,..} if matches!(&**result,Type::Number(number) if number.to_u64()==Some(5)))
        );
        assert!(matches!(ty.without_limits(), Type::Function { .. }));
        assert!(copied(&ty, used).0.is_ok());
        for limits in [
            (0, used.1, used.2),
            (used.0 - 1, used.1, used.2),
            (used.0, 0, used.2),
            (used.0, used.1 - 1, used.2),
            (used.0, used.1, 0),
            (used.0, used.1, used.2 - 1),
        ] {
            assert!(copied(&ty, limits).0.is_err());
        }
    }
    #[test]
    fn existing_substitution_aliases_and_sum_order_are_preserved() {
        let mut subst = Subst::default();
        let a = subst.fresh();
        let b = subst.fresh();
        subst.unify(&Type::Var(a), &Type::Var(b)).unwrap();
        subst
            .unify(&Type::Var(b), &Type::Number(3u64.into()))
            .unwrap();
        assert_eq!(
            subst.apply(&Type::Sum(alloc::vec![
                Type::Var(a),
                Type::Number(2u64.into())
            ])),
            Type::Number(5u64.into())
        );
        let normalized = Type::sum(alloc::vec![
            Type::Var(Var(1)),
            Type::Var(Var(0)),
            Type::Number(0u64.into())
        ]);
        assert_eq!(
            normalized,
            Type::Sum(alloc::vec![Type::Var(Var(0)), Type::Var(Var(1))])
        );
    }
    #[test]
    fn copied_source_roots_and_refusal_drop_iteratively_on_small_stack() {
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let mut root = SourceTypes(alloc::vec![Type::Var(Var(0))]);
                for _ in 0..20_000 {
                    let inner = root.0.pop().unwrap();
                    root.0.push(Type::Not(Box::new(inner)));
                }
                assert!(root.0[0].contains(Var(0)));
                let (copied, used) =
                    copied(&root.0[0], (usize::MAX, usize::MAX, u64::MAX));
                let copied = copied.unwrap();
                assert!(equal_types(
                    &root.0[0],
                    &copied.0[0],
                    &mut TypeWork::ordinary()
                )
                .unwrap());
                drop(copied);
                assert!(self::copied(&root.0[0], (used.0 - 1, used.1, used.2))
                    .0
                    .is_err());
                drop(root);
            })
            .unwrap()
            .join()
            .unwrap();
    }
    #[test]
    fn original_equation_order_and_limited_diagnostics_are_preserved() {
        let number = |n: u64| Type::Number(n.into());
        let mismatch = |left: &Type, right: &Type| {
            let mut subst = Subst::default();
            let error = subst.unify(left, right).unwrap_err();
            let Mismatch::Different { expected, actual } = *error else {
                panic!("first mismatch")
            };
            (expected, actual)
        };
        assert_eq!(
            mismatch(
                &Type::function(number(1), number(2)),
                &Type::function(number(3), number(4))
            ),
            (number(1), number(3))
        );
        assert_eq!(
            mismatch(
                &Type::Array {
                    element: Box::new(number(1)),
                    length: Box::new(number(2))
                },
                &Type::Array {
                    element: Box::new(number(3)),
                    length: Box::new(number(4))
                }
            ),
            (number(2), number(4))
        );
        assert_eq!(
            mismatch(
                &Type::Tuple(alloc::vec![number(1), number(2)]),
                &Type::Tuple(alloc::vec![number(3), number(4)])
            ),
            (number(1), number(3))
        );
        assert_eq!(
            mismatch(
                &Type::named(
                    Origin::This,
                    "Pair",
                    alloc::vec![number(1), number(2)]
                ),
                &Type::named(
                    Origin::This,
                    "Pair",
                    alloc::vec![number(3), number(4)]
                )
            ),
            (number(1), number(3))
        );
        let limited = Type::Limited {
            name: Box::new(Type::Rigid("limit".into())),
            meaning: Box::new(number(2)),
        };
        assert_eq!(
            mismatch(&number(1), &limited),
            (number(2), number(1)),
            "the original actual-Limited arm reverses the operands"
        );
        for array in [false, true] {
            let mut subst = Subst::default();
            let a = subst.fresh();
            let (left, right) = if array {
                (
                    Type::Array {
                        element: Box::new(number(1)),
                        length: Box::new(Type::Var(a)),
                    },
                    Type::Array {
                        element: Box::new(number(2)),
                        length: Box::new(number(3)),
                    },
                )
            } else {
                (
                    Type::function(Type::Var(a), number(1)),
                    Type::function(number(3), number(2)),
                )
            };
            assert!(subst.unify(&left, &right).is_err());
            assert_eq!(
                subst.apply(&Type::Var(a)),
                number(3),
                "earlier binding precedes later failure"
            );
        }
        let mut deep = SourceTypes(alloc::vec![number(1)]);
        for _ in 0..=crate::parse::MAX_NESTING {
            let inner = deep.0.pop().unwrap();
            deep.0.push(Type::Not(Box::new(inner)));
        }
        assert!(matches!(
            *Subst::default().unify(&deep.0[0], &number(2)).unwrap_err(),
            Mismatch::DepthLimit
        ));
    }

    /// Nodes, edges and work.
    type Usage = (usize, usize, u64);

    fn solve(
        kind: usize,
        limits: Usage,
    ) -> (Result<(bool, LengthState), TypeLimit>, Usage) {
        let mut used = (0usize, 0usize, 0u64);
        let mut charge = |nodes: usize, edges: usize, work: u64| {
            let next = (
                used.0.checked_add(nodes),
                used.1.checked_add(edges),
                used.2.checked_add(work),
            );
            match next {
                (Some(n), Some(e), Some(w))
                    if n <= limits.0 && e <= limits.1 && w <= limits.2 =>
                {
                    used = (n, e, w);
                    Ok(())
                }
                _ => Err(()),
            }
        };
        let result = (|| {
            let mut work = TypeWork::bounded(&mut charge);
            let mut subst = Subst::default();
            let p = subst.fresh_using(&mut work)?;
            let q = subst.fresh_using(&mut work)?;
            let r = subst.fresh_using(&mut work)?;
            let boolean = || Type::named(Origin::Prelude, "Bool", Vec::new());
            let vector =
                |ty| Type::named(Origin::Prelude, "Vec", alloc::vec![ty]);
            let number = |n: u64| Type::Number(n.into());
            let (left, right) = match kind {
                0 => (
                    Type::function(Type::Var(p), boolean()),
                    Type::function(Type::Var(q), Type::Var(q)),
                ),
                1 => (
                    Type::function(Type::Var(p), boolean()),
                    Type::function(
                        Type::Var(q),
                        Type::named(Origin::Prelude, "Integer", Vec::new()),
                    ),
                ),
                2 => (
                    Type::function(Type::Var(p), vector(Type::Var(p))),
                    Type::function(vector(Type::Var(q)), Type::Var(q)),
                ),
                3 => {
                    (Type::sum(alloc::vec![Type::Var(p), number(1)]), number(2))
                }
                4 => {
                    (Type::sum(alloc::vec![Type::Var(p), number(2)]), number(1))
                }
                5 | 6 => (
                    Type::sum(alloc::vec![Type::Var(p), Type::Var(q)]),
                    Type::sum(alloc::vec![Type::Var(r), number(1)]),
                ),
                _ => unreachable!(),
            };
            let valid = subst.unify_using(&left, &right, &mut work)?;
            if kind == 0 {
                let value = subst.apply_using(&Type::Var(p), &mut work)?;
                assert_eq!(value.0[0], boolean());
            }
            if kind == 3 {
                let value = subst.apply_using(&Type::Var(p), &mut work)?;
                assert_eq!(value.0[0], number(1));
            }
            if kind == 5 || kind == 6 {
                assert_eq!(
                    subst.settle_using(&mut work)?,
                    LengthState::Ambiguous
                );
                for (var, n) in [
                    (p, u64::from(kind == 5)),
                    (q, if kind == 5 { 2 } else { 0 }),
                ] {
                    assert!(subst.unify_using(
                        &Type::Var(var),
                        &number(n),
                        &mut work
                    )?);
                }
                if kind == 6 {
                    assert!(subst.unify_using(
                        &Type::Var(r),
                        &number(0),
                        &mut work
                    )?);
                }
            }
            Ok((valid, subst.settle_using(&mut work)?))
        })();
        (result, used)
    }
    #[test]
    fn shared_solver_occurs_arithmetic_and_delayed_lengths_are_bounded() {
        for (kind, valid, state) in [
            (0, true, LengthState::Settled),
            (1, false, LengthState::Settled),
            (2, false, LengthState::Settled),
            (3, true, LengthState::Settled),
            (4, false, LengthState::Settled),
            (5, true, LengthState::Settled),
            (6, true, LengthState::Inconsistent),
        ] {
            let (result, used) =
                solve(kind, (usize::MAX, usize::MAX, u64::MAX));
            assert_eq!(result.unwrap(), (valid, state), "case{kind}");
            assert_eq!(solve(kind, used).0.unwrap(), (valid, state));
            for limits in [
                (0, used.1, used.2),
                (used.0 - 1, used.1, used.2),
                (used.0, 0, used.2),
                (used.0, used.1 - 1, used.2),
                (used.0, used.1, 0),
                (used.0, used.1, used.2 - 1),
            ] {
                assert!(solve(kind, limits).0.is_err(), "case{kind}");
            }
        }
    }

    #[test]
    fn shared_solver_magnitudes_and_failed_deep_roots_keep_existing_owners() {
        let large =
            crate::token::Magnitude::parse(&"9".repeat(1024), 10).unwrap();
        let right = large.add(&3u64.into());
        let mut subst = Subst::default();
        let p = subst.fresh();
        let left = SourceTypes(alloc::vec![Type::Sum(alloc::vec![
            Type::Var(p),
            Type::Number(large)
        ])]);
        let mut used = 0u64;
        let mut charge = |_: usize, _: usize, work: u64| {
            used = used.checked_add(work).ok_or(())?;
            Ok(())
        };
        let mut work = TypeWork::bounded(&mut charge);
        assert!(subst
            .unify_using(&left.0[0], &Type::Number(right), &mut work)
            .unwrap());
        assert_eq!(
            subst.apply_using(&Type::Var(p), &mut work).unwrap().0[0],
            Type::Number(3u64.into())
        );
        assert!(used > 1024);
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let mut left = SourceTypes(alloc::vec![Type::Unit]);
                let mut right =
                    SourceTypes(alloc::vec![Type::Number(1u64.into())]);
                for _ in 0..20_000 {
                    let a = left.0.pop().unwrap();
                    let b = right.0.pop().unwrap();
                    left.0.push(Type::Not(Box::new(a)));
                    right.0.push(Type::Not(Box::new(b)));
                }
                let mut subst = Subst::default();
                let mut charge = |_: usize, _: usize, _: u64| Ok(());
                let mut work = TypeWork::bounded(&mut charge);
                assert!(subst
                    .unify_using(&left.0[0], &left.0[0], &mut work)
                    .unwrap());
                assert!(
                    !subst
                        .unify_using(&left.0[0], &right.0[0], &mut work)
                        .unwrap(),
                    "bounded detailed mismatch roots retire iteratively"
                );
                let mut remaining = 50usize;
                let mut charge = |nodes: usize, _: usize, _: u64| {
                    remaining = remaining.checked_sub(nodes).ok_or(())?;
                    Ok(())
                };
                let mut work = TypeWork::bounded(&mut charge);
                assert!(subst
                    .unify_using(&left.0[0], &right.0[0], &mut work)
                    .is_err());
                drop(left);
                drop(right);
                drop(subst);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}

#[cfg(test)]
mod consistency_query_tests {
    use super::*;
    use alloc::vec;
    #[derive(Clone, Copy, Debug, Default)]
    struct Cost {
        nodes: usize,
        edges: usize,
        work: u64,
    }
    fn number(n: u64) -> Type {
        Type::Number(n.into())
    }
    fn sum(a: &Type, b: &Type) -> Type {
        Type::sum(vec![a.clone(), b.clone()])
    }
    fn query(
        kind: usize,
        limit: Cost,
    ) -> (Result<LengthState, TypeLimit>, Cost, bool) {
        let mut subst = Subst::default();
        let vars = [subst.fresh(), subst.fresh(), subst.fresh()];
        let [a, b, c] = vars.map(Type::Var);
        let rigid = |name: &str| Type::Rigid(name.into());
        match kind {
            0 => {
                for (left, right) in [
                    (sum(&a, &b), number(5)),
                    (sum(&a, &c), number(6)),
                    (sum(&b, &c), number(7)),
                ] {
                    subst.unify(&left, &right).unwrap();
                }
            }
            1 => {
                subst.unify(&sum(&a, &b), &number(5)).unwrap();
                subst.unify(&sum(&a, &b), &number(6)).unwrap();
            }
            2 => subst.unify(&sum(&a, &a), &number(1)).unwrap(),
            3 => {
                subst.unify(&sum(&a, &b), &number(0)).unwrap();
                subst.unify(&a, &number(1)).unwrap();
            }
            4 => subst.unify(&sum(&a, &b), &rigid("R")).unwrap(),
            5 => {
                for (left, right) in [
                    (sum(&a, &b), sum(&rigid("R"), &rigid("S"))),
                    (sum(&a, &c), sum(&rigid("R"), &rigid("T"))),
                    (sum(&b, &c), sum(&rigid("S"), &rigid("T"))),
                ] {
                    subst.unify(&left, &right).unwrap();
                }
            }
            6 => (),
            7 => subst.unify(&sum(&a, &b), &number(5)).unwrap(),
            8 => {
                let big = Type::Number(
                    crate::token::Magnitude::parse(&"9".repeat(1000), 10)
                        .unwrap(),
                );
                subst.unify(&sum(&a, &b), &big).unwrap();
            }
            9 => subst.unify(&sum(&a, &b), &number(0)).unwrap(),
            _ => unreachable!(),
        }
        let before = subst.clone();
        let mut cost = Cost::default();
        let mut rejected_zero = false;
        let mut charge = |nodes, edges, work| {
            let next = Cost {
                nodes: cost.nodes.checked_add(nodes).ok_or(())?,
                edges: cost.edges.checked_add(edges).ok_or(())?,
                work: cost.work.checked_add(work).ok_or(())?,
            };
            if next.nodes > limit.nodes
                || next.edges > limit.edges
                || next.work > limit.work
            {
                return Err(());
            }
            cost = next;
            Ok(())
        };
        let result=subst.consistent_using(&vars,if kind==6 {&["R",""][..]}else{&[]},&mut TypeWork::bounded(&mut charge),|trial,work| {
            if kind==6||kind==7 {
                let actual=trial.apply_using(&a,work)?;
                if kind==6 {return equal_types(&actual.0[0],&rigid("R"),work);}
                if matches!(&actual.0[0],Type::Number(n) if n.is_zero()) {rejected_zero=true;}
                return Ok(matches!(&actual.0[0],Type::Number(n) if n.to_u64()==Some(2)));
            }
            if kind==0 {for (var,value) in vars.iter().zip([2,3,4]) {let actual=trial.apply_using(&Type::Var(*var),work)?;assert!(matches!(&actual.0[0],Type::Number(n) if n.to_u64()==Some(value)));}}
            if kind==5 {for (var,expected) in vars.iter().zip(["R","S","T"]) {let actual=trial.apply_using(&Type::Var(*var),work)?;assert!(matches!(&actual.0[0],Type::Rigid(name) if name==expected));}}
            if kind==8 {let actual=trial.apply_using(&b,work)?;assert!(matches!(&actual.0[0],Type::Number(n) if n.bit_length()>3000));}
            if kind==9 {for var in [vars[0],vars[1]] {let actual=trial.apply_using(&Type::Var(var),work)?;assert!(matches!(&actual.0[0],Type::Number(n) if n.is_zero()));}}
            Ok(true)
        });
        assert_eq!(
            subst, before,
            "query trials never publish bindings or consume delayed equations"
        );
        (result, cost, rejected_zero)
    }
    fn generous() -> Cost {
        Cost {
            nodes: 2_000_000,
            edges: 8_000_000,
            work: 100_000_000,
        }
    }
    #[test]
    #[expect(
        clippy::excessive_nesting,
        reason = "nesting ratchet: restructure when this function is next changed"
    )]
    fn coupled_queries_rigid_residuals_and_failed_physical_trials_are_bounded()
    {
        for kind in [0, 4, 5, 6, 7, 8, 9] {
            let (result, used, rejected) = query(kind, generous());
            assert_eq!(result.unwrap(), LengthState::Settled, "kind{kind}");
            if kind == 7 {
                assert!(
                    rejected,
                    "physical rejection of n0 continues until n2/m3"
                );
            }
            assert_eq!(query(kind, used).0.unwrap(), LengthState::Settled);
            for bound in 0..3 {
                for zero in [false, true] {
                    let mut limit = used;
                    match bound {
                        0 => {
                            limit.nodes = if zero { 0 } else { used.nodes - 1 }
                        }
                        1 => {
                            limit.edges = if zero { 0 } else { used.edges - 1 }
                        }
                        _ => limit.work = if zero { 0 } else { used.work - 1 },
                    }
                    assert!(
                        query(kind, limit).0.is_err(),
                        "kind{kind} bound{bound}"
                    );
                }
            }
        }
        assert_eq!(query(3, generous()).0.unwrap(), LengthState::Inconsistent);
        for kind in [1, 2] {
            assert!(query(kind,Cost {work:20_000,..generous()}).0.is_err(),"a failed candidate is not an inconsistency certificate or success");
        }
    }
    #[test]
    fn finite_numeric_steps_yield_without_starving_another_problem() {
        let mut endless = Subst::default();
        let n = endless.fresh();
        endless
            .unify(&sum(&Type::Var(n), &Type::Var(n)), &number(1))
            .unwrap();
        let mut ready = Subst::default();
        let m = ready.fresh();
        ready.unify(&Type::Var(m), &number(1)).unwrap();
        let before = endless.clone();
        let mut left = 100_000u64;
        let mut charge = |_: usize, _: usize, amount: u64| {
            left = left.checked_sub(amount).ok_or(())?;
            Ok(())
        };
        let mut work = TypeWork::bounded(&mut charge);
        assert_eq!(
            endless
                .consistency_step_using(&[n], &[], 0, &mut work, |_, _| Ok(
                    true
                ))
                .unwrap(),
            None,
            "Pending is neither mismatch nor quota"
        );
        assert_eq!(
            ready
                .consistency_step_using(&[m], &[], 0, &mut work, |_, _| Ok(
                    true
                ))
                .unwrap(),
            Some(LengthState::Settled),
            "later branch gets its finite turn"
        );
        for position in [1, 2, 3, 4] {
            assert_eq!(
                endless
                    .consistency_step_using(
                        &[n],
                        &[],
                        position,
                        &mut work,
                        |_, _| Ok(true)
                    )
                    .unwrap(),
                None
            );
            assert_eq!(endless, before);
        }
    }

    #[test]
    fn deep_trial_copy_and_failure_cleanup_keep_the_original_owner_iterative() {
        extern crate std;
        std::thread::Builder::new()
            .stack_size(64 * 1024)
            .spawn(|| {
                let mut owned = SourceTypes(vec![Type::Unit]);
                for _ in 0..20_000 {
                    let parts = core::mem::take(&mut owned.0);
                    owned.0.push(Type::Tuple(parts));
                }
                let mut subst =
                    Subst::from_bindings(vec![Some(owned.0.pop().unwrap())]);
                let n = subst.fresh();
                let m = subst.fresh();
                subst
                    .unify(&sum(&Type::Var(n), &Type::Var(m)), &number(5))
                    .unwrap();
                let original =
                    core::ptr::from_ref::<Type>(subst.get(Var(0)).unwrap());
                let mut left = 30_000usize;
                let mut charge = |nodes: usize, _: usize, _: u64| {
                    left = left.checked_sub(nodes).ok_or(())?;
                    Ok(())
                };
                assert!(subst
                    .consistent_using(
                        &[n, m],
                        &[],
                        &mut TypeWork::bounded(&mut charge),
                        |_, _| Ok(true)
                    )
                    .is_err());
                assert_eq!(
                    core::ptr::from_ref::<Type>(subst.get(Var(0)).unwrap()),
                    original
                );
                let mut left = 5_000_000u64;
                let mut charge = |_: usize, _: usize, work: u64| {
                    left = left.checked_sub(work).ok_or(())?;
                    Ok(())
                };
                assert_eq!(
                    subst
                        .consistent_using(
                            &[n, m],
                            &[],
                            &mut TypeWork::bounded(&mut charge),
                            |_, _| Ok(true)
                        )
                        .unwrap(),
                    LengthState::Settled
                );
                assert_eq!(
                    core::ptr::from_ref::<Type>(subst.get(Var(0)).unwrap()),
                    original
                );
                drop(subst);
            })
            .unwrap()
            .join()
            .unwrap();
    }
}
