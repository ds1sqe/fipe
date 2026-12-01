use super::*;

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
