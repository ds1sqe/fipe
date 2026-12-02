extern crate std;
use super::*;
#[test]
fn original_closure_last_rc_drop_protects_captured_and_filled_aliases() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            for guarded_first in [true, false] {
                let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                let weak_leaf = Rc::downgrade(&leaf);
                let mut value = Value::Seq(leaf);
                let mut ty = Type::Unit;
                for _ in 0..20_000 {
                    value = Value::Tuple(Rc::new(alloc::vec![value]));
                    ty = Type::Not(alloc::boxed::Box::new(ty));
                }
                let closure = Rc::new(super::super::Closure {
                    body: 0,
                    captures: alloc::vec![value.clone()],
                    filled: alloc::vec![value],
                    meanings: alloc::vec![ty],
                    guards: Vec::new(),
                });
                let weak_closure = Rc::downgrade(&closure);
                let alias = Value::Function(Rc::clone(&closure));
                if guarded_first {
                    drop(Values(alloc::vec![alias]));
                    assert_eq!(closure.captures.len(), 1);
                    assert_eq!(closure.filled.len(), 1);
                    assert!(weak_leaf.upgrade().is_some());
                    drop(closure); // The original ordinary final Rc owner.
                } else {
                    drop(closure);
                    assert!(
                        weak_closure.upgrade().is_some()
                            && weak_leaf.upgrade().is_some()
                    );
                    drop(Values(alloc::vec![alias]));
                }
                assert!(
                    weak_closure.upgrade().is_none()
                        && weak_leaf.upgrade().is_none()
                );
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deep_container_owners_preserve_both_shared_alias_orders() {
    std::thread::Builder::new().stack_size(64 * 1024).spawn(|| {
            for alias_first in [false, true] {
                let leaf = Rc::new(alloc::vec![Value::Unit]);
                let weak = Rc::downgrade(&leaf);
                let alias = Value::Seq(leaf);
                let mut value = alias.clone();
                let meaning = Rc::new(crate::hir::owned::Meaning::new(Type::Unit));
                for n in 0..20_000 {
                    value = match n % 5 {
                        0 => Value::Tuple(Rc::new(alloc::vec![value])),
                        1 => Value::Seq(Rc::new(alloc::vec![value])),
                        2 => Value::Record(Rc::new(super::super::Record { meaning: 0, constructor: 0, fields: alloc::vec![value] })),
                        3 => Value::Function(Rc::new(super::super::Closure { body: 0, captures: alloc::vec![value.clone()], filled: alloc::vec![value], meanings: Vec::new(), guards: Vec::new() })),
                        // Cleanup stress only: this value is never admitted or executed.
                        _ => Value::Packed(Rc::new(super::super::Packed { source: Rc::clone(&meaning), target: Rc::clone(&meaning), value, association: None })),
                    };
                }
                if alias_first {
                    drop(Values(alloc::vec![alias]));
                    assert!(weak.upgrade().is_some());
                    drop(Values(alloc::vec![value]));
                } else {
                    drop(Values(alloc::vec![value]));
                    assert!(matches!(&alias, Value::Seq(parts) if parts.len() == 1 && parts[0] == Value::Unit));
                    drop(Values(alloc::vec![alias]));
                }
                assert!(weak.upgrade().is_none());
            }
        }).unwrap().join().unwrap();
}
