#![deny(clippy::wildcard_enum_match_arm)]

use super::{Locator, RunError, RunLimits, RunMeter};
use crate::error::{adm, Entry, Kind};
use alloc::{rc::Rc, string::String, vec::Vec};
use core::fmt;

/// Independent logical transfer quotas. These confer no execution authority
/// and do not bound allocator overhead, RSS, CPU time or latency.
///
/// The 512 MiB allocation default covers the measured checked callable builds.
/// Larger builds need an explicitly larger allowance. Other transfer defaults
/// are 64 MiB each for packet bytes and decoded payload, depth 256, and 65,536
/// roots; ordinary graph/work quotas apply independently.
///
/// Controlled buffers prepay capacities and element layouts, including type
/// copy/fit buffers, boxes and limbs. Appended vectors prepay four slots per
/// element (minimum four, or eight for bytes) for cumulative reallocations.
/// Prepaid copier/index/traversal counter reservations bypass the observer;
/// opaque proof callbacks retain its conservative 512-byte slots (eight per
/// node/member, four per edge) and 64 bytes per work unit. Both methods share
/// the same ledger and reserve before allocation. Ordinary admission has no
/// transfer observer.
///
/// Non-finite floats, non-canonical Big integers and malformed creation
/// generation/revision counters refuse [`TransferError::InvalidPacket`].
///
/// Measured with Rust 1.98.1, 64-bit debug builds, including checked
/// Prelude evidence. Independent fresh export/import meters were checked
/// against external cumulative allocator requests including reallocations;
/// import excludes the cost of building offers.
/// Import is the minimum successful allowance from exact/one-less binary
/// boundary search. Packet bytes count structured content, not wire length.
///
/// | Program | Packet bytes | Export | Import |
/// | --- | ---: | ---: | ---: |
/// | Captured Text closure | 5,155,709 | 144,881,434 | 170,742,419 |
/// | Integer identity | 5,150,813 | 144,006,757 | 145,593,868 |
/// | Standard `wc.fipe` | 6,193,848 | 166,207,110 | 373,473,965 |
/// | Prelude map/filter/sort | 5,178,070 | 164,260,654 | 252,801,091 |
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransferLimits {
    /// Ordinary graph, comparison and work quotas for this attempt.
    pub run: RunLimits,
    /// Logical structured packet bytes, including its source evidence.
    pub bytes: usize,
    /// Logical reconstructed payload bytes, excluding reference headers.
    pub payload: usize,
    /// Conservative logical cumulative allowance, reserved before allocation,
    /// including temporary storage; not allocator bytes or resident memory.
    /// Callable packets retain checked type and catalog evidence used by the
    /// destination gate and VM, including Prelude.
    pub allocations: usize,
    /// Maximum value, type or predicate path depth, including aliased paths.
    pub depth: usize,
    /// Number of retained roots, including selected constants and globals.
    pub roots: usize,
}
impl Default for TransferLimits {
    fn default() -> Self {
        Self {
            run: RunLimits::default(),
            bytes: 64 * 1024 * 1024,
            payload: 64 * 1024 * 1024,
            allocations: 512 * 1024 * 1024,
            depth: 256,
            roots: 65_536,
        }
    }
}

/// The independent transfer quota that refused an attempt; never a permit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferBound {
    /// Logical structured snapshot bytes.
    Bytes,
    /// Logical decoded content bytes.
    Payload,
    /// Conservative allocation-request charge.
    Allocations,
    /// Deepest value/type/predicate path.
    Depth,
    /// Retained value, constant and global roots.
    Roots,
}

/// Logical charges of a successful export. Counts describe the owned graph,
/// not physical memory copies or execution authority on another machine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferCharges {
    /// Graph and work charges; these are not VM fuel.
    pub run: super::Charges,
    /// Logical structured snapshot bytes.
    pub bytes: usize,
    /// Logical decoded content bytes.
    pub payload: usize,
    /// Conservative allocation-request charge.
    pub allocations: usize,
    /// Deepest encountered path, including aliases.
    pub depth: usize,
    /// Retained roots.
    pub roots: usize,
}

/// A pure transfer refusal. Successful source admission never substitutes for
/// the destination's checked execution gate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// An existing checked-state, provenance or admission refusal.
    Run(RunError),
    /// Private structure, build or immutable graph correspondence is invalid.
    InvalidPacket { at: Locator },
    /// A real owner-affine resource occurs in the selected graph.
    Affinity { at: Locator },
    /// An independent transfer quota was exceeded before the refused work.
    LimitExceeded { bound: TransferBound, at: Locator },
}

impl TransferError {
    /// The catalogue label and detail, without a tool or source prefix.
    ///
    /// ```
    /// use fipe_base::meter::{RunError, transfer::TransferError};
    /// let cause = RunError::RunPaused;
    /// let expected = cause.diagnostic().to_string();
    /// let error = TransferError::Run(cause);
    /// assert_eq!(error.diagnostic().to_string(), expected);
    /// ```
    #[must_use]
    pub fn diagnostic(&self) -> impl fmt::Display + '_ {
        super::error::labelled(self.entry(), self)
    }

    /// The catalogue entry for this error.
    ///
    /// ```
    /// use fipe_base::meter::transfer::TransferError;
    /// let error = TransferError::Run(fipe_base::meter::RunError::InvalidCall);
    /// assert_eq!(error.entry().code, "admission.invalid-call");
    /// ```
    #[must_use]
    pub const fn entry(&self) -> &'static Entry {
        match self {
            Self::Run(inner) => inner.entry(),
            Self::InvalidPacket { .. } => &adm::INVALID_PACKET,
            Self::Affinity { .. } => &adm::AFFINITY,
            Self::LimitExceeded { .. } => &adm::TRANSFER_LIMIT,
        }
    }

    /// The diagnostic kind of this error.
    ///
    /// ```
    /// use fipe_base::meter::transfer::TransferError;
    /// use fipe_base::error::Kind;
    /// let error = TransferError::Run(fipe_base::meter::RunError::InvalidCall);
    /// assert_eq!(error.kind(), Kind::Usage);
    /// ```
    #[must_use]
    pub const fn kind(&self) -> Kind {
        self.entry().kind
    }
}

impl fmt::Display for TransferError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(error) => error.fmt(f),
            Self::InvalidPacket { .. } => f.write_str(
                "the data does not form a valid snapshot for transfer",
            ),
            Self::Affinity { .. } => {
                f.write_str("a resource cannot leave its owning machine")
            }
            Self::LimitExceeded { bound, .. } => {
                let name = match bound {
                    TransferBound::Bytes => "packet bytes",
                    TransferBound::Payload => "decoded payload bytes",
                    TransferBound::Allocations => "allocation bytes",
                    TransferBound::Depth => "path depth",
                    TransferBound::Roots => "retained roots",
                };
                write!(f, "the transfer exceeds its limit on {name}")
            }
        }
    }
}

impl From<RunError> for TransferError {
    fn from(error: RunError) -> Self {
        Self::Run(error)
    }
}
impl From<super::RunBound> for TransferError {
    fn from(bound: super::RunBound) -> Self {
        Self::Run(bound.into())
    }
}

/// Reports an invalid packet with the default locator.
pub fn invalid() -> TransferError {
    TransferError::InvalidPacket {
        at: Locator::default(),
    }
}
/// Reports exhaustion of a transfer quota with the default locator.
pub fn bounded(bound: TransferBound) -> TransferError {
    TransferError::LimitExceeded {
        bound,
        at: Locator::default(),
    }
}

/// Accounts for one graph transfer and its shared run and allocation costs.
pub struct TransferMeter {
    pub(crate) run: Rc<RunMeter>,
    pub(crate) limits: TransferLimits,
    pub(crate) used: TransferCharges,
    pub(crate) inspecting: bool,
    // Data accounts for each backing once and each root/child occurrence once.
    // A scalar field or typed ordinal is part of that prepaid occurrence.
    pub(crate) data_only: bool,
    // A cache meter charges nothing: the store is trusted like the binary.
    // It still bounds depth, so whatever freezes also thaws.
    pub(crate) trusted: bool,
    pub(crate) allocations: Rc<crate::meter::TransferAllocations>,
}
impl TransferMeter {
    /// Creates a transfer meter and charges the layout of its shared
    /// counters.
    ///
    /// ```
    /// use fipe_base::meter::transfer::{TransferLimits, TransferMeter};
    ///
    /// let meter = TransferMeter::new(TransferLimits::default()).unwrap();
    /// assert!(meter.finish().allocations > 0);
    /// ```
    pub fn new(limits: TransferLimits) -> Result<Self, TransferError> {
        let allocation = core::mem::size_of::<RunMeter>()
            + core::mem::size_of::<crate::meter::TransferAllocations>()
            + 4 * core::mem::size_of::<usize>();
        if allocation > limits.allocations {
            return Err(bounded(TransferBound::Allocations));
        }
        let allocations =
            Rc::new(crate::meter::TransferAllocations::new(limits.allocations));
        let mut meter = Self {
            run: Rc::new(RunMeter::for_transfer(
                limits.run,
                Rc::clone(&allocations),
            )),
            limits,
            used: TransferCharges::default(),
            inspecting: false,
            data_only: false,
            trusted: false,
            allocations,
        };
        meter.add(TransferBound::Allocations, allocation)?;
        Ok(meter)
    }

    /// Borrows the run meter shared by operations in this transfer.
    ///
    /// ```
    /// use fipe_base::meter::transfer::{TransferLimits, TransferMeter};
    ///
    /// let meter = TransferMeter::new(TransferLimits::default()).unwrap();
    /// assert!(meter.run().is_transfer());
    /// ```
    pub const fn run(&self) -> &Rc<RunMeter> {
        &self.run
    }

    /// Returns the transfer counters before the shared run and allocation
    /// totals are collected by `finish`.
    ///
    /// ```
    /// use fipe_base::meter::transfer::{TransferLimits, TransferMeter};
    ///
    /// let meter = TransferMeter::new(TransferLimits::default()).unwrap();
    /// assert_eq!(meter.used().roots, 0);
    /// ```
    pub const fn used(&self) -> TransferCharges {
        self.used
    }

    /// Reports whether trusted-cache accounting is enabled.
    ///
    /// ```
    /// use fipe_base::meter::transfer::{TransferLimits, TransferMeter};
    ///
    /// let meter = TransferMeter::new(TransferLimits::default()).unwrap();
    /// assert!(!meter.is_trusted());
    /// assert!(meter.trusted().is_trusted());
    /// ```
    pub const fn is_trusted(&self) -> bool {
        self.trusted
    }

    /// Reports whether this transfer uses data-only accounting.
    ///
    /// ```
    /// use fipe_base::meter::transfer::{TransferLimits, TransferMeter};
    ///
    /// let meter = TransferMeter::new(TransferLimits::default()).unwrap();
    /// assert!(!meter.data_only());
    /// ```
    pub const fn data_only(&self) -> bool {
        self.data_only
    }

    /// Enables data-only accounting. Once enabled, it stays enabled for the
    /// rest of this transfer.
    ///
    /// ```
    /// use fipe_base::meter::transfer::{TransferLimits, TransferMeter};
    ///
    /// let mut meter = TransferMeter::new(TransferLimits::default()).unwrap();
    /// meter.set_data_only();
    /// assert!(meter.data_only());
    /// ```
    pub const fn set_data_only(&mut self) {
        self.data_only = true;
    }

    /// This meter, charging no transfer quota from now on.
    #[must_use]
    pub const fn trusted(mut self) -> Self {
        self.trusted = true;
        self
    }
    /// Charges an additive quota. Use `depth` to record a path maximum.
    pub fn add(
        &mut self,
        bound: TransferBound,
        count: usize,
    ) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
        if bound == TransferBound::Allocations {
            return self
                .allocations
                .reserve(count)
                .map_err(|()| bounded(bound));
        }
        if self.inspecting
            && matches!(bound, TransferBound::Bytes | TransferBound::Payload)
        {
            return Ok(());
        }
        let (used, limit) = match bound {
            TransferBound::Bytes => (&mut self.used.bytes, self.limits.bytes),
            TransferBound::Payload => {
                (&mut self.used.payload, self.limits.payload)
            }
            TransferBound::Allocations => {
                unreachable!("shared allocation ledger")
            }
            TransferBound::Roots => (&mut self.used.roots, self.limits.roots),
            TransferBound::Depth => return Err(invalid()),
        };
        *used = used
            .checked_add(count)
            .filter(|n| *n <= limit)
            .ok_or_else(|| bounded(bound))?;
        Ok(())
    }
    /// Checks the path depth and records the greatest depth seen.
    pub fn depth(&mut self, depth: usize) -> Result<(), TransferError> {
        if depth > self.limits.depth {
            return Err(bounded(TransferBound::Depth));
        }
        self.used.depth = self.used.depth.max(depth);
        Ok(())
    }
    /// Charges the allocation layout of `count` elements of `T`.
    pub fn allocation<T>(&mut self, count: usize) -> Result<(), TransferError> {
        let bytes = core::mem::size_of::<T>()
            .checked_mul(count)
            .ok_or_else(|| bounded(TransferBound::Allocations))?;
        self.add(TransferBound::Allocations, bytes)
    }
    /// Charges the payload layout of `count` elements of `T`.
    pub fn payload<T>(&mut self, count: usize) -> Result<(), TransferError> {
        self.add(
            TransferBound::Payload,
            core::mem::size_of::<T>()
                .checked_mul(count)
                .ok_or_else(|| bounded(TransferBound::Payload))?,
        )
    }
    /// Runs an inspection with byte and payload charges suspended.
    pub fn inspect<T>(
        &mut self,
        inspect: impl FnOnce(&mut Self) -> Result<T, TransferError>,
    ) -> Result<T, TransferError> {
        let previous = self.inspecting;
        self.inspecting = true;
        let result = inspect(self);
        self.inspecting = previous;
        result
    }
    /// Runs an operation while observing run reservations for transfer scratch allocations.
    pub fn observe<T>(
        &mut self,
        operation: impl FnOnce(&mut Self) -> Result<T, TransferError>,
    ) -> Result<T, TransferError> {
        struct Restore(Rc<crate::meter::TransferAllocations>, bool);
        impl Drop for Restore {
            fn drop(&mut self) {
                self.0.observing.set(self.1);
            }
        }
        let restore = Restore(
            Rc::clone(&self.allocations),
            self.allocations.observing.replace(true),
        );
        let result = operation(self);
        let exhausted = restore.0.exhausted.get();
        drop(restore);
        if exhausted {
            Err(bounded(TransferBound::Allocations))
        } else {
            result
        }
    }
    /// Charges lookup work for an identity table of the given length.
    pub fn identity_work(&self, length: usize) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
        self.run.transfer_identity_work(length)?;
        Ok(())
    }
    /// Prepays the lookup and a full tree node for a new identity.
    pub fn identity_insert<K, V>(
        &mut self,
        length: usize,
    ) -> Result<(), TransferError> {
        self.identity_work(length)?;
        // Insert-only B-trees have at most one nonempty node per key. Prepay
        // a full node (keys, values, edges and header) for each new identity.
        self.allocation::<(K, V, usize, usize)>(16)
    }

    /// Grows a vector after reserving space and the work of moving its contents.
    pub fn grow<T>(
        &mut self,
        values: &mut Vec<T>,
        additional: usize,
    ) -> Result<(), TransferError> {
        if self.trusted {
            values.reserve(additional);
            return Ok(());
        }
        let needed = values
            .len()
            .checked_add(additional)
            .ok_or_else(|| bounded(TransferBound::Allocations))?;
        if needed > values.capacity() {
            let requested = needed.max(
                values
                    .capacity()
                    .checked_mul(2)
                    .ok_or_else(|| bounded(TransferBound::Allocations))?,
            );
            self.allocation::<T>(requested)?;
            self.work(values.len())?;
            values.reserve_exact(requested - values.len());
        }
        Ok(())
    }
    /// Charges logical work whose storage is accounted for separately.
    pub fn work(&self, amount: usize) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
        self.run.transfer_charge(super::Charges {
            work: u64::try_from(amount).map_err(|_| super::RunBound::Work)?,
            ..super::Charges::default()
        })?;
        Ok(())
    }
    /// Collects the final counters, including shared run and allocation charges.
    pub fn finish(mut self) -> TransferCharges {
        self.used.run = self.run.charges();
        self.used.allocations = self.allocations.used.get();
        self.used
    }

    /// Charges a graph node and its work unit.
    pub fn node(&self) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
        self.run.transfer_charge(super::Charges {
            nodes: 1,
            work: 1,
            ..super::Charges::default()
        })?;
        Ok(())
    }

    /// Charges graph edges and their work units.
    pub fn edges(&self, count: usize) -> Result<(), TransferError> {
        if self.trusted {
            return Ok(());
        }
        self.run.transfer_charge(super::Charges {
            edges: count,
            work: u64::try_from(count).unwrap_or(u64::MAX),
            ..super::Charges::default()
        })?;
        Ok(())
    }

    /// Copies scalar elements after charging edges, work, packet bytes and storage.
    pub fn scalars<T: Copy>(
        &mut self,
        values: &[T],
    ) -> Result<Vec<T>, TransferError> {
        self.edges(values.len())?;
        self.work(values.len())?;
        self.add(
            TransferBound::Bytes,
            core::mem::size_of::<T>()
                .checked_mul(values.len())
                .and_then(|n| n.checked_add(8))
                .ok_or_else(invalid)?,
        )?;
        self.allocation::<T>(values.len())?;
        Ok(values.to_vec())
    }

    /// Copies an integer magnitude after charging its limb storage and work.
    pub fn magnitude(
        &mut self,
        value: &crate::token::Magnitude,
    ) -> Result<crate::token::Magnitude, TransferError> {
        let bytes = value
            .bit_length()
            .div_ceil(64)
            .checked_mul(8)
            .ok_or_else(invalid)?;
        self.work(bytes)?;
        self.add(
            TransferBound::Bytes,
            bytes.checked_add(8).ok_or_else(invalid)?,
        )?;
        self.add(TransferBound::Payload, bytes)?;
        self.allocation::<u8>(bytes)?;
        Ok(value.clone())
    }

    /// Copies text after reserving its transfer costs.
    pub fn text(&mut self, value: &str) -> Result<String, TransferError> {
        self.reserve_text(value)?;
        Ok(String::from(value))
    }

    /// Reserves work, packet bytes, payload and allocation for a text copy.
    pub fn reserve_text(&mut self, value: &str) -> Result<(), TransferError> {
        self.work(value.len())?;
        self.add(
            TransferBound::Bytes,
            value.len().checked_add(8).ok_or_else(invalid)?,
        )?;
        self.add(TransferBound::Payload, value.len())?;
        self.allocation::<u8>(value.len())?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "transfer_tests.rs"]
mod tests;
