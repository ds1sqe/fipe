use super::*;
use crate::admission::{transfer::Meter, TransferError, TransferLimits};

#[test]
fn issued_snapshot_keeps_capture_time_membership() {
    let cache = ResourceCache::default();
    let old = cache.stamp(0);
    let retired = cache.stamp(5);
    let issued = cache.issued();
    cache.truncate(3);
    let new = cache.stamp(1);
    let foreign = Rc::new(());
    assert!(issued.contains(&old) && issued.contains(&retired));
    assert!(!issued.contains(&new) && !issued.contains(&foreign));
    assert_eq!(cache.index(&old), Some(0));
    assert_eq!(cache.index(&new), Some(1));
    assert_eq!((cache.index(&retired), cache.index(&foreign)), (None, None));
    assert!(!cache.issued().contains(&retired));
    assert!(Rc::ptr_eq(&old, &cache.stamp(0)));
}

#[test]
fn reconstruction_refuses_one_stamp_for_two_meanings() {
    crate::admission::transfer::source::test_fresh_stamps(2, |fresh| {
        let rebuild = |entries: &[(usize, usize)]| {
            let mut meter = Meter::new(TransferLimits::default()).unwrap();
            ResourceCache::transfer_reconstruct(
                entries,
                fresh,
                usize::MAX,
                &mut meter,
            )
        };
        let cache = rebuild(&[(7, 1), (3, 0)]).unwrap();
        assert_eq!(cache.index(fresh.get(0).unwrap()), Some(3));
        for entries in [[(0, 0), (1, 0)], [(0, 0), (0, 1)]] {
            assert!(matches!(
                rebuild(&entries),
                Err(TransferError::InvalidPacket { .. })
            ));
        }
    });
}
