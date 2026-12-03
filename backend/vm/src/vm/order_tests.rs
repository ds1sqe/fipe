extern crate std;
use super::*;
use crate::value::resource::Values;

#[test]
fn sort_cross_field_aliases_and_weak_final_owners_drop_iteratively() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            for alias_first in [false, true] {
                let mut value = Value::Int(7);
                for _ in 0..20_000 {
                    value = Value::Tuple(Rc::new(alloc::vec![value]));
                }
                let items = Rc::new(alloc::vec![value]);
                let weak = Rc::downgrade(&items);
                let alias = Value::Seq(Rc::clone(&items));
                let by = Value::Function(Rc::new(crate::value::Closure {
                    body: 0,
                    captures: alloc::vec![Value::Seq(Rc::clone(&items))],
                    filled: Vec::new(),
                    meanings: Vec::new(),
                    guards: Vec::new(),
                }));
                let over = Value::Seq(items);
                // Mechanical ownership stress: this state is never admitted or executed.
                let step = Sort::start(by, false, &over).unwrap();
                drop(Values(alloc::vec![over]));
                if alias_first {
                    drop(Values(alloc::vec![alias]));
                    assert!(weak.upgrade().is_some());
                    drop(step);
                } else {
                    drop(step);
                    let Value::Seq(items) = &alias else {
                        panic!("alias")
                    };
                    let mut value = &items[0];
                    for _ in 0..20_000 {
                        let Value::Tuple(parts) = value else {
                            panic!("retained tuple")
                        };
                        value = &parts[0];
                    }
                    assert!(matches!(value, Value::Int(7)));
                    drop(Values(alloc::vec![alias]));
                }
                assert!(weak.upgrade().is_none());
            }
            // No other strong reference: Weak must not prevent final-owner cleanup.
            let mut value = Value::Int(42);
            for _ in 0..20_000 {
                value = Value::Seq(Rc::new(alloc::vec![value]));
            }
            let items = Rc::new(alloc::vec![value]);
            let weak = Rc::downgrade(&items);
            let over = Value::Seq(items);
            let step = Sort::start(Value::Unit, false, &over).unwrap();
            drop(Values(alloc::vec![over]));
            drop(step);
            assert!(weak.upgrade().is_none());
        })
        .unwrap()
        .join()
        .unwrap();
}
