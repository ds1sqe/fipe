use super::*;
use std::{
    env,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// Fails unless a child test binary ran exactly one test and it passed: a
/// selector that matches nothing runs zero tests and exits 0.
fn assert_ran_one_test(stdout: &[u8]) {
    let stdout = std::string::String::from_utf8_lossy(stdout);
    assert!(
        stdout.lines().any(|line| line == "running 1 test")
            && stdout
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed;")),
        "child did not run exactly one test; its stdout:\n{stdout}"
    );
}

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
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    // Read while polling: a child blocked on a full pipe would stall.
    let mut pipe = probe.0.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut stdout = std::vec::Vec::new();
        std::io::Read::read_to_end(&mut pipe, &mut stdout).unwrap();
        stdout
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        if let Some(status) = probe.0.try_wait().unwrap() {
            assert!(status.success(), "lock probe failed: {status}");
            assert_ran_one_test(&reader.join().unwrap());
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

#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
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
                        Charge::reserve(g, Some(l), &[(Dimension::Tasks, 1)])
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
fn cumulative_retain_is_refused_without_changing_counters() {
    for dimension in DIMENSIONS.into_iter().filter(|&d| cumulative(d)) {
        let global = Ledger::new(Limits::default());
        let local = Ledger::new(Limits::default());
        let mut charge =
            Charge::reserve(&global, Some(&local), &[(dimension, 10)]).unwrap();
        let before = Ledger::accounting(&global);
        assert_eq!(
            charge.retain(dimension, 4),
            Err(AccountingError::Exhausted)
        );
        assert_eq!(Ledger::accounting(&global), before);
        assert_eq!(Ledger::accounting(&local), before);
        charge.commit(dimension, 2);
        drop(charge);
        for book in [&global, &local] {
            let after = Ledger::accounting(book);
            assert_eq!(after.used(dimension), 2);
            assert_eq!(after.committed(dimension), 2);
            assert_eq!(after.reserved(dimension), 0);
        }
    }
}

#[test]
fn cumulative_retain_at_max_is_refused_without_overflow() {
    let book =
        Ledger::new(Limits::default().with(Dimension::InputBytes, u64::MAX));
    let mut charge =
        Charge::reserve(&book, None, &[(Dimension::InputBytes, u64::MAX)])
            .unwrap();
    let before = Ledger::accounting(&book);
    assert_eq!(
        charge.retain(Dimension::InputBytes, 0),
        Err(AccountingError::Exhausted)
    );
    assert_eq!(Ledger::accounting(&book), before);
    assert_eq!(
        Charge::reserve(&book, None, &[(Dimension::InputBytes, 1)]).err(),
        Some(AccountingError::Budget(Dimension::InputBytes))
    );
    assert_eq!(Ledger::accounting(&book), before);
    drop(charge);
    let charge =
        Charge::reserve(&book, None, &[(Dimension::InputBytes, 1)]).unwrap();
    drop(charge);
    assert_eq!(Ledger::accounting(&book), Accounting::default());
}

#[test]
fn dimensions_list_every_index_in_order() {
    for (i, &dimension) in DIMENSIONS.iter().enumerate() {
        assert_eq!(dimension as usize, i);
    }
}

#[test]
fn io_dimensions_admit_exact_and_refuse_one_less_and_overflow() {
    for dimension in [Dimension::NativeWrittenBytes, Dimension::Requests] {
        assert!(cumulative(dimension));
        // Either book alone bounds the reservation.
        for tight_global in [false, true] {
            let books = |ceiling| {
                let tight = Limits::default().with(dimension, ceiling);
                let wide = Limits::default().with(dimension, u64::MAX);
                if tight_global {
                    (Ledger::new(tight), Ledger::new(wide))
                } else {
                    (Ledger::new(wide), Ledger::new(tight))
                }
            };
            let (global, local) = books(4);
            let mut charge =
                Charge::reserve(&global, Some(&local), &[(dimension, 4)])
                    .unwrap();
            charge.commit(dimension, 4);
            for book in [&global, &local] {
                let after = Ledger::accounting(book);
                assert_eq!(after.used(dimension), 4);
                assert_eq!(after.committed(dimension), 4);
                for other in DIMENSIONS.into_iter().filter(|&d| d != dimension)
                {
                    assert_eq!(after.used(other), 0);
                }
            }
            let before =
                (Ledger::accounting(&global), Ledger::accounting(&local));
            assert_eq!(
                Charge::reserve(&global, Some(&local), &[(dimension, 1)]).err(),
                Some(AccountingError::Budget(dimension))
            );
            drop(charge);
            // Committed bytes and attempts stay spent after the charge drops.
            assert_eq!(
                (Ledger::accounting(&global), Ledger::accounting(&local)),
                before
            );

            let (global, local) = books(3);
            assert_eq!(
                Charge::reserve(&global, Some(&local), &[(dimension, 4)]).err(),
                Some(AccountingError::Budget(dimension))
            );
            assert_eq!(Ledger::accounting(&global), Accounting::default());
            assert_eq!(Ledger::accounting(&local), Accounting::default());
        }

        let book = Ledger::new(Limits::default().with(dimension, u64::MAX));
        assert_eq!(
            Charge::reserve(
                &book,
                None,
                &[(dimension, u64::MAX), (dimension, 1)]
            )
            .err(),
            Some(AccountingError::Exhausted)
        );
        assert_eq!(Ledger::accounting(&book), Accounting::default());
        let charge =
            Charge::reserve(&book, None, &[(dimension, u64::MAX)]).unwrap();
        let before = Ledger::accounting(&book);
        assert_eq!(
            Charge::reserve(&book, None, &[(dimension, 1)]).err(),
            Some(AccountingError::Budget(dimension))
        );
        assert_eq!(Ledger::accounting(&book), before);
        drop(charge);
        assert_eq!(Ledger::accounting(&book), Accounting::default());
    }
}

#[test]
fn live_retain_refunds_both_books() {
    for dimension in DIMENSIONS.into_iter().filter(|&d| !cumulative(d)) {
        let global = Ledger::new(Limits::default());
        let local = Ledger::new(Limits::default());
        let mut charge =
            Charge::reserve(&global, Some(&local), &[(dimension, 10)]).unwrap();
        charge.retain(dimension, 4).unwrap();
        for book in [&global, &local] {
            assert_eq!(Ledger::accounting(book).live(dimension), 4);
        }
        drop(charge);
        assert_eq!(Ledger::accounting(&global), Accounting::default());
        assert_eq!(Ledger::accounting(&local), Accounting::default());
    }
}

#[test]
fn poisoned_books_retire_during_unwind() {
    bounded(
        "accounting::tests::poisoned_books_retire_during_unwind",
        || {
            use std::panic::{catch_unwind, AssertUnwindSafe};
            let global = Ledger::new(Limits::default());
            let local = Ledger::new(Limits::default());
            let charge = Charge::reserve(
                &global,
                Some(&local),
                &[(Dimension::Tasks, 1), (Dimension::InputBytes, 2)],
            )
            .unwrap();
            for book in [&global, &local] {
                assert!(catch_unwind(|| {
                    let _guard = book.0.lock().unwrap();
                    panic!("poison book");
                })
                .is_err());
            }
            assert!(catch_unwind(AssertUnwindSafe(|| {
                let _charge = charge;
                panic!("unwind with charge");
            }))
            .is_err());
            for book in [&global, &local] {
                let ledger = book
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                assert_eq!(ledger.used, Accounting::default());
            }
        },
    );
}

#[test]
fn poisoned_transition_does_not_partially_refund() {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    for dimension in [Dimension::Tasks, Dimension::InputBytes] {
        for poison_global in [false, true] {
            let global = Ledger::new(Limits::default());
            let local = Ledger::new(Limits::default());
            let mut charge =
                Charge::reserve(&global, Some(&local), &[(dimension, 10)])
                    .unwrap();
            let poisoned = if poison_global { &global } else { &local };
            assert!(catch_unwind(|| {
                let _guard = poisoned.0.lock().unwrap();
                panic!("poison one book");
            })
            .is_err());
            assert!(catch_unwind(AssertUnwindSafe(|| {
                if cumulative(dimension) {
                    charge.commit(dimension, 2);
                } else {
                    charge.retain(dimension, 4).unwrap();
                }
            }))
            .is_err());
            drop(charge);
            for book in [&global, &local] {
                let ledger = book
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                assert_eq!(ledger.used, Accounting::default());
            }
        }
    }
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
        let charge =
            Charge::reserve(&global, Some(&local), &[(Dimension::Tasks, 1)])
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
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
    // Read while polling: a child blocked on a full pipe would stall.
    let mut pipe = probe.0.stdout.take().unwrap();
    let reader = thread::spawn(move || {
        let mut stdout = std::vec::Vec::new();
        std::io::Read::read_to_end(&mut pipe, &mut stdout).unwrap();
        stdout
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(status) = probe.0.try_wait().unwrap() {
            assert!(
                status.success(),
                "alias reservation probe failed: {status}"
            );
            assert_ran_one_test(&reader.join().unwrap());
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("aliased-book reservation stalled for five seconds");
}
