use crate::{
    cumulative, requested, Accounting, AccountingError, Dimension, Limits,
    DIMENSIONS, N,
};
use std::sync::{Arc, Mutex};

/// Encapsulated limits and counters shared by a book.
pub struct Ledger {
    limits: Limits,
    used: Accounting,
}
/// Shared accounting owner retained by every accepted charge.
#[derive(Clone)]
pub struct Book(Arc<Mutex<Ledger>>);
impl Book {
    /// Compare accounting owner identity without exposing mutable ledger access.
    #[must_use]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Ledger {
    /// Create a book with immutable limits and empty accounting.
    #[must_use]
    #[allow(clippy::new_ret_no_self)] // Preserve the original shared-ledger constructor.
    pub fn new(limits: Limits) -> Book {
        Book(Arc::new(Mutex::new(Self {
            limits,
            used: Accounting::default(),
        })))
    }
    /// Read the immutable configuration used by the lifecycle driver.
    #[must_use]
    pub fn limits(book: &Book) -> Limits {
        book.0.lock().unwrap().limits.clone()
    }
    /// Observe counters without changing or replenishing them.
    #[must_use]
    pub fn accounting(book: &Book) -> Accounting {
        book.0.lock().unwrap().used.clone()
    }
}
/// Reservation drops only unused cumulative bytes and owned live occupancy.
pub struct Charge {
    global: Book,
    local: Option<Book>,
    amounts: [u64; N],
}
impl Charge {
    /// Borrow the caller book retained by this reservation for a related copy.
    #[must_use]
    pub const fn local(&self) -> Option<&Book> {
        self.local.as_ref()
    }

    pub fn reserve(
        global: &Book,
        local: Option<&Book>,
        amounts: &[(Dimension, u64)],
    ) -> Result<Self, AccountingError> {
        let requested = requested(amounts)?;
        let mut g = global.0.lock().unwrap();
        let mut l = local.map(|book| book.0.lock().unwrap());
        for (i, &amount) in requested.iter().enumerate() {
            for ledger in std::iter::once(&*g).chain(l.as_deref()) {
                if ledger.used.amounts[i]
                    .checked_add(amount)
                    .is_none_or(|n| n > ledger.limits.ceilings[i])
                {
                    return Err(AccountingError::Budget(DIMENSIONS[i]));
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
            let mut ledger = book.0.lock().unwrap();
            ledger.used.amounts[i] -= reserved - actual;
            ledger.used.reserved[i] -= reserved;
            ledger.used.committed[i] += actual;
        }
        self.amounts[i] = 0;
    }
    #[must_use]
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
        self.global.0.lock().unwrap().used.amounts[i] -= refund;
        if let Some(local) = &self.local {
            local.0.lock().unwrap().used.amounts[i] -= refund;
        }
        self.amounts[i] = actual;
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        let mut g = self.global.0.lock().unwrap();
        for (i, &n) in self.amounts.iter().enumerate() {
            g.used.amounts[i] -= n;
            if cumulative(DIMENSIONS[i]) {
                g.used.reserved[i] -= n;
            }
        }
        if let Some(local) = &self.local {
            let mut l = local.0.lock().unwrap();
            for (i, &n) in self.amounts.iter().enumerate() {
                l.used.amounts[i] -= n;
                if cumulative(DIMENSIONS[i]) {
                    l.used.reserved[i] -= n;
                }
            }
        }
    }
}
