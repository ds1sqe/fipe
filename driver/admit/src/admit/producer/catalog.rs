#![deny(clippy::wildcard_enum_match_arm)]

//! The published catalog owns checked tables, tracks creation generations, proves intrinsic
//! declarations, copies and validates generations, and rebuilds itself for transfer.

use super::scripts::{between, replayed};
use crate::hir;
use crate::infer::{catalog::CheckedDeclarations, declarations::Projection};
use crate::meter::{transfer::TransferMeter, Charges, RunBound, RunMeter};
use crate::value::copy::tables::TableCopy;
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, vec::Vec};
use core::cell::RefCell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Namespace,
    Key,
    Meaning,
    Dispatch,
    Definition,
    Declaration,
    Module,
    Test,
    Entry,
    Node,
    Slot,
    Session,
}
impl Space {
    const COUNT: usize = 12;
}

/// Creation generations are independent of reusable numeric table positions.
pub struct Generations {
    pub(super) spaces: Vec<Vec<u64>>,
    pub(super) rows: Vec<Vec<u64>>,
}
crate::codec::codec_struct!(Generations { spaces, rows });
impl Generations {
    pub(crate) fn transfer_copy(
        &self,
        meter: &mut TransferMeter,
    ) -> Result<Self, super::TransferError> {
        meter.node()?;
        let mut spaces = Vec::new();
        let mut rows = Vec::new();
        meter.payload::<Vec<u64>>(self.spaces.len())?;
        meter.payload::<Vec<u64>>(self.rows.len())?;
        meter.grow(&mut spaces, self.spaces.len())?;
        meter.grow(&mut rows, self.rows.len())?;
        for original in &self.spaces {
            meter.payload::<u64>(original.len())?;
            spaces.push(meter.scalars(original)?);
        }
        for original in &self.rows {
            meter.payload::<u64>(original.len())?;
            rows.push(meter.scalars(original)?);
        }
        Ok(Self { spaces, rows })
    }

    fn transfer_valid(
        &self,
        tables: &hir::Tables,
        meter: &mut TransferMeter,
    ) -> Result<bool, super::TransferError> {
        let lengths = [
            tables.namespaces.len(),
            tables.keys.len(),
            tables.meanings.len(),
            tables.dispatch.len(),
            tables.definitions.len(),
            tables.declarations.len(),
            tables.modules.len(),
            tables.tests.len(),
            tables.entries.len(),
            tables.nodes.len(),
            tables.slots.len(),
            tables.session_meanings.len(),
        ];
        meter.work(Space::COUNT)?;
        if self.spaces.len() != Space::COUNT
            || self.rows.len() != tables.dispatch.len()
        {
            return Ok(false);
        }
        if self
            .spaces
            .iter()
            .zip(lengths)
            .any(|(space, length)| space.len() != length)
        {
            return Ok(false);
        }
        meter.work(self.rows.len())?;
        if !self.rows.iter().zip(&tables.dispatch).all(
            |(generations, dispatch)| generations.len() == dispatch.rows.len(),
        ) {
            return Ok(false);
        }
        let mut issued = Vec::new();
        for space in self.spaces.iter().chain(&self.rows) {
            meter.work(space.len())?;
            if space.first() == Some(&0)
                || space.windows(2).any(|pair| pair[0] >= pair[1])
            {
                return Ok(false);
            }
            meter.grow(&mut issued, space.len())?;
            issued.extend_from_slice(space);
        }
        // Issuance is global across spaces and rows, with gaps after retirement.
        let comparisons = issued
            .len()
            .checked_mul(
                (usize::BITS - issued.len().leading_zeros()) as usize * 8,
            )
            .ok_or(super::RunBound::Work)?;
        meter.work(comparisons)?;
        issued.sort_unstable();
        Ok(!issued.windows(2).any(|pair| pair[0] == pair[1]))
    }

    #[cfg(test)]
    pub(crate) fn transfer_test_spaces(&mut self) -> &mut [Vec<u64>] {
        &mut self.spaces
    }

    pub(super) fn extend(
        original: &hir::Tables,
        before: Option<&Self>,
        next: &mut u64,
        meter: &RunMeter,
    ) -> Result<Self, RunBound> {
        let lengths = [
            original.namespaces.len(),
            original.keys.len(),
            original.meanings.len(),
            original.dispatch.len(),
            original.definitions.len(),
            original.declarations.len(),
            original.modules.len(),
            original.tests.len(),
            original.entries.len(),
            original.nodes.len(),
            original.slots.len(),
            original.session_meanings.len(),
        ];
        meter.nodes(1)?;
        meter.edges(Space::COUNT)?;
        let mut spaces = Vec::new();
        let mut copy =
            |length: usize, previous: &[u64]| -> Result<Vec<u64>, RunBound> {
                meter.nodes(length)?;
                meter.edges(length)?;
                let mut generations = Vec::with_capacity(length);
                generations.extend(previous.iter().take(length).copied());
                while generations.len() < length {
                    let generation = *next;
                    *next = next.checked_add(1).ok_or(RunBound::Nodes)?;
                    generations.push(generation);
                }
                Ok(generations)
            };
        for (index, length) in lengths.into_iter().enumerate() {
            spaces.push(copy(
                length,
                before
                    .and_then(|before| before.spaces.get(index))
                    .map_or(&[], Vec::as_slice),
            )?);
        }
        meter.edges(original.dispatch.len())?;
        let mut rows = Vec::new();
        for (index, dispatch) in original.dispatch.iter().enumerate() {
            rows.push(copy(
                dispatch.rows.len(),
                before
                    .and_then(|before| before.rows.get(index))
                    .map_or(&[], Vec::as_slice),
            )?);
        }
        Ok(Self { spaces, rows })
    }
    pub(crate) fn get(&self, space: Space, index: usize) -> Option<u64> {
        self.spaces.get(space as usize)?.get(index).copied()
    }
    /// Whether everything `earlier` has in `space` is here too, at the same
    /// place. A catalog takes the front of an earlier one and adds numbers
    /// that no other has, so where one number is equal all before it are.
    pub(crate) fn follows(&self, earlier: &Self, space: Space) -> bool {
        let numbers = &earlier.spaces[space as usize];
        numbers.last().is_none_or(|last| {
            self.get(space, numbers.len() - 1) == Some(*last)
        })
    }
    /// [`Self::follows`] in every space and in the rows of every dispatch.
    /// Every accepted line adds a namespace, so that space alone would do;
    /// comparing all does not depend on what a line adds.
    pub(crate) fn holds(&self, earlier: &Self) -> bool {
        let follows = |(numbers, earlier): (&Vec<u64>, &Vec<u64>)| {
            earlier
                .last()
                .is_none_or(|last| numbers.get(earlier.len() - 1) == Some(last))
        };
        self.rows.len() >= earlier.rows.len()
            && self.spaces.iter().zip(&earlier.spaces).all(follows)
            && self.rows.iter().zip(&earlier.rows).all(follows)
    }
    pub(crate) fn row(&self, dispatch: usize, row: usize) -> Option<u64> {
        self.rows.get(dispatch)?.get(row).copied()
    }
}

/// The members of one catalog that a comparison found in one other list of
/// declarations. Errors are not kept.
#[derive(Default)]
struct Found {
    /// The list, held so that no later one can have its address.
    target: Rc<Vec<Projection>>,
    /// For each member of the catalog, the selector in `target` and what the
    /// comparison charged.
    members: BTreeMap<usize, (usize, Charges)>,
}
/// What a catalog keeps of its comparisons with the Prelude's own
/// declarations and with those of the offers it was last compared with.
#[derive(Default)]
pub(super) struct Comparisons {
    intrinsics: RefCell<Found>,
    offers: RefCell<Found>,
}

/// The only owner that can release a private executable table allocation.
/// Every checked program retains this owner alongside its private raw Rc.
pub struct Catalog {
    pub(crate) tables: Rc<RefCell<hir::Tables>>,
    pub(crate) checked_declarations: Rc<CheckedDeclarations>,
    pub(crate) prelude_selectors: Vec<Option<usize>>,
    pub(crate) generations: Generations,
    pub(crate) revision: u64,
    pub(super) source: Box<str>,
    /// Boxed, as a transfer is charged for the size of this struct.
    pub(super) compared: Box<Comparisons>,
}
impl Catalog {
    /// Only sealed transfer reconstruction supplies these owned checked fields.
    /// The packet remains private; this is not a public Program admission API.
    pub(crate) fn transfer_reconstruct(
        tables: Rc<core::cell::RefCell<hir::Tables>>,
        checked_declarations: Rc<CheckedDeclarations>,
        prelude_selectors: Vec<Option<usize>>,
        generations: Generations,
        revision: u64,
        meter: &mut TransferMeter,
    ) -> Result<Self, super::TransferError> {
        let table = tables.borrow();
        meter.work(table.declarations.len())?;
        let selectors_valid = table.declarations.iter().all(|declaration| {
            Some(declaration.namespace) != table.prelude_namespace
                || declaration.index < prelude_selectors.len()
        });
        if !selectors_valid || !generations.transfer_valid(&table, meter)? {
            return Err(super::TransferError::InvalidPacket {
                at: super::Locator::default(),
            });
        }
        drop(table);
        Ok(Self {
            tables,
            checked_declarations,
            prelude_selectors,
            generations,
            revision,
            source: Box::default(),
            compared: Box::default(),
        })
    }

    /// The selector of the member `required` in the declarations of offers.
    pub(crate) fn offered(
        &self,
        offers: &CheckedDeclarations,
        required: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, super::Error> {
        self.corresponding(&self.compared.offers, offers, required, meter)
    }

    /// The selector in `target` of the member `required` of this catalog. A
    /// member already in `found` is charged what finding it charged and is
    /// not compared again. When that charge does not fit, the comparison is
    /// made, so that it names the bound where it stops.
    fn corresponding(
        &self,
        found: &RefCell<Found>,
        target: &CheckedDeclarations,
        required: usize,
        meter: &Rc<RunMeter>,
    ) -> Result<usize, super::Error> {
        let mut found = found.borrow_mut();
        if !Rc::ptr_eq(&found.target, &target.projections) {
            *found = Found {
                target: Rc::clone(&target.projections),
                members: BTreeMap::new(),
            };
        }
        if let Some((selector, charges)) = found.members.get(&required) {
            if replayed(meter, *charges) {
                return Ok(*selector);
            }
        }
        #[cfg(test)]
        super::MEMBER_COMPARISONS.with(|n| n.set(n.get() + 1));
        let before = meter.charges();
        let selector = crate::infer::declarations::corresponding(
            target,
            &self.checked_declarations,
            required,
            super::Limits {
                modules: usize::MAX,
                members: usize::MAX,
                nodes: usize::MAX,
                work: u64::MAX,
            },
            Rc::clone(meter),
        )?;
        let charges = between(before, meter.charges());
        found.members.insert(required, (selector, charges));
        Ok(selector)
    }

    pub(crate) fn prove_intrinsic(
        &self,
        declaration: usize,
        target: &CheckedDeclarations,
        meter: &Rc<RunMeter>,
        at: super::Locator,
    ) -> Result<(), super::RunError> {
        use super::{RunBound, RunError};
        let invalid = || RunError::InvalidContract { at };
        let tables = self.tables.borrow();
        let original =
            tables.declarations.get(declaration).ok_or_else(invalid)?;
        if Some(original.namespace) != tables.prelude_namespace {
            return Err(invalid());
        }
        meter.work(1)?;
        let required = self
            .prelude_selectors
            .get(original.index)
            .copied()
            .flatten()
            .ok_or_else(invalid)?;
        self.corresponding(&self.compared.intrinsics, target, required, meter)
            .map_err(|error| {
                if let Some(bound) = meter.exhausted() {
                    return RunError::LimitExceeded { bound, at };
                }
                match error {
                    super::Error::MissingMember { .. } => {
                        RunError::MissingIntrinsic { declaration, at }
                    }
                    super::Error::IncompatibleDeclaration { .. } => {
                        RunError::IncompatibleIntrinsic { declaration, at }
                    }
                    super::Error::InvalidContract { .. }
                    | super::Error::InvalidMember { .. }
                    | super::Error::LimitExceeded { .. } => invalid(),
                }
            })?;
        meter.work(
            u64::try_from(original.label.len())
                .map_err(|_| meter.refuse(RunBound::Work))?,
        )?;
        if !crate::vm::Natives::known(&original.label) {
            return Err(RunError::MissingIntrinsic { declaration, at });
        }
        Ok(())
    }
}
impl Drop for Catalog {
    fn drop(&mut self) {
        drop(TableCopy(core::mem::take(&mut *self.tables.borrow_mut())));
    }
}
