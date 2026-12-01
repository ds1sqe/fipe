use super::*;
use crate::admission::{TransferError, TransferLimits};
use crate::meter::transfer::TransferMeter;

#[test]
fn reconstruction_refuses_one_stamp_for_two_meanings() {
    crate::admission::transfer::source::test_fresh_stamps(2, |fresh| {
        let rebuild = |entries: &[(usize, usize)]| {
            let mut meter =
                TransferMeter::new(TransferLimits::default()).unwrap();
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
