extern crate std;
use super::*;
use crate::meter::RunMeter;
use crate::{admission::RunLimits, mir, value::resource::Values};

#[test]
fn zero_array_and_refused_assembly_release_final_deep_elements() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            for refuse in [false, true] {
                let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                let weak = Rc::downgrade(&leaf);
                let mut value = Value::Seq(leaf);
                for _ in 0..20_000 {
                    value = Value::Tuple(Rc::new(alloc::vec![value]));
                }
                let tables = ir::Tables::default();
                let program = mir::Program {
                    host_contracts: None,
                    tables: Rc::new(core::cell::RefCell::new(
                        ir::Tables::default(),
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
                let meter = Rc::new(RunMeter::new(RunLimits {
                    nodes: if refuse { 0 } else { 32 },
                    ..RunLimits::default()
                }));
                let work =
                    super::super::resource::Work::bounded(Rc::clone(&meter));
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
                // Mechanical owner stress only; no synthetic default is admitted or executed.
                let result = assemble(
                    Build {
                        shape: Shape::Array(0),
                        parts: alloc::vec![ir::Type::Unit],
                        built: alloc::vec![value],
                    },
                    &ctx,
                );
                if refuse {
                    assert!(matches!(result, Err(Reason::Budget)));
                    assert_eq!(
                        meter.exhausted(),
                        Some(crate::admission::RunBound::Nodes)
                    );
                } else {
                    let value = result.unwrap();
                    assert!(
                        matches!(&value,Value::Seq(parts) if parts.is_empty())
                    );
                    Values::drain(value);
                }
                assert!(weak.upgrade().is_none());
            }
        })
        .unwrap()
        .join()
        .unwrap();
}
