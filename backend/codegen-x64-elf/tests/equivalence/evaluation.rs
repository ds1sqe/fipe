//! Recursion, budget faults, globals, written Items, gates and prelude names.

use super::*;

#[test]
fn local_recursive_closures_observe_as_on_the_vm() {
    for (name, source, expected) in [
        ("local-recur", "use cli\nwalk: Integer -> Integer = n => {\n recur: Integer -> Integer = x => if x == 0 { 0 } else { recur (x - 1) }\n recur n\n}\nwalk cli.seed", 0),
        ("captured-local-recur", "use cli\nmake = seed => {\n recur = n => {\n invoke = () => recur (n - 1)\n if n == 0 { seed } else { invoke () }\n }\n recur\n}\nalias = make cli.seed\n[1, 2] | map alias | sum", 84),
        ("partial-local-recur", "use cli\nmake = seed => {\n recur = n extra => if n == 0 { seed + extra } else { recur (n - 1) extra }\n recur\n}\nf = (make cli.seed) 3\nf 4", 46),
    ] {
        let (observed, _, code) = equal(name, source);
        assert_eq!(observed.result, Ok(Value::Int(expected)), "{name}");
        assert_eq!(observed.trace.len(), 1, "actual runtime cli.seed read");
        assert_eq!(code, 0);
    }
    let source = "use cli\nouter = value => {\n recur = n x => if n == 0 { show x } else { recur (n - 1) x }\n recur 2 value\n}\n(outer cli.seed, outer True)";
    let (observed, _, code) = equal("generic-local-recur", source);
    assert_eq!(
        observed.result,
        Ok(Value::Tuple(std::rc::Rc::new(vec![
            Value::text("42"),
            Value::text("True"),
        ])))
    );
    assert_eq!(observed.trace.len(), 1);
    assert_eq!(code, 0);
}

#[test]
fn a_recursion_without_end_faults_budget_at_the_vm_s_span() {
    let source = "r = n => r (n + 1)\nr 0";
    let (unit, program) = unit(source);
    let executable = common::executable("recursion", &unit, &program);
    for budget in [1000, 100_000] {
        let (vm, vm_units) =
            on_vm(&program, Some(budget), &trace::Sources::of(source));
        let (native, units, code) = native(
            &executable,
            &program,
            Some(budget),
            &trace::Sources::of(source),
        );
        assert_eq!(native, vm, "budget {budget}");
        assert_eq!(units, budget);
        assert_eq!(vm_units, budget);
        let fault = native.result.as_ref().unwrap_err();
        assert_eq!(fault.reason, Reason::Budget);
        assert_eq!(code, 1);
    }
}

#[test]
fn an_unset_global_and_a_written_items_value_fault_as_on_the_vm() {
    let bag = "type Bag<T>: Items<T> { value: T }\n\
               impl Bag<T>: Items<T> { fold = seed f self => f seed self.value }\n";
    let cases = [
        (
            "unset-global",
            String::from(
                "type P {}\ny = P.id 1\nk = \"s\"\nimpl P { id = x => k }\ny",
            ),
            "`k` has no value: the line that stores it did not run to its end",
        ),
        (
            "written-items",
            format!(
                "{bag}walk: Items<Integer> c => c -> Maybe<Integer> = \
                 xs => xs | first\nwalk (Bag 2)"
            ),
            value::text::WRITTEN_ITEMS,
        ),
        (
            "written-items-fold",
            format!(
                "{bag}walk: Items<Integer> c => c -> Integer = \
                 xs => xs | fold 0 (n x => n + x)\nwalk (Bag 2)"
            ),
            value::text::WRITTEN_ITEMS,
        ),
        (
            "written-items-join",
            format!(
                "{bag}walk: Items<String> c => c -> String = \
                 xs => xs | join \",\"\nwalk (Bag \"a\")"
            ),
            value::text::WRITTEN_ITEMS,
        ),
    ];
    for (name, source, message) in cases {
        let (observed, _, code) = equal(name, &source);
        assert_eq!(code, 1, "{name}");
        let fault = observed.result.unwrap_err();
        assert_eq!(fault.reason, Reason::Message(message.into()), "{name}");
    }
}

#[test]
fn a_gate_lowers_and_branches_as_on_the_vm() {
    // Once a typed error, a `Test` terminator now lowers: every form of
    // the MIR does.
    let gate = "type Even: Integer where self % 2 == 0\n\
                m: Integer -> Integer = { Even n => n, _ => 0 }\n\
                (m 4, m 3)";
    let (observed, _, code) = equal("gate", gate);
    assert_eq!(code, 0);
    let (_, program) = unit(gate);
    let shown = value::structural::show(
        observed.result.as_ref().unwrap(),
        &program.tables.borrow(),
    );
    assert_eq!(shown, "(4, 0)");
}

#[test]
fn file_prelude_keeps_native_operations_and_user_bool_distinct() {
    for (name, tuple) in [
        ("prelude-native-first", "(1 == 1, p.True)"),
        ("prelude-user-first", "(p.True, 1 == 1)"),
    ] {
        let source = format!("use prelude as p\n{tuple}");
        let (unit, program) = Unit::new(
            &source,
            vec![],
            vec![("prelude".into(), "pub type Bool { True, False }".into())],
        )
        .unwrap();
        let (observed, _, code) =
            equal_prepared(name, &source, &unit, &program);
        assert_eq!(code, 0);
        let Value::Tuple(values) = observed.result.unwrap() else {
            panic!("tuple")
        };
        let [Value::Record(first), Value::Record(second)] = values.as_slice()
        else {
            panic!("bools")
        };
        assert_ne!(first.meaning, second.meaning);
    }
}
