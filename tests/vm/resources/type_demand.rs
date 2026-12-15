//! When empty, generic or recursive types require concrete arguments.
use super::*;

#[test]
fn resource_zero_length_values_skip_demand_but_identity_does_not() {
    let allowed = program(
        "pub type resource Rd<T>\npub empty: [Rd<a>; 0]",
        "use csv\ncsv.empty",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&allowed), Outcome::Request(_)));
    assert!(matches!(
        machine.reply(&allowed, Reply::Value(Ok(Value::seq(vec![])))),
        Outcome::Done(Ok(_))
    ));
    let identity = program(
        "pub type resource Rd<T>\npub impossible: Rd<[a; 0]>",
        "use csv\ncsv.impossible",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&identity), Outcome::Done(Err(_))));
}
#[test]
fn resource_unrelated_metadata_and_opaque_phantoms_do_not_force_concreteness() {
    let declarations="pub type resource Rd<T>\npub type Opaque<T>\npub unit: Rd<()>\npub pair: Rd<()> * a\npub phantom: Opaque<Rd<a>>";
    let program = program(
        declarations,
        "use csv\nx=csv.unit\ny=csv.pair\n(y,csv.phantom)",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&program), Outcome::Request(_)));
    let alias = ResourceDomain::new().issue(
        &machine.pending_resource_type().unwrap(),
        Rc::from(&b"entry"[..]),
    );
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        machine.reply(&program, Reply::Value(Ok(alias.clone())))
    else {
        panic!("pair request")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "pair"
    );
    let paired = machine.reply(
        &program,
        Reply::Value(Ok(Value::Tuple(Rc::new(vec![alias, Value::Int(4)])))),
    );
    let Outcome::Request(fipe::embed::Request::Call { declaration, .. }) =
        paired
    else {
        panic!("phantom request: {paired:?}")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "phantom"
    );
    let Outcome::Done(Ok(Value::Tuple(values))) =
        machine.reply(&program, Reply::Value(Ok(Value::Int(8))))
    else {
        panic!("pair and opaque phantom result")
    };
    assert!(matches!(&values[0],Value::Tuple(pair) if pair[1]==Value::Int(4)));
    assert_eq!(values[1], Value::Int(8));
}
#[test]
fn resource_recursive_templates_stabilize_without_instantiation() {
    for (next, allowed) in [("Vec<T>", true), ("Rd<T>", false)] {
        let declarations=format!("pub type resource Rd<T>\npub type N<T> {{ Leaf(value:T), Next(value:N<{next}>) }}\npub get: N<a>");
        let program = program(&declarations, "use csv\ncsv.get");
        let mut machine = Machine::new(Some(100_000));
        let outcome = machine.run(&program);
        assert_eq!(
            matches!(outcome, Outcome::Request(_)),
            allowed,
            "{outcome:?}"
        );
        if !allowed {
            assert!(
                matches!(outcome,Outcome::Done(Err(fipe::vm::Fault{reason:fipe::value::Reason::Host(ref message),..})) if message=="nonconcrete resource identity")
            );
        }
    }
}
#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn resource_free_generic_empty_sum_keeps_full_zero_arguments() {
    for reverse in [false, true] {
        for wrong_at in [None, Some(0usize), Some(1usize)] {
            let expression = if reverse {
                "(ys | sum, xs | sum)"
            } else {
                "(xs | sum, ys | sum)"
            };
            let source=format!("use csv\ntype W<T>: Zero & Add {{ value: T }}\nimpl W<a>: Zero {{ zero = csv.make () }}\nimpl W<a>: Add {{ add = other self => self }}\nxs: Vec<W<Integer>> = []\nys: Vec<W<String>> = []\n{expression}");
            let program = program("pub make: () -> a", &source);
            assert!(!program.tables.borrow().has_resources);
            let meaning = program
                .tables
                .borrow()
                .meanings
                .iter()
                .position(|m| m.label == "W")
                .unwrap();
            let mut machine = Machine::new(Some(100_000));
            let mut outcome = machine.run(&program);
            let mut calls = 0;
            loop {
                match outcome {
                    Outcome::Request(fipe::embed::Request::Call {
                        declaration,
                        arguments,
                        ..
                    }) => {
                        assert!(
                            calls < 2,
                            "no later callback after a wrong reply"
                        );
                        assert_eq!(
                            program.tables.borrow().declarations[declaration]
                                .label,
                            "make"
                        );
                        assert_eq!(arguments, [Value::Unit]);
                        let integer = (calls == 0) != reverse;
                        let integer = integer != (wrong_at == Some(calls));
                        let field = if integer {
                            Value::Int(0)
                        } else {
                            Value::text("zero")
                        };
                        calls += 1;
                        outcome = machine.reply(
                            &program,
                            Reply::Value(Ok(Value::Record(Rc::new(
                                fipe::value::Record {
                                    meaning,
                                    constructor: 0,
                                    fields: vec![field],
                                },
                            )))),
                        );
                    }
                    Outcome::Done(result) => {
                        if let Some(wrong_at) = wrong_at {
                            assert_eq!(calls, wrong_at + 1);
                            assert!(
                                matches!(
                                    result,
                                    Err(fipe::vm::Fault {
                                        reason: fipe::value::Reason::Host(_),
                                        ..
                                    })
                                ),
                                "{result:?}"
                            );
                        } else {
                            assert_eq!(calls, 2);
                            let Ok(Value::Tuple(values)) = result else {
                                panic!("typed zeros")
                            };
                            for (index, value) in values.iter().enumerate() {
                                let field = if (index == 0) == reverse {
                                    Value::text("zero")
                                } else {
                                    Value::Int(0)
                                };
                                assert!(
                                    matches!(value,Value::Record(record)if record.fields==[field]),
                                    "{value:?}"
                                );
                            }
                        }
                        break;
                    }
                    other @ Outcome::Request(_) => panic!("{other:?}"),
                }
            }
        }
    }
}
