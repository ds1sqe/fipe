extern crate std;
use super::*;

#[test]
fn nested_once_final_owners_drop_without_recursive_native_destruction() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            let leaf = Rc::new(alloc::vec![Value::Int(7)]);
            let weak = Rc::downgrade(&leaf);
            let mut value = Value::Seq(leaf);
            for _ in 0..20_000 {
                value = Value::Tuple(Rc::new(alloc::vec![value]));
            }
            // Mechanical drop stress only; no synthetic state is admitted or run.
            let mut pending = Pending::Once(Some(Invoke::Value(value)));
            for _ in 0..20_000 {
                pending = Pending::Once(Some(Invoke::Native(
                    alloc::boxed::Box::new(pending),
                )));
            }
            drop(pending);
            assert!(weak.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
