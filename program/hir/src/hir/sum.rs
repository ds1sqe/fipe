//! Canonical numeric sums and their allocation and work charges.
use crate::token::Magnitude;
use alloc::vec::Vec;
use core::cmp::Ordering;

/// Allocation/work policy for the original type operations, independent of a VM.
pub struct TypeWork<'a> {
    pub charge: Option<&'a mut dyn FnMut(usize, usize, u64) -> Result<(), ()>>,
}
impl<'a> TypeWork<'a> {
    #[must_use]
    pub fn ordinary() -> Self {
        Self { charge: None }
    }
    pub fn bounded(
        charge: &'a mut dyn FnMut(usize, usize, u64) -> Result<(), ()>,
    ) -> Self {
        Self {
            charge: Some(charge),
        }
    }
    pub fn reserve(
        &mut self,
        nodes: usize,
        edges: usize,
        work: u64,
    ) -> Result<(), TypeLimit> {
        self.charge.as_mut().map_or(Ok(()), |charge| {
            charge(nodes, edges, work).map_err(|()| TypeLimit)
        })
    }
    pub fn extent(
        &mut self,
        nodes: usize,
        edges: usize,
        work: usize,
    ) -> Result<(), TypeLimit> {
        self.reserve(nodes, edges, u64::try_from(work).map_err(|_| TypeLimit)?)
    }
}
#[derive(Debug)]
pub struct TypeLimit;

pub enum TermKind<'a> {
    /// Number of parts to reserve before flattening.
    Sum(usize),
    Number(&'a Magnitude),
    /// Width charged for a comparison of this term.
    Other(usize),
}

#[doc(hidden)]
pub trait SumTerm: Sized {
    fn classify(&self) -> TermKind<'_>;
    fn into_parts(self) -> Vec<Self>;
    fn from_number(number: Magnitude) -> Self;
    fn from_sum(parts: Vec<Self>) -> Self;
    fn number_order(&self, other: &Self) -> Ordering;
}

/// Numeric projection of a HIR type, retaining its original slot identity.
pub enum NumericTerm {
    Parameter(usize),
    Session(usize),
    Number(Magnitude),
    Sum(Vec<Self>),
}

impl SumTerm for NumericTerm {
    fn classify(&self) -> TermKind<'_> {
        match self {
            Self::Sum(parts) => TermKind::Sum(parts.len()),
            Self::Number(number) => TermKind::Number(number),
            // The identity charge counts a prefix and two hex digits per byte.
            Self::Parameter(_) | Self::Session(_) => {
                TermKind::Other(1 + 2 * core::mem::size_of::<usize>())
            }
        }
    }

    fn into_parts(self) -> Vec<Self> {
        let Self::Sum(parts) = self else {
            unreachable!("sum term")
        };
        parts
    }

    fn from_number(number: Magnitude) -> Self {
        Self::Number(number)
    }

    fn from_sum(parts: Vec<Self>) -> Self {
        Self::Sum(parts)
    }

    fn number_order(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Parameter(a), Self::Parameter(b))
            | (Self::Session(a), Self::Session(b)) => a.cmp(b),
            (Self::Parameter(_), Self::Session(_)) => Ordering::Less,
            (Self::Session(_), Self::Parameter(_)) => Ordering::Greater,
            _ => Ordering::Equal,
        }
    }
}

/// The list owns its terms throughout, including on quota refusal.
pub fn normalize_sum<T: SumTerm, L: Default + AsMut<Vec<T>>>(
    mut pending: L,
    work: &mut TypeWork<'_>,
) -> Result<L, TypeLimit> {
    work.reserve(1, 0, 0)?;
    let mut result = L::default();
    let terms = result.as_mut();
    let pending = pending.as_mut();
    let mut constant = Magnitude::default();
    while let Some(part) = pending.last() {
        work.reserve(0, 0, 1)?;
        match part.classify() {
            TermKind::Sum(len) => {
                work.extent(0, len, len)?;
                let parts =
                    pending.pop().expect("pending sum term").into_parts();
                pending.extend(parts);
            }
            TermKind::Number(number) => {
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
                let added = constant.add(number);
                pending.pop().expect("pending sum term");
                constant = added;
            }
            TermKind::Other(_) => {
                work.reserve(0, 1, 1)?;
                terms.push(pending.pop().expect("pending sum term"));
            }
        }
    }
    if work.charge.is_some() {
        work.extent(0, 0, terms.len())?;
        let width = terms
            .iter()
            .map(|term| match term.classify() {
                TermKind::Other(width) => width,
                _ => 1,
            })
            .max()
            .unwrap_or(1);
        let comparisons = terms
            .len()
            .checked_mul(terms.len())
            .and_then(|n| n.checked_mul(width.checked_add(1)?))
            .ok_or(TypeLimit)?;
        work.extent(1, terms.len(), comparisons)?;
    }
    terms.sort_by(T::number_order);
    if constant != Magnitude::default() || terms.is_empty() {
        work.reserve(1, 1, 1)?;
        terms.push(T::from_number(constant));
    }
    if terms.len() == 1 {
        return Ok(result);
    }
    work.reserve(1, 1, 1)?;
    let parts = core::mem::take(terms);
    *terms = alloc::vec![T::from_sum(parts)];
    Ok(result)
}
