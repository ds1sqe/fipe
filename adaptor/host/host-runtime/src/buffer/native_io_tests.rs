use super::*;
use crate::buffer::{Accounting, Ledger, Limits};
#[test]
fn poisoned_storage_releases_lease_and_accounting() {
    let book = Ledger::new(Limits::default());
    let buffer = Buffer::new(&book, None, b"abc").unwrap();
    let view = buffer.view(&book, None, 0, 3).unwrap();
    let mut lease = view.lease().unwrap();
    lease.attempted = true;
    assert!(std::panic::catch_unwind(|| {
        let _guard = buffer.storage.bytes.lock().unwrap();
        panic!("poison native buffer");
    })
    .is_err());
    drop(lease);
    {
        let bytes = buffer
            .storage
            .bytes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert!(!bytes.leased);
        assert_eq!(bytes.revision, 1);
    }
    assert_eq!(buffer.snapshot(), Err(Refusal::Setup));
    drop(view);
    drop(buffer);
    assert_eq!(Ledger::accounting(&book), Accounting::default());
}

#[test]
fn revision_overflow_and_failed_admission_leave_original_storage_unleased() {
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
        .map_err(Refusal::from)
        .err(),
        Some(Refusal::Exhausted)
    );
    assert_eq!(Ledger::accounting(&book), before);
}
