use super::{Reason, Work};

#[test]
fn resource_work_failure_exhausts_only_the_finite_remainder() {
    let work = Work::new(Some(7));
    assert!(work.pay(3).is_ok());
    assert!(matches!(work.pay(8), Err(Reason::Budget)));
    assert_eq!(work.spent(), 7);
    assert_eq!(work.left.get(), Some(0));
    assert!(matches!(work.pay(1), Err(Reason::Budget)));
    assert_eq!(work.spent(), 7);
    let unlimited = Work::new(None);
    assert!(unlimited.pay(8).is_ok());
    assert_eq!(unlimited.spent(), 8);
}
