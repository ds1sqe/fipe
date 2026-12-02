use crate::value::typework;
extern crate std;
use super::*;
use alloc::rc::Rc;

#[test]
fn popped_values_stay_owned_through_checked_projection_refusal() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            for kind in 0..3 {
                let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                let weak = Rc::downgrade(&leaf);
                let mut value = Value::Seq(leaf);
                for _ in 0..20_000 {
                    value = Value::Tuple(Rc::new(alloc::vec![value]));
                }
                let tables = hir::Tables::default();
                let program = crate::mir::Program {
                    host_contracts: None,
                    tables: Rc::new(core::cell::RefCell::new(
                        hir::Tables::default(),
                    )),
                    bodies: Vec::new(),
                    receiver_adapters: Vec::new(),
                    receiver_contexts: Vec::new(),
                    constants: Vec::new(),
                    definitions: Vec::new(),
                    tests: Vec::new(),
                    inits: Vec::new(),
                    globals: Vec::new(),
                    main: 0,
                    input: None,
                };
                let meter = Rc::new(crate::meter::RunMeter::new(
                    crate::admission::RunLimits {
                        nodes: 128,
                        edges: 128,
                        work: 128,
                        ..crate::admission::RunLimits::default()
                    },
                ));
                let work = typework::Work::bounded(meter);
                let prelude = crate::value::Prelude::new(&tables);
                let natives = super::super::natives::Natives::default();
                let ctx = Ctx {
                    program: &program,
                    tables: &tables,
                    prelude: &prelude,
                    natives: &natives,
                    globals: &[],
                    result: None,
                    shape: None,
                    checked: false,
                    work: &work,
                };
                // Mechanical refusal cleanup only: these lack creator type metadata
                // and are never admitted or passed to the execution machine.
                let mut walk = match kind {
                    0 => Walk::eq(value.clone(), value),
                    1 => Walk::cmp(value.clone(), value),
                    _ => Walk::show(value),
                };
                assert!(matches!(walk.step(&ctx, None), Step::Fault(_)));
                drop(walk);
                assert!(weak.upgrade().is_none());
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
