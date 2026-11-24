//! Inclusive logical accounting shared by independent preparation/event meters.
use alloc::rc::Rc;
use core::cell::Cell;

/// Transfer proof scratch uses bounded logical slots, not allocator telemetry.
pub(super) const TRANSFER_SCRATCH_SLOT: usize = 512;

#[derive(Debug)]
pub(super) struct TransferAllocations {
    limit: usize,
    pub(super) used: Cell<usize>,
    pub(super) observing: Cell<bool>,
    pub(super) exhausted: Cell<bool>,
}
impl TransferAllocations {
    pub(super) const fn new(limit: usize) -> Self {
        Self {
            limit,
            used: Cell::new(0),
            observing: Cell::new(false),
            exhausted: Cell::new(false),
        }
    }
    pub(super) fn reserve(&self, bytes: usize) -> Result<(), ()> {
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
/// Profile construction uses its own meter.
pub type ProfileLimits = RunLimits;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunBound {
    Nodes,
    Edges,
    Members,
    Work,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Charges {
    pub nodes: usize,
    pub edges: usize,
    pub members: usize,
    pub work: u64,
}

#[derive(Debug)]
pub struct RunMeter {
    limits: RunLimits,
    charges: Cell<Charges>,
    exhausted: Cell<Option<RunBound>>,
    transfer_allocations: Option<Rc<TransferAllocations>>,
    #[cfg(test)]
    layout_calls: Cell<usize>,
}
impl RunMeter {
    pub(crate) const fn new(limits: RunLimits) -> Self {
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
            #[cfg(test)]
            layout_calls: Cell::new(0),
        }
    }
    pub(super) fn for_transfer(
        limits: RunLimits,
        allocations: Rc<TransferAllocations>,
    ) -> Self {
        Self {
            transfer_allocations: Some(allocations),
            #[cfg(test)]
            layout_calls: Cell::new(0),
            ..Self::new(limits)
        }
    }
    pub(crate) const fn is_transfer(&self) -> bool {
        self.transfer_allocations.is_some()
    }
    #[cfg(test)]
    pub(crate) fn record_transfer_layout(&self) {
        self.layout_calls.set(self.layout_calls.get() + 1);
    }
    #[cfg(test)]
    pub(crate) const fn transfer_layout_calls(&self) -> usize {
        self.layout_calls.get()
    }
    /// Counter work whose allocations have separate layout reservations.
    pub(crate) fn transfer_charge(
        &self,
        amount: Charges,
    ) -> Result<(), RunBound> {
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
    pub(crate) fn transfer_allocation<T>(
        &self,
        count: usize,
    ) -> Result<(), RunBound> {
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
    pub(crate) fn transfer_identity_work(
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
    pub(crate) fn transfer_grow<T>(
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
    pub(crate) fn fits(&self, amount: Charges) -> bool {
        self.exhausted.get().is_none() && self.proposed(amount).is_ok()
    }

    /// Reserve every counter atomically, before the operation or allocation.
    pub(crate) fn reserve(&self, amount: Charges) -> Result<(), RunBound> {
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
    pub(crate) fn refuse(&self, bound: RunBound) -> RunBound {
        let bound = self.exhausted.get().unwrap_or(bound);
        self.exhausted.set(Some(bound));
        bound
    }
    pub(crate) fn work(&self, work: u64) -> Result<(), RunBound> {
        self.reserve(Charges {
            work,
            ..Charges::default()
        })
    }
    pub(crate) fn nodes(&self, nodes: usize) -> Result<(), RunBound> {
        self.reserve(Charges {
            nodes,
            work: u64::try_from(nodes).unwrap_or(u64::MAX),
            ..Charges::default()
        })
    }
    pub(crate) fn edges(&self, edges: usize) -> Result<(), RunBound> {
        self.reserve(Charges {
            edges,
            work: u64::try_from(edges).unwrap_or(u64::MAX),
            ..Charges::default()
        })
    }
    pub(crate) fn members(&self, members: usize) -> Result<(), RunBound> {
        self.reserve(Charges {
            members,
            work: u64::try_from(members).unwrap_or(u64::MAX),
            ..Charges::default()
        })
    }
    pub(crate) const fn charges(&self) -> Charges {
        self.charges.get()
    }
    pub(crate) const fn exhausted(&self) -> Option<RunBound> {
        self.exhausted.get()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inclusive_independent_atomic_limits() {
        for bound in [
            RunBound::Nodes,
            RunBound::Edges,
            RunBound::Members,
            RunBound::Work,
        ] {
            for maximum in [0, 1, 2] {
                let mut limits = RunLimits {
                    nodes: usize::MAX,
                    edges: usize::MAX,
                    members: usize::MAX,
                    work: u64::MAX,
                };
                let mut amount = Charges::default();
                match bound {
                    RunBound::Nodes => {
                        limits.nodes = maximum;
                        amount.nodes = 1;
                    }
                    RunBound::Edges => {
                        limits.edges = maximum;
                        amount.edges = 1;
                    }
                    RunBound::Members => {
                        limits.members = maximum;
                        amount.members = 1;
                    }
                    RunBound::Work => {
                        limits.work = maximum as u64;
                        amount.work = 1;
                    }
                }
                let meter = RunMeter::new(limits);
                for _ in 0..maximum {
                    assert_eq!(meter.reserve(amount), Ok(()));
                }
                let accepted = meter.charges();
                assert_eq!(meter.reserve(amount), Err(bound));
                assert_eq!(meter.charges(), accepted);
                assert_eq!(RunMeter::new(limits).charges(), Charges::default());
            }
        }
        let overflow = RunMeter::new(RunLimits {
            work: u64::MAX,
            ..RunLimits::default()
        });
        let before = overflow.charges();
        assert_eq!(overflow.refuse(RunBound::Work), RunBound::Work);
        assert_eq!(overflow.nodes(0), Err(RunBound::Work));
        assert_eq!(overflow.refuse(RunBound::Nodes), RunBound::Work);
        assert_eq!(overflow.charges(), before);
        let meter = RunMeter::new(RunLimits {
            nodes: usize::MAX,
            edges: usize::MAX,
            members: usize::MAX,
            work: u64::MAX,
        });
        meter
            .reserve(Charges {
                nodes: usize::MAX,
                ..Charges::default()
            })
            .unwrap();
        assert_eq!(meter.nodes(1), Err(RunBound::Nodes));
    }

    #[test]
    fn fits_neither_reserves_nor_poisons() {
        let meter = RunMeter::new(RunLimits {
            work: 10,
            ..RunLimits::default()
        });
        meter.work(4).unwrap();
        let six = Charges {
            work: 6,
            ..Charges::default()
        };
        assert!(meter.fits(six));
        assert!(!meter.fits(Charges { work: 7, ..six }));
        assert_eq!(meter.charges().work, 4);
        assert_eq!(meter.exhausted(), None);
        assert_eq!(meter.reserve(six), Ok(()));
        assert_eq!(meter.work(1), Err(RunBound::Work));
        assert!(!meter.fits(Charges::default()));
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use crate::value::resource::ResourceCache;
    use alloc::rc::Rc;

    #[test]
    fn preserve_original_first_after_freeze_and_retired_generations() {
        let original = ResourceCache::default();
        let first = original
            .preserving_copy(3, &RunMeter::new(RunLimits::default()))
            .unwrap();
        // Original pending projections may first request this stamp after freeze.
        let pending = original.stamp(2);
        assert!(Rc::ptr_eq(&pending, &first.stamp(2)));
        let next = original
            .preserving_copy(4, &RunMeter::new(RunLimits::default()))
            .unwrap();
        assert!(Rc::ptr_eq(&pending, &next.stamp(2)));
        original.truncate(2);
        let replacement = original
            .preserving_copy(3, &RunMeter::new(RunLimits::default()))
            .unwrap();
        assert!(!Rc::ptr_eq(&pending, &replacement.stamp(2)));
        assert!(Rc::ptr_eq(&pending, &first.stamp(2)));
        #[allow(
            clippy::redundant_clone,
            reason = "a cache clone mints fresh stamps; the clone is what this test checks"
        )]
        let fresh = original.clone();
        assert!(!Rc::ptr_eq(&pending, &fresh.stamp(2)));
        drop(fresh);
        let untouched = ResourceCache::default();
        assert!(untouched
            .preserving_copy(
                1,
                &RunMeter::new(RunLimits {
                    nodes: 0,
                    ..RunLimits::default()
                })
            )
            .is_err());
        assert_eq!(untouched.len(), 0);
    }
}
