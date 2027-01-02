//! Inclusive logical accounting shared by independent preparation/event meters.
/// Limits and charges for checking and comparing declarations.
pub mod declarations;
mod error;
/// Quotas and accounting for transfers of owned graphs.
pub mod transfer;

pub use error::{Locator, PrepareError, RunError};

use alloc::{rc::Rc, string::String};
use core::cell::Cell;

/// Transfer proof scratch uses bounded logical slots, not allocator telemetry.
pub const TRANSFER_SCRATCH_SLOT: usize = 512;

/// Tracks cumulative allocation reservations shared by a transfer and its proof callbacks.
#[derive(Debug)]
pub struct TransferAllocations {
    limit: usize,
    pub(crate) used: Cell<usize>,
    pub(crate) observing: Cell<bool>,
    pub(crate) exhausted: Cell<bool>,
}
impl TransferAllocations {
    pub(crate) const fn new(limit: usize) -> Self {
        Self {
            limit,
            used: Cell::new(0),
            observing: Cell::new(false),
            exhausted: Cell::new(false),
        }
    }
    pub(crate) fn reserve(&self, bytes: usize) -> Result<(), ()> {
        self.used
            .get()
            .checked_add(bytes)
            .filter(|used| *used <= self.limit)
            .map_or_else(
                || {
                    self.exhausted.set(true);
                    Err(())
                },
                |used| {
                    self.used.set(used);
                    Ok(())
                },
            )
    }
    fn observe(&self, amount: Charges) -> Result<(), ()> {
        if !self.observing.get() {
            return Ok(());
        }
        // Node/member headers and queues: eight slots. Edges, cloned source
        // arrays and Vec growth: four slots. Work-only bytes/index pairs: four
        // pairs. These include coexisting growth and failure-cleanup storage.
        let bytes = (|| {
            amount
                .nodes
                .checked_add(amount.members)?
                .checked_mul(8 * TRANSFER_SCRATCH_SLOT)?
                .checked_add(
                    amount.edges.checked_mul(4 * TRANSFER_SCRATCH_SLOT)?,
                )?
                .checked_add(
                    usize::try_from(amount.work).ok()?.checked_mul(
                        4 * core::mem::size_of::<(usize, usize)>(),
                    )?,
                )
        })();
        bytes.map_or_else(
            || {
                self.exhausted.set(true);
                Err(())
            },
            |bytes| self.reserve(bytes),
        )
    }
}

/// Logical quotas; these do not impose allocator or wall-clock limits.
///
/// A proof that refuses is tried once more in another way, with the same
/// limits again. So a refused start does up to twice the work they allow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunLimits {
    pub nodes: usize,
    pub edges: usize,
    pub members: usize,
    pub work: u64,
}
impl Default for RunLimits {
    fn default() -> Self {
        Self {
            nodes: 1_000_000,
            edges: 4_000_000,
            members: 65_536,
            work: 100_000_000,
        }
    }
}
/// Preparation uses its own meter, independent of a machine's event and fuel.
pub type ProducerLimits = RunLimits;
/// Building the host's offers uses a separate meter.
pub type OfferLimits = RunLimits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunBound {
    Nodes,
    Edges,
    Members,
    Work,
}

/// What an operation charged. An attempt that was refused and made again in
/// another way ([`RunMeter::attempt`]) is not in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charges {
    pub nodes: usize,
    pub edges: usize,
    pub members: usize,
    pub work: u64,
}

/// Accumulates run charges and remembers the first refused bound.
#[derive(Debug)]
pub struct RunMeter {
    limits: RunLimits,
    charges: Cell<Charges>,
    exhausted: Cell<Option<RunBound>>,
    transfer_allocations: Option<Rc<TransferAllocations>>,
}
impl RunMeter {
    /// Starts an independent run meter with all counters at zero.
    pub const fn new(limits: RunLimits) -> Self {
        Self {
            limits,
            charges: Cell::new(Charges {
                nodes: 0,
                edges: 0,
                members: 0,
                work: 0,
            }),
            exhausted: Cell::new(None),
            transfer_allocations: None,
        }
    }
    pub(crate) fn for_transfer(
        limits: RunLimits,
        allocations: Rc<TransferAllocations>,
    ) -> Self {
        Self {
            transfer_allocations: Some(allocations),
            ..Self::new(limits)
        }
    }
    /// Returns whether this run shares a transfer allocation ledger.
    pub const fn is_transfer(&self) -> bool {
        self.transfer_allocations.is_some()
    }
    /// Counter work whose allocations have separate layout reservations.
    pub fn transfer_charge(&self, amount: Charges) -> Result<(), RunBound> {
        let previous = self
            .transfer_allocations
            .as_ref()
            .map(|observer| observer.observing.replace(false));
        let result = self.reserve(amount);
        if let (Some(observer), Some(previous)) =
            (&self.transfer_allocations, previous)
        {
            observer.observing.set(previous);
        }
        result
    }
    /// Reserves the layout of `count` elements of `T` on the attached transfer ledger, if any.
    pub fn transfer_allocation<T>(&self, count: usize) -> Result<(), RunBound> {
        if let Some(allocations) = &self.transfer_allocations {
            let bytes = core::mem::size_of::<T>()
                .checked_mul(count)
                .ok_or_else(|| {
                    allocations.exhausted.set(true);
                    self.refuse(RunBound::Work)
                })?;
            allocations
                .reserve(bytes)
                .map_err(|()| self.refuse(RunBound::Work))?;
        }
        Ok(())
    }
    /// Charges logarithmic lookup work for an identity table of this length.
    pub fn transfer_identity_work(
        &self,
        length: usize,
    ) -> Result<(), RunBound> {
        let levels = u64::from(usize::BITS - length.leading_zeros()) + 1;
        self.transfer_charge(Charges {
            work: levels
                .checked_mul(12)
                .ok_or_else(|| self.refuse(RunBound::Work))?,
            ..Charges::default()
        })
    }
    /// Reserves vector capacity, charging transfer storage and the work of moving existing elements.
    pub fn transfer_grow<T>(
        &self,
        values: &mut alloc::vec::Vec<T>,
        additional: usize,
    ) -> Result<(), RunBound> {
        let needed = values
            .len()
            .checked_add(additional)
            .ok_or_else(|| self.refuse(RunBound::Work))?;
        if needed > values.capacity() {
            let requested = needed.max(
                values
                    .capacity()
                    .checked_mul(2)
                    .ok_or_else(|| self.refuse(RunBound::Work))?,
            );
            self.transfer_allocation::<T>(requested)?;
            self.transfer_charge(Charges {
                work: u64::try_from(values.len())
                    .map_err(|_| self.refuse(RunBound::Work))?,
                ..Charges::default()
            })?;
            values.reserve_exact(requested - values.len());
        }
        Ok(())
    }

    /// Whether `reserve(amount)` would succeed. Unlike a failed reserve,
    /// a misfit leaves the meter usable.
    pub fn fits(&self, amount: Charges) -> bool {
        self.exhausted.get().is_none() && self.proposed(amount).is_ok()
    }

    /// Reserve every counter atomically, before the operation or allocation.
    pub fn reserve(&self, amount: Charges) -> Result<(), RunBound> {
        if let Some(bound) = self.exhausted.get() {
            return Err(bound);
        }
        match self.proposed(amount) {
            Ok(charges) => {
                if let Some(observer) = &self.transfer_allocations {
                    observer
                        .observe(amount)
                        .map_err(|()| self.refuse(RunBound::Work))?;
                }
                self.charges.set(charges);
                Ok(())
            }
            Err(bound) => Err(self.refuse(bound)),
        }
    }
    fn proposed(&self, amount: Charges) -> Result<Charges, RunBound> {
        let current = self.charges.get();
        let add = |current: usize, amount: usize, maximum: usize, bound| {
            current
                .checked_add(amount)
                .filter(|n| *n <= maximum)
                .ok_or(bound)
        };
        Ok(Charges {
            nodes: add(
                current.nodes,
                amount.nodes,
                self.limits.nodes,
                RunBound::Nodes,
            )?,
            edges: add(
                current.edges,
                amount.edges,
                self.limits.edges,
                RunBound::Edges,
            )?,
            members: add(
                current.members,
                amount.members,
                self.limits.members,
                RunBound::Members,
            )?,
            work: current
                .work
                .checked_add(amount.work)
                .filter(|n| *n <= self.limits.work)
                .ok_or(RunBound::Work)?,
        })
    }
    /// Records a refusal and returns the first bound that exhausted the meter.
    pub fn refuse(&self, bound: RunBound) -> RunBound {
        let bound = self.exhausted.get().unwrap_or(bound);
        self.exhausted.set(Some(bound));
        bound
    }
    /// Runs `attempt`. If it refuses, puts the meter back to where it stood,
    /// so that another attempt is charged as if this one had not been made.
    ///
    /// ```
    /// use fipe_base::meter::{RunBound, RunLimits, RunMeter};
    ///
    /// let meter = RunMeter::new(RunLimits::default());
    /// meter.nodes(3).unwrap();
    /// let refused = meter.attempt(|| meter.nodes(usize::MAX));
    /// assert_eq!(refused, Err(RunBound::Nodes));
    /// assert_eq!((meter.charges().nodes, meter.exhausted()), (3, None));
    /// ```
    ///
    /// # Errors
    /// What `attempt` refuses with.
    pub fn attempt<T, E>(
        &self,
        attempt: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let charges = self.charges.get();
        let exhausted = self.exhausted.get();
        let shared = self.transfer_allocations.as_ref();
        let shared = shared
            .map(|ledger| (ledger, ledger.used.get(), ledger.exhausted.get()));
        attempt().inspect_err(|_| {
            self.charges.set(charges);
            self.exhausted.set(exhausted);
            if let Some((ledger, used, exhausted)) = shared {
                ledger.used.set(used);
                ledger.exhausted.set(exhausted);
            }
        })
    }
    /// Reserves logical work units.
    pub fn work(&self, work: u64) -> Result<(), RunBound> {
        self.reserve(Charges {
            work,
            ..Charges::default()
        })
    }
    /// Reserves nodes and one work unit per node.
    pub fn nodes(&self, nodes: usize) -> Result<(), RunBound> {
        self.reserve(Charges {
            nodes,
            work: u64::try_from(nodes).unwrap_or(u64::MAX),
            ..Charges::default()
        })
    }
    /// Reserves edges and one work unit per edge.
    pub fn edges(&self, edges: usize) -> Result<(), RunBound> {
        self.reserve(Charges {
            edges,
            work: u64::try_from(edges).unwrap_or(u64::MAX),
            ..Charges::default()
        })
    }
    /// Reserves member visits and one work unit per visit.
    pub fn members(&self, members: usize) -> Result<(), RunBound> {
        self.reserve(Charges {
            members,
            work: u64::try_from(members).unwrap_or(u64::MAX),
            ..Charges::default()
        })
    }
    /// Returns the accumulated successful reservations.
    pub const fn charges(&self) -> Charges {
        self.charges.get()
    }
    /// Returns the first refused bound, if a reservation has failed.
    pub const fn exhausted(&self) -> Option<RunBound> {
        self.exhausted.get()
    }
}

/// Copies text after reserving one work unit per byte.
pub fn copy_text(meter: &RunMeter, text: &str) -> Result<String, RunBound> {
    meter.work(u64::try_from(text.len()).map_err(|_| RunBound::Work)?)?;
    Ok(String::from(text))
}

#[cfg(test)]
mod tests;
