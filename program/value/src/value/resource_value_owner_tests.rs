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

/// One layer around `value`: a record, a packed value, a function, a list
/// or a tuple.
fn layer(kind: char, value: Value) -> Value {
    let parts = alloc::vec![Value::Int(1), value];
    match kind {
        'r' => Value::Record(Rc::new(super::super::Record {
            meaning: 0,
            constructor: 0,
            fields: parts,
        })),
        'p' => {
            let ty = Rc::new(super::super::Meaning::new(Type::Unit));
            let content = Value::Tuple(Rc::new(parts));
            Value::Packed(Rc::new(super::super::Packed::transfer_roots(
                Rc::clone(&ty),
                ty,
                content,
                None,
            )))
        }
        'f' => Value::Function(Rc::new(super::super::Closure {
            body: 0,
            captures: parts,
            meanings: Vec::new(),
            filled: Vec::new(),
            guards: Vec::new(),
        })),
        'l' => Value::seq(parts),
        _ => Value::Tuple(Rc::new(parts)),
    }
}

/// How many values `value` holds, itself included.
fn size(value: &Value) -> usize {
    let mut seen = 0;
    let walk = bounded_values(value, &mut |_, _| Ok(()), &mut |_| {
        seen += 1;
        Ok::<_, core::convert::Infallible>(())
    });
    walk.map(|()| seen).unwrap()
}

/// A deep value with a record, a packed value or a function at every second
/// layer or more is dropped like any other, with no `Values` around it, and
/// what is still held elsewhere stays whole.
#[test]
fn a_plain_drop_of_a_deep_value_needs_no_deep_stack() {
    let drops = || {
        for kinds in ["r", "p", "f", "rp", "rl", "rt", "rf", "pl", "pf"] {
            let mut value = Value::text("leaf");
            let Value::Text(leaf) = &value else {
                unreachable!()
            };
            let leaf = Rc::downgrade(leaf);
            let mut held = Value::Unit;
            for (n, kind) in kinds.chars().cycle().take(1_000_000).enumerate() {
                if n == 10_000 {
                    held = value.clone();
                }
                value = layer(kind, value);
            }
            let whole = size(&held);
            drop(value);
            assert_eq!(size(&held), whole, "{kinds}");
            assert!(leaf.upgrade().is_some(), "{kinds}");
            drop(held);
            assert!(leaf.upgrade().is_none(), "{kinds}");
        }
    };
    let small = std::thread::Builder::new().stack_size(64 * 1024);
    small.spawn(drops).unwrap().join().unwrap();
}

/// Lists directly in lists and tuples directly in tuples have no `Drop` of
/// their own: `release` lets them go, and only what nothing else holds.
#[test]
fn a_release_of_nested_lists_or_tuples_needs_no_deep_stack() {
    let releases = || {
        for kind in ['l', 't'] {
            let mut value = Value::text("leaf");
            let Value::Text(leaf) = &value else {
                unreachable!()
            };
            let leaf = Rc::downgrade(leaf);
            let mut held = Value::Unit;
            for n in 0..1_000_000 {
                if n == 10_000 {
                    held = value.clone();
                }
                value = layer(kind, value);
            }
            let whole = size(&held);
            value.release();
            assert_eq!(size(&held), whole, "{kind}");
            assert!(leaf.upgrade().is_some(), "{kind}");
            held.release();
            assert!(leaf.upgrade().is_none(), "{kind}");
        }
    };
    let small = std::thread::Builder::new().stack_size(64 * 1024);
    small.spawn(releases).unwrap().join().unwrap();
}
