use crate::{
    cumulative, requested, Accounting, AccountingError, Dimension, Limits,
    DIMENSIONS, N,
};
use std::sync::{Arc, Mutex, MutexGuard};

/// Encapsulated limits and counters shared by a book.
pub struct Ledger {
    limits: Limits,
    used: Accounting,
}
/// Shared accounting owner retained by every accepted charge.
#[derive(Clone)]
pub struct Book(Arc<Mutex<Ledger>>);
impl Book {
    // Ledger locks always follow ascending Arc identity when held together.
    // No ledger operation acquires a runtime lock or calls consumer code.
    fn lock_pair<'a>(
        &'a self,
        local: Option<&'a Self>,
    ) -> (MutexGuard<'a, Ledger>, Option<MutexGuard<'a, Ledger>>) {
        if let Some(local) = local {
            if Arc::as_ptr(&local.0) < Arc::as_ptr(&self.0) {
                let l = local.0.lock().unwrap();
                let g = self.0.lock().unwrap();
                return (g, Some(l));
            }
        }
        let g = self.0.lock().unwrap();
        let l = local.map(|book| book.0.lock().unwrap());
        (g, l)
    }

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

    /// Reserve atomically against distinct global and caller-local books.
    pub fn reserve(
        global: &Book,
        local: Option<&Book>,
        amounts: &[(Dimension, u64)],
    ) -> Result<Self, AccountingError> {
        if local.is_some_and(|book| global.ptr_eq(book)) {
            return Err(AccountingError::Exhausted);
        }
        let requested = requested(amounts)?;
        let (mut g, mut l) = global.lock_pair(local);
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
        let (mut g, mut l) = self.global.lock_pair(self.local.as_ref());
        for ledger in std::iter::once(&mut *g).chain(l.as_deref_mut()) {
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
    /// Refund unused live occupancy; cumulative dimensions are refused unchanged.
    pub fn retain(
        &mut self,
        dimension: Dimension,
        actual: u64,
    ) -> Result<(), AccountingError> {
        if cumulative(dimension) {
            return Err(AccountingError::Exhausted);
        }
        let i = dimension as usize;
        assert!(actual <= self.amounts[i]);
        let refund = self.amounts[i] - actual;
        let (mut g, mut l) = self.global.lock_pair(self.local.as_ref());
        for ledger in std::iter::once(&mut *g).chain(l.as_deref_mut()) {
            ledger.used.amounts[i] -= refund;
        }
        self.amounts[i] = actual;
        Ok(())
    }
}
impl Drop for Charge {
    fn drop(&mut self) {
        for book in std::iter::once(&self.global).chain(self.local.iter()) {
            // Poison must not cause a second panic during charge retirement.
            let mut ledger = book
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            for (i, &n) in self.amounts.iter().enumerate() {
                ledger.used.amounts[i] -= n;
                if cumulative(DIMENSIONS[i]) {
                    ledger.used.reserved[i] -= n;
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "accounting_tests.rs"]
mod tests;
