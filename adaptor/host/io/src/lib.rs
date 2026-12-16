//! Native byte progress, accounting and retained ownership.
//! The portable configuration provides a checked write cursor, limits and
//! accounting values; the optional `std` feature adds a one-attempt write seam,
//! synchronized books, reservations and shared owner-thread snapshots.
//! Legacy output retains std's `Write::write_all` and `std::fs::write`; it does
//! not use this cursor or seam. Bounded callers own admission and continuation.
#![no_std]
#![deny(clippy::wildcard_enum_match_arm)]
#![forbid(unsafe_code)]
#![allow(clippy::missing_errors_doc, clippy::missing_panics_doc)]
// Guards cover the whole accounting transition, as in the original owner.
#![allow(clippy::significant_drop_tightening)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

mod progress;
pub use progress::{WriteCountError, WriteProgress};
#[cfg(feature = "std")]
pub mod native;

#[cfg(feature = "std")]
mod accounting;
#[cfg(feature = "std")]
mod snapshot;
#[cfg(feature = "std")]
pub use accounting::{Book, Charge, Ledger};
#[cfg(feature = "std")]
pub use snapshot::Snapshot;

/// A native accounting refusal, before any counter is changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountingError {
    /// The amount sum overflows, book roles alias, or retain names a cumulative dimension.
    Exhausted,
    /// A global or local dimension cannot admit the reservation.
    Budget(Dimension),
}

impl AccountingError {
    /// The label a host returns to a Fipe program.
    ///
    /// ```
    /// use fipe_io::{AccountingError, Dimension};
    /// let error = AccountingError::Budget(Dimension::DeliveryBytes);
    /// assert_eq!(error.label(), "Budget(DeliveryBytes)");
    /// ```
    #[must_use]
    pub fn label(self) -> alloc::string::String {
        match self {
            Self::Exhausted => "Exhausted".into(),
            Self::Budget(dimension) => {
                alloc::format!("Budget({})", dimension.label())
            }
        }
    }
}

/// Independently admitted native adapter dimensions; these do not bound Core values or the heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Dimension {
    Tasks,
    PhysicalJobs,
    Backings,
    BackingBytes,
    Views,
    CopyBytes,
    InputBytes,
    OutputBytes,
    HandoffBytes,
    DeliveryBytes,
    CopiedBytes,
    InFlightBytes,
    /// Cumulative bytes a native writer accepted, apart from `OutputBytes`.
    NativeWrittenBytes,
    /// Cumulative native attempts, whatever their byte counts.
    Requests,
}

impl Dimension {
    const fn label(self) -> &'static str {
        match self {
            Self::Tasks => "Tasks",
            Self::PhysicalJobs => "PhysicalJobs",
            Self::Backings => "Backings",
            Self::BackingBytes => "BackingBytes",
            Self::Views => "Views",
            Self::CopyBytes => "CopyBytes",
            Self::InputBytes => "InputBytes",
            Self::OutputBytes => "OutputBytes",
            Self::HandoffBytes => "HandoffBytes",
            Self::DeliveryBytes => "DeliveryBytes",
            Self::CopiedBytes => "CopiedBytes",
            Self::InFlightBytes => "InFlightBytes",
            Self::NativeWrittenBytes => "NativeWrittenBytes",
            Self::Requests => "Requests",
        }
    }
}

const N: usize = 14;
#[derive(Clone, Debug)]
pub struct Limits {
    ceilings: [u64; N],
    pub fuel: u64,
    pub stops: usize,
    pub attempts: usize,
    pub deliveries: usize,
    pub observations: usize,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            ceilings: [1024; N],
            fuel: 100_000,
            stops: 64,
            attempts: 4,
            deliveries: 4,
            observations: 4,
        }
    }
}
impl Limits {
    #[must_use]
    pub const fn with(mut self, dimension: Dimension, ceiling: u64) -> Self {
        self.ceilings[dimension as usize] = ceiling;
        self
    }
    #[must_use]
    pub const fn ceiling(&self, dimension: Dimension) -> u64 {
        self.ceilings[dimension as usize]
    }
    /// Tighten every dimension and pass bound to the smaller configured limit.
    #[must_use]
    pub fn tighten(&self, other: &Self) -> Self {
        let mut result = self.clone();
        for (i, ceiling) in result.ceilings.iter_mut().enumerate() {
            *ceiling = (*ceiling).min(other.ceilings[i]);
        }
        result.fuel = self.fuel.min(other.fuel);
        result.stops = self.stops.min(other.stops);
        result.attempts = self.attempts.min(other.attempts);
        result.deliveries = self.deliveries.min(other.deliveries);
        result.observations = self.observations.min(other.observations);
        result
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Accounting {
    amounts: [u64; N],
    reserved: [u64; N],
    committed: [u64; N],
}
impl Accounting {
    /// Occupancy, or committed plus pending reservations for cumulative dimensions.
    #[must_use]
    pub const fn used(&self, dimension: Dimension) -> u64 {
        self.amounts[dimension as usize]
    }
    #[must_use]
    pub const fn reserved(&self, dimension: Dimension) -> u64 {
        self.reserved[dimension as usize]
    }
    #[must_use]
    pub const fn committed(&self, dimension: Dimension) -> u64 {
        self.committed[dimension as usize]
    }
    #[must_use]
    pub const fn live(&self, dimension: Dimension) -> u64 {
        if cumulative(dimension) {
            0
        } else {
            self.used(dimension)
        }
    }
}
// Exhaustive, so a new dimension must say whether it is cumulative.
const fn cumulative(dimension: Dimension) -> bool {
    match dimension {
        Dimension::InputBytes
        | Dimension::OutputBytes
        | Dimension::HandoffBytes
        | Dimension::DeliveryBytes
        | Dimension::CopiedBytes
        | Dimension::NativeWrittenBytes
        | Dimension::Requests => true,
        Dimension::Tasks
        | Dimension::PhysicalJobs
        | Dimension::Backings
        | Dimension::BackingBytes
        | Dimension::Views
        | Dimension::CopyBytes
        | Dimension::InFlightBytes => false,
    }
}
#[cfg(feature = "std")]
const DIMENSIONS: [Dimension; N] = [
    Dimension::Tasks,
    Dimension::PhysicalJobs,
    Dimension::Backings,
    Dimension::BackingBytes,
    Dimension::Views,
    Dimension::CopyBytes,
    Dimension::InputBytes,
    Dimension::OutputBytes,
    Dimension::HandoffBytes,
    Dimension::DeliveryBytes,
    Dimension::CopiedBytes,
    Dimension::InFlightBytes,
    Dimension::NativeWrittenBytes,
    Dimension::Requests,
];

#[cfg_attr(not(feature = "std"), allow(dead_code))]
fn requested(
    amounts: &[(Dimension, u64)],
) -> Result<[u64; N], AccountingError> {
    let mut requested = [0u64; N];
    for &(dimension, amount) in amounts {
        requested[dimension as usize] = requested[dimension as usize]
            .checked_add(amount)
            .ok_or(AccountingError::Exhausted)?;
    }
    Ok(requested)
}

#[cfg(test)]
mod tests;
