use crate::hir::resource_cache::ResourceCache;
use crate::meter::{RunLimits, RunMeter};
use alloc::rc::Rc;

#[test]
fn preserve_original_first_after_freeze_and_retired_generations() {
    let original = ResourceCache::default();
    let first = original
        .preserving_copy(3, &RunMeter::new(RunLimits::default()))
        .unwrap();
    // Original pending projections may first request this stamp after freeze.
    let pending = original.stamp(2);
    assert!(Rc::ptr_eq(&pending, &first.stamp(2)));
    let next = original
        .preserving_copy(4, &RunMeter::new(RunLimits::default()))
        .unwrap();
    assert!(Rc::ptr_eq(&pending, &next.stamp(2)));
    original.truncate(2);
    let replacement = original
        .preserving_copy(3, &RunMeter::new(RunLimits::default()))
        .unwrap();
    assert!(!Rc::ptr_eq(&pending, &replacement.stamp(2)));
    assert!(Rc::ptr_eq(&pending, &first.stamp(2)));
    #[allow(
        clippy::redundant_clone,
        reason = "a cache clone mints fresh stamps; the clone is what this test checks"
    )]
    let fresh = original.clone();
    assert!(!Rc::ptr_eq(&pending, &fresh.stamp(2)));
    drop(fresh);
    let untouched = ResourceCache::default();
    assert!(untouched
        .preserving_copy(
            1,
            &RunMeter::new(RunLimits {
                nodes: 0,
                ..RunLimits::default()
            })
        )
        .is_err());
    assert_eq!(untouched.len(), 0);
}
