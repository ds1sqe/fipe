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
        for book in std::iter::once(&self.global).chain(self.local.iter()) {
            let mut ledger = book.0.lock().unwrap();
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
mod tests {
    use super::*;
    use std::{
        env,
        process::{Child, Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    fn bounded(name: &str, test: impl FnOnce()) {
        struct Probe(Child);
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        if env::var("FIPE_IO_LOCK_PROBE").as_deref() == Ok(name) {
            test();
            return;
        }
        let mut probe = Probe(
            Command::new(env::current_exe().unwrap())
                .args(["--exact", name])
                .env("FIPE_IO_LOCK_PROBE", name)
                .stdout(Stdio::null())
                .stderr(Stdio::inherit())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            if let Some(status) = probe.0.try_wait().unwrap() {
                assert!(status.success(), "lock probe failed: {status}");
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("{name} stalled for fifteen seconds");
    }

    #[derive(Clone, Copy)]
    enum Interleaving {
        ReserveReserve,
        ReserveDrop,
        DropDrop,
    }

    fn opposite_roles(mode: Interleaving) {
        use std::sync::Barrier;
        let a = Ledger::new(Limits::default());
        let b = Ledger::new(Limits::default());
        let barrier = Arc::new(Barrier::new(2));
        thread::scope(|scope| {
            for reverse in [false, true] {
                let (g, l) = if reverse { (&b, &a) } else { (&a, &b) };
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    for _ in 0..100_000 {
                        let reserve = || {
                            Charge::reserve(
                                g,
                                Some(l),
                                &[(Dimension::Tasks, 1)],
                            )
                            .unwrap()
                        };
                        match mode {
                            Interleaving::ReserveReserve => drop(reserve()),
                            Interleaving::ReserveDrop => {
                                let charge = reverse.then(reserve);
                                barrier.wait();
                                if let Some(charge) = charge {
                                    drop(charge);
                                } else {
                                    drop(reserve());
                                }
                                barrier.wait();
                            }
                            Interleaving::DropDrop => {
                                let charge = reserve();
                                barrier.wait();
                                drop(charge);
                                barrier.wait();
                            }
                        }
                    }
                });
            }
        });
        assert_eq!(Ledger::accounting(&a), Accounting::default());
        assert_eq!(Ledger::accounting(&b), Accounting::default());
    }

    #[test]
    fn opposite_role_reservations_complete() {
        bounded(
            "accounting::tests::opposite_role_reservations_complete",
            || {
                opposite_roles(Interleaving::ReserveReserve);
            },
        );
    }

    #[test]
    fn opposite_role_reserve_and_drop_complete() {
        bounded(
            "accounting::tests::opposite_role_reserve_and_drop_complete",
            || {
                opposite_roles(Interleaving::ReserveDrop);
            },
        );
    }

    #[test]
    fn opposite_role_drops_complete() {
        bounded("accounting::tests::opposite_role_drops_complete", || {
            opposite_roles(Interleaving::DropDrop);
        });
    }

    #[test]
    fn aliased_books_are_refused_without_changing_counters() {
        // The old implementation blocks on its second lock; own and reap a probe.
        struct Probe(Child);
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        if env::var_os("FIPE_IO_ALIAS_PROBE").is_some() {
            let global = Ledger::new(Limits::default());
            let alias = global.clone();
            let before = Ledger::accounting(&global);
            for amounts in [&[(Dimension::Tasks, 1)][..], &[][..]] {
                assert_eq!(
                    Charge::reserve(&global, Some(&alias), amounts).err(),
                    Some(AccountingError::Exhausted)
                );
                assert_eq!(Ledger::accounting(&global), before);
            }
            let local = Ledger::new(Limits::default());
            let charge = Charge::reserve(
                &global,
                Some(&local),
                &[(Dimension::Tasks, 1)],
            )
            .unwrap();
            assert_eq!(Ledger::accounting(&global).used(Dimension::Tasks), 1);
            assert_eq!(Ledger::accounting(&local).used(Dimension::Tasks), 1);
            drop(charge);
            assert_eq!(Ledger::accounting(&global), before);
            assert_eq!(Ledger::accounting(&local), before);
            return;
        }

        let mut probe = Probe(
            Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "accounting::tests::aliased_books_are_refused_without_changing_counters",
                ])
                .env("FIPE_IO_ALIAS_PROBE", "1")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = probe.0.try_wait().unwrap() {
                assert!(
                    status.success(),
                    "alias reservation probe failed: {status}"
                );
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("aliased-book reservation stalled for five seconds");
    }
}
