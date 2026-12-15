//! Example and drift fixture observations, charges and stable listings.

use super::*;

#[test]
fn first_observes_and_charges_as_on_the_vm() {
    let (unit, program) = unit(FIRST);
    let executable = common::executable("first", &unit, &program);
    let (vm, vm_units) = on_vm(&program, None, &trace::Sources::of(FIRST));
    let (native, units, code) =
        native(&executable, &program, None, &trace::Sources::of(FIRST));
    assert_eq!(
        traced(&program, &native, &trace::Sources::of(FIRST)),
        traced(&program, &vm, &trace::Sources::of(FIRST))
    );
    assert_eq!(native, vm);
    assert_eq!(units, vm_units);
    // `fact 25` past `I64`, the case, one host call, then the division
    // by zero, a Fault: exit code 1.
    let fault = native.result.as_ref().unwrap_err();
    assert_eq!(fault.reason, Reason::DivideByZero);
    assert_eq!(native.trace.len(), 1);
    assert_eq!(
        String::from_utf8_lossy(&native.success),
        "15511210043330985984000000\n33\n"
    );
    assert_eq!(code, 1);
}

#[test]
fn under_a_budget_both_fault_at_one_span_with_equal_units() {
    let (unit, program) = unit(FIRST);
    let executable = common::executable("first_budget", &unit, &program);
    let (_, whole) = on_vm(&program, None, &trace::Sources::of(FIRST));
    for budget in [0, 1, 50, whole / 2, whole - 1, whole] {
        let (vm, vm_units) =
            on_vm(&program, Some(budget), &trace::Sources::of(FIRST));
        let (native, units, _) = native(
            &executable,
            &program,
            Some(budget),
            &trace::Sources::of(FIRST),
        );
        assert_eq!(native, vm, "budget {budget}");
        assert_eq!(units, vm_units, "budget {budget}");
        if budget == 50 {
            let fault = native.result.as_ref().unwrap_err();
            assert_eq!(fault.reason, Reason::Budget);
            assert_eq!(units, 50);
            assert_eq!(native.trace.len(), 0);
        }
    }
}

#[test]
fn each_drift_fixture_observes_as_on_the_vm() {
    for (name, source) in DRIFT {
        eprintln!("DRIFT BEGIN {name}");
        let (observed, _, code) = equal(name, source);
        assert_eq!(code, i32::from(observed.result.is_err()), "{name}");
        // The guards' fixtures end on the argument a guard refutes, the
        // conversions' on a checked conversion that fails.
        match (*name, observed.result) {
            ("guards" | "returned-guards", Err(fault)) => assert!(
                matches!(&fault.reason, Reason::Failed { value, .. }
                    if value == "300"),
                "{name}: {fault:?}"
            ),
            ("conversions", Err(fault)) => {
                assert_eq!(fault.reason, Reason::Cast);
            }
            // A function shows as on the VM, also in the lines a host
            // call carries.
            ("functions", Ok(value)) => {
                assert_eq!(value, codec::function());
                let success = String::from_utf8_lossy(&observed.success);
                assert!(
                    success.starts_with(
                        "<function>\n(<function>, 1)\nOp \"inc\" <function>\n"
                    ),
                    "{success}"
                );
            }
            (_, result) => assert!(result.is_ok(), "{name}: {result:?}"),
        }
    }
}

#[test]
fn the_listing_of_first_is_stable() {
    let (_, program) = unit(FIRST);
    common::golden("first", &program.with_native_transport(listing).unwrap());
}

#[test]
fn each_example_observes_as_on_the_vm_and_replays_its_trace() {
    for (name, source, fixture) in EXAMPLES {
        let (observed, units, code) = equal(name, source);
        let (_, program) = unit(source);
        assert_eq!(
            traced(&program, &observed, &trace::Sources::of(source)),
            *fixture,
            "{name}"
        );
        // `geometry` alone declares; it charges nothing.
        assert_eq!(units == 0, *name == "geometry", "{name}");
        assert_eq!(code, i32::from(observed.result.is_err()), "{name}");
    }
}
