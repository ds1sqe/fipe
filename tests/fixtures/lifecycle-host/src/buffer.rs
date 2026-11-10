//! Controlled native byte storage and its retained accounting ownership.
use crate::work::Refusal;
use std::rc::Rc;
use std::{
    io::{self, Read},
    sync::{Arc, Mutex, TryLockError},
};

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
}
const N: usize = 12;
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
    pub(crate) fn tighten(&self, other: &Self) -> Self {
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
const fn cumulative(dimension: Dimension) -> bool {
    matches!(
        dimension,
        Dimension::InputBytes
            | Dimension::OutputBytes
            | Dimension::HandoffBytes
            | Dimension::DeliveryBytes
            | Dimension::CopiedBytes
    )
}
pub(crate) struct Ledger {
    pub limits: Limits,
    used: Accounting,
}
pub(crate) type Book = Arc<Mutex<Ledger>>;
impl Ledger {
    pub fn new(limits: Limits) -> Book {
        Arc::new(Mutex::new(Self {
            limits,
            used: Accounting::default(),
        }))
    }
    pub fn accounting(book: &Book) -> Accounting {
        book.lock().unwrap().used.clone()
    }
}
/// Reservation drops only unused cumulative bytes and owned live occupancy.
pub(crate) struct Charge {
    global: Book,
    local: Option<Book>,
    amounts: [u64; N],
}
impl Charge {
    pub fn reserve(
        global: &Book,
        local: Option<&Book>,
        amounts: &[(Dimension, u64)],
    ) -> Result<Self, Refusal> {
        let mut requested = [0u64; N];
        for &(dimension, amount) in amounts {
            requested[dimension as usize] = requested[dimension as usize]
                .checked_add(amount)
                .ok_or(Refusal::Exhausted)?;
        }
        let mut g = global.lock().unwrap();
        let mut l = local.map(|book| book.lock().unwrap());
        for (i, &amount) in requested.iter().enumerate() {
            for ledger in std::iter::once(&*g).chain(l.as_deref()) {
                if ledger.used.amounts[i]
                    .checked_add(amount)
                    .is_none_or(|n| n > ledger.limits.ceilings[i])
                {
                    return Err(Refusal::Budget(DIMENSIONS[i]));
                }
            }
        }
        for (i, &amount) in requested.iter().enumerate() {
            g.used.amounts[i] += amount;
            if cumulative(DIMENSIONS[i]) {
                g.used.reserved[i] += amount;
            }
            if let Some(l) = l.as_mut() {
                l.used.amounts[i] += amount;
                if cumulative(DIMENSIONS[i]) {
                    l.used.reserved[i] += amount;
                }
            }
        }
        Ok(Self {
            global: global.clone(),
            local: local.cloned(),
            amounts: requested,
        })
    }
    pub fn commit(&mut self, dimension: Dimension, actual: u64) {
        assert!(cumulative(dimension));
        let i = dimension as usize;
        let reserved = self.amounts[i];
        assert!(actual <= reserved);
        for book in std::iter::once(&self.global).chain(self.local.iter()) {
            let mut ledger = book.lock().unwrap();
            ledger.used.amounts[i] -= reserved - actual;
            ledger.used.reserved[i] -= reserved;
            ledger.used.committed[i] += actual;
        }
        self.amounts[i] = 0;
    }
    pub fn split(&mut self, dimension: Dimension, amount: u64) -> Self {
        let i = dimension as usize;
        assert!(amount <= self.amounts[i]);
        self.amounts[i] -= amount;
        let mut amounts = [0; N];
        amounts[i] = amount;
        Self {
            global: self.global.clone(),
            local: self.local.clone(),
            amounts,
        }
    }
    pub fn retain(&mut self, dimension: Dimension, actual: u64) {
        let i = dimension as usize;
        assert!(actual <= self.amounts[i]);
        let refund = self.amounts[i] - actual;
        self.global.lock().unwrap().used.amounts[i] -= refund;
        if let Some(local) = &self.local {
            local.lock().unwrap().used.amounts[i] -= refund;
        }
        self.amounts[i] = actual;
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        let mut g = self.global.lock().unwrap();
        for (i, &n) in self.amounts.iter().enumerate() {
            g.used.amounts[i] -= n;
            if cumulative(DIMENSIONS[i]) {
                g.used.reserved[i] -= n;
            }
        }
        if let Some(local) = &self.local {
            let mut l = local.lock().unwrap();
            for (i, &n) in self.amounts.iter().enumerate() {
                l.used.amounts[i] -= n;
                if cumulative(DIMENSIONS[i]) {
                    l.used.reserved[i] -= n;
                }
            }
        }
    }
}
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
];
struct Bytes {
    data: Box<[u8]>,
    revision: u64,
    leased: bool,
}
struct Storage {
    bytes: Mutex<Bytes>,
    charge: Charge,
}
/// Fixed byte allocation. Snapshot/access refuses Busy while an accepted native writer owns it.
#[derive(Clone)]
pub struct Buffer {
    storage: Arc<Storage>,
    pub(crate) domain: Book,
}
impl Buffer {
    pub(crate) fn new(
        global: &Book,
        local: Option<&Book>,
        bytes: &[u8],
    ) -> Result<Self, Refusal> {
        let charge = Charge::reserve(
            global,
            local,
            &[
                (Dimension::Backings, 1),
                (Dimension::BackingBytes, bytes.len() as u64),
            ],
        )?;
        Ok(Self {
            storage: Arc::new(Storage {
                bytes: Mutex::new(Bytes {
                    data: bytes.into(),
                    revision: 0,
                    leased: false,
                }),
                charge,
            }),
            domain: global.clone(),
        })
    }
    pub fn address(&self) -> Result<usize, Refusal> {
        self.access(|b| b.data.as_ptr() as usize)
    }
    pub fn revision(&self) -> Result<u64, Refusal> {
        self.access(|b| b.revision)
    }
    pub fn snapshot(&self) -> Result<Snapshot, Refusal> {
        self.access(|b| {
            let charge = Charge::reserve(
                &self.domain,
                self.storage.charge.local.as_ref(),
                &[
                    (Dimension::CopyBytes, b.data.len() as u64),
                    (Dimension::CopiedBytes, b.data.len() as u64),
                ],
            )?;
            let mut charge = charge;
            charge.commit(Dimension::CopiedBytes, b.data.len() as u64);
            Ok(Snapshot::owned(b.data.to_vec(), Some(charge)))
        })?
    }
    fn access<T>(&self, f: impl FnOnce(&Bytes) -> T) -> Result<T, Refusal> {
        let b = match self.storage.bytes.try_lock() {
            Ok(b) => b,
            Err(TryLockError::WouldBlock) => return Err(Refusal::Busy),
            Err(TryLockError::Poisoned(_)) => return Err(Refusal::Setup),
        };
        if b.leased {
            return Err(Refusal::Busy);
        }
        Ok(f(&b))
    }
    pub(crate) fn view(
        &self,
        global: &Book,
        local: Option<&Book>,
        offset: usize,
        len: usize,
    ) -> Result<View, Refusal> {
        if !Arc::ptr_eq(global, &self.domain) {
            return Err(Refusal::Issuer);
        }
        self.access(|b| {
            if !(1..=3).contains(&len)
                || offset.checked_add(len).is_none_or(|end| end > b.data.len())
            {
                return Err(Refusal::Range);
            }
            let charge =
                Charge::reserve(global, local, &[(Dimension::Views, 1)])?;
            Ok(View {
                buffer: self.clone(),
                offset,
                len,
                revision: b.revision,
                _charge: charge,
            })
        })?
    }
}
struct Payload {
    bytes: Vec<u8>,
    _charge: Option<Charge>,
}
/// Shared controlled copy: every clone retains the payload's charge until its last owner drops.
#[derive(Clone)]
pub struct Snapshot(Rc<Payload>);
impl Snapshot {
    pub(crate) fn owned(bytes: Vec<u8>, charge: Option<Charge>) -> Self {
        Self(Rc::new(Payload {
            bytes,
            _charge: charge,
        }))
    }
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0.bytes
    }
}
impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.bytes.fmt(f)
    }
}
impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}
impl Eq for Snapshot {}
impl std::ops::Deref for Snapshot {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}
pub(crate) struct View {
    pub buffer: Buffer,
    pub offset: usize,
    pub len: usize,
    revision: u64,
    _charge: Charge,
}
impl View {
    pub fn lease(&self) -> Result<Lease, Refusal> {
        let mut b = match self.buffer.storage.bytes.try_lock() {
            Ok(b) => b,
            Err(TryLockError::WouldBlock) => return Err(Refusal::Busy),
            Err(TryLockError::Poisoned(_)) => return Err(Refusal::Setup),
        };
        if b.leased {
            return Err(Refusal::Busy);
        }
        if b.revision != self.revision {
            return Err(Refusal::Stale);
        }
        let revision = b.revision.checked_add(1).ok_or(Refusal::Exhausted)?;
        b.leased = true;
        Ok(Lease {
            buffer: self.buffer.clone(),
            offset: self.offset,
            len: self.len,
            revision,
            attempted: false,
        })
    }
}
pub(crate) struct Lease {
    buffer: Buffer,
    offset: usize,
    len: usize,
    revision: u64,
    attempted: bool,
}
impl Lease {
    pub fn read(&mut self, reader: &mut impl Read) -> io::Result<Vec<u8>> {
        let mut b = self.buffer.storage.bytes.lock().unwrap();
        self.attempted = true;
        reader
            .read(&mut b.data[self.offset..self.offset + self.len])
            .map(|n| b.data[self.offset..self.offset + n].to_vec())
    }
}
impl Drop for Lease {
    fn drop(&mut self) {
        let mut b = self.buffer.storage.bytes.lock().unwrap();
        if self.attempted {
            b.revision = self.revision;
        }
        b.leased = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn revision_overflow_and_failed_admission_leave_original_storage_unleased()
    {
        let book = Ledger::new(Limits::default());
        let buffer = Buffer::new(&book, None, b"abc").unwrap();
        buffer.storage.bytes.lock().unwrap().revision = u64::MAX;
        let view = buffer.view(&book, None, 0, 3).unwrap();
        assert_eq!(view.lease().err(), Some(Refusal::Exhausted));
        assert_eq!(buffer.revision(), Ok(u64::MAX));
        assert_eq!(&*buffer.snapshot().unwrap(), b"abc");
        let before = Ledger::accounting(&book);
        assert_eq!(
            Charge::reserve(
                &book,
                None,
                &[
                    (Dimension::InputBytes, u64::MAX),
                    (Dimension::InputBytes, 1)
                ]
            )
            .err(),
            Some(Refusal::Exhausted)
        );
        assert_eq!(Ledger::accounting(&book), before);
    }
}
