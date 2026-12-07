extern crate std;
use super::*;
use crate::embed::run::Stop;
use crate::value::resource::Values;

#[test]
#[expect(clippy::too_many_lines, reason = "one end-to-end test scenario")]
fn original_machine_release_sites_drain_deep_values_after_exhaustion() {
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(|| {
            for owner in 0..9 {
                let leaf = Rc::new(alloc::vec![Value::Int(7)]);
                let weak = Rc::downgrade(&leaf);
                let mut value = Value::Seq(leaf);
                for _ in 0..20_000 {
                    value = Value::Tuple(Rc::new(alloc::vec![value]));
                }
                let meter = Rc::new(crate::meter::RunMeter::new(
                    crate::meter::RunLimits {
                        work: 0,
                        ..crate::meter::RunLimits::default()
                    },
                ));
                assert!(meter.work(1).is_err());
                let charges = meter.charges();
                let mut machine = Machine::new(None);
                machine.admission_meter = Some(Rc::clone(&meter));
                // Mechanical owner stress only: no synthetic state is admitted or run.
                match owner {
                    0 => {
                        machine.globals.push(Some(value));
                        machine.store_global(0, Value::Unit);
                    }
                    1 => {
                        machine.globals.push(Some(value));
                        machine.truncate_globals(0);
                    }
                    2 => {
                        machine.environment.push(EnvironmentEntry {
                            key: 0,
                            value,
                            origin: None,
                        });
                        machine.clear_environment();
                    }
                    3 => {
                        machine.stops.push_back(Stop::After(0, value));
                        machine.clear_stops();
                    }
                    4 => {
                        machine.stops.push_back(Stop::Request(Request::Call {
                            declaration: 0,
                            arguments: alloc::vec![value.clone()],
                            environment: alloc::vec![(0, value)],
                        }));
                        machine.clear_stops();
                    }
                    5 => {
                        machine.lines.push((0, value));
                        machine.clear_lines();
                    }
                    6 => {
                        machine.input = Some(Input::Owed { value, line: 0 });
                        machine.clear_input();
                    }
                    7 => {
                        machine.globals.push(Some(value.clone()));
                        machine.environment.push(EnvironmentEntry {
                            key: 0,
                            value: value.clone(),
                            origin: None,
                        });
                        machine.stops.push_back(Stop::Done(Ok(value.clone())));
                        machine.lines.push((0, value.clone()));
                        machine.input = Some(Input::Owed { value, line: 0 });
                    }
                    _ => {
                        let program = Rc::new(mir::Program {
                            tables: Rc::new(core::cell::RefCell::new(
                                hir::Tables::default(),
                            )),
                            host_contracts: None,
                            bodies: Vec::new(),
                            receiver_adapters: Vec::new(),
                            receiver_contexts: Vec::new(),
                            constants: alloc::vec![value],
                            definitions: Vec::new(),
                            tests: Vec::new(),
                            inits: Vec::new(),
                            globals: Vec::new(),
                            main: 0,
                            input: None,
                        });
                        let weak_program = Rc::downgrade(&program);
                        machine.program = Some(program);
                        release_program(&mut machine.program);
                        assert!(weak_program.upgrade().is_none());
                    }
                }
                drop(machine);
                assert!(weak.upgrade().is_none());
                assert_eq!(meter.charges(), charges);
                assert_eq!(
                    meter.exhausted(),
                    Some(crate::meter::RunBound::Work)
                );
            }
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn dropping_machine_preserves_deep_external_alias_until_its_owner_releases() {
    std::thread::Builder::new().stack_size(64 * 1024).spawn(|| {
        for machine_first in [false,true] {
            let leaf = Rc::new(alloc::vec![Value::Int(42)]);
            let weak = Rc::downgrade(&leaf);
            let mut value = Value::Seq(leaf);
            for _ in 0..20_000 { value = Value::Tuple(Rc::new(alloc::vec![value])); }
            let mut machine = Machine::new(None);
            machine.globals.push(Some(value.clone()));
            machine.lines.push((0,value.clone()));
            if machine_first {
                drop(machine);
                let mut held = &value;
                for _ in 0..20_000 { let Value::Tuple(parts) = held else { panic!("tuple") }; held=&parts[0]; }
                assert!(matches!(held,Value::Seq(parts) if parts.as_slice()==[Value::Int(42)]));
                Values::drain(value);
            } else {
                Values::drain(value);
                assert!(weak.upgrade().is_some());
                drop(machine);
            }
            assert!(weak.upgrade().is_none());
        }
    }).unwrap().join().unwrap();
}
