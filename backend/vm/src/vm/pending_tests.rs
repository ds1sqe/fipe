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

/// The last step puts the arguments into the closure, and stops with an
/// error when another frame holds that closure too.
#[test]
fn a_copy_of_a_partial_application_has_a_closure_of_its_own() {
    let closure = Rc::new(crate::value::Closure {
        body: 0,
        captures: Vec::new(),
        meanings: Vec::new(),
        filled: alloc::vec![Value::Int(7)],
        guards: Vec::new(),
    });
    let original = Arguments::partial(closure, GuardJobs::default()).unwrap();
    let copy = original.clone();
    for mut arguments in [original, copy] {
        assert_eq!(arguments.values, [Value::Int(7)]);
        let Some(ArgumentsFinish::Partial(closure)) = &mut arguments.finish
        else {
            panic!("a copy ends as the original does")
        };
        assert!(Rc::get_mut(closure).is_some());
    }
}
