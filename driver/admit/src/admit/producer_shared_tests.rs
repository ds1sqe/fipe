//! Producers built around one checked Prelude.
use super::*;
use crate::admit::{Limits, ProducerLimits};
use crate::check;

fn prelude_checks() -> usize {
    PRELUDE_CHECKS.with(core::cell::Cell::get)
}
fn script(owner: &Rc<Producer>, source: &str) -> Executable {
    Executable::script_owned(
        owner,
        source,
        "main",
        Vec::new(),
        (&crate::decl::Declarations::new(), None),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
    .into_executable()
    .unwrap()
}

#[test]
fn producers_around_one_prelude_make_one_prelude_check_and_publish_apart() {
    let before = prelude_checks();
    let prelude = Producer::prelude(
        &crate::decl::Declarations::new(),
        None,
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let (first, second) = (
        Producer::around(prelude.0.clone(), prelude.1.clone()),
        Producer::around(prelude.0, prelude.1),
    );
    assert_eq!(prelude_checks() - before, 1);
    assert!(Rc::ptr_eq(&first.intrinsics, &second.intrinsics));
    let code = script(&first, "1");
    script(&second, "2");
    script(&second, "3");
    // The other producer's three publications leave `first` alone.
    assert_eq!(first.published.borrow().next_revision, 2);
    assert_eq!(second.published.borrow().next_revision, 3);
    assert!(Rc::ptr_eq(
        &code.0.catalog,
        first.published.borrow().latest.as_ref().unwrap()
    ));
}

#[test]
fn a_new_producer_makes_a_prelude_check_each_time() {
    let before = prelude_checks();
    for _ in 0..3 {
        Producer::new(
            &crate::decl::Declarations::new(),
            None,
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
    }
    assert_eq!(prelude_checks() - before, 3);
}
