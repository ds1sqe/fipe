//! Derived defaults and their declared fields and host calls.

use super::*;

#[test]
fn a_derived_default_keeps_declared_fields_through_a_value() {
    for expression in ["(Leaf {}).n", "(Leaf.default).n", "(item.default).n"] {
        assert_value(&[DERIVED_LEAF, "item = Leaf 13", expression], &int(5));
    }
}

#[test]
fn a_derived_default_keeps_declared_fields_through_a_parameter() {
    assert_value(
        &[
            DERIVED_LEAF,
            "f: Leaf -> Leaf = item => item.default",
            "(f (Leaf 13)).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_through_a_capture() {
    assert_value(
        &[
            DERIVED_LEAF,
            "make: Leaf -> (() -> Leaf) = item => (u => item.default)",
            "f = make (Leaf 13)",
            "(f ()).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_inside_an_outer_record() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaf: Leaf }",
            "item = Outer (Leaf 13)",
            "(item.default).leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_inside_nested_records() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaf: Leaf }",
            "type Deep: Default { outer: Outer }",
            "item = Deep (Outer (Leaf 13))",
            "(item.default).outer.leaf.n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_in_a_collection() {
    assert_value(
        &[
            DERIVED_LEAF,
            "items = [Leaf 13]",
            "items | map (item => (item.default).n)",
        ],
        &ints(&[5]),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_inside_an_array_field() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaves: [Leaf; 1] }",
            "item = Outer [Leaf 13]",
            "[l] = (item.default).leaves",
            "l.n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_reads_an_earlier_field() {
    assert_value(
        &[
            "type Leaf: Default { n: Integer = 5, next: Integer = (n + 2) }",
            "item = Leaf 13 99",
            "(item.default).next",
        ],
        &int(7),
    );
}

#[test]
fn a_derived_default_combines_declared_and_type_defaults() {
    assert_value(
        &[
            "type Leaf: Default { flag: Bool, n: Integer = 5 }",
            "item = Leaf { flag: True, n: 13 }",
            "(item.default).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_can_be_stored_for_a_later_entry() {
    assert_value(
        &[
            DERIVED_LEAF,
            "item = Leaf 13",
            "copy = item.default",
            "copy.n",
        ],
        &int(5),
    );
}

#[test]
fn a_written_default_replaces_a_previously_selected_derived_definition() {
    assert_value(
        &[
            DERIVED_LEAF,
            "item = Leaf 13",
            "warm = item.default",
            "impl Leaf: Default { default = Leaf 73 }",
            "(item.default).n",
        ],
        &int(73),
    );
}

#[test]
fn a_derived_default_keeps_a_declared_tuple_field() {
    assert_value(
        &[
            "type Leaf: Default { pair: (Integer * Bool) = (5, True) }",
            "item = Leaf (13, False)",
            "(n, flag) = (item.default).pair",
            "n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_calls_a_host_from_its_declared_field() {
    assert_value(
        &[
            "use host",
            "type Leaf: Default { n: Integer = (host.good 5) }",
            "item = Leaf 13",
            "(item.default).n",
        ],
        &int(5),
    );
}

#[test]
fn a_derived_default_proves_its_host_call_before_any_effect() {
    use fipe::admit::RunError;
    use std::cell::Cell;

    let entries = [
        "use host",
        "type Leaf: Default { n: Integer = (host.good 5) }",
        "item = Leaf 13",
        "first = item.default",
        "(item.default).n",
    ];
    for session in [false, true] {
        for bound in [false, true] {
            let calls = Rc::new(Cell::new(0));
            let checked_declarations =
                CheckedDeclarations::check(&header(), &[], Limits::default())
                    .unwrap();
            let handlers = if bound {
                let calls = Rc::clone(&calls);
                vec![Offer::new(
                    checked_declarations.declaration(0).unwrap(),
                    Transport::Value,
                    move |(): &mut (), call: HostCall<'_>| {
                        calls.set(calls.get() + 1);
                        Reply::Value(Ok(call.arguments()[0].clone()))
                    },
                )]
            } else {
                Vec::new()
            };
            let offers = Rc::new(
                Offers::new(
                    checked_declarations,
                    handlers,
                    OfferLimits::default(),
                )
                .unwrap(),
            );
            let mut machine = CheckedMachine::new(offers, Some(FUEL));
            let mut producer = CheckedSession::new(
                header(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let script = entries.join("\n");
            let inputs: Vec<&str> = if session {
                entries.to_vec()
            } else {
                vec![&script]
            };
            for (index, input) in inputs.iter().enumerate() {
                let code = if session {
                    let Outcome::Done(report) = producer.line(input) else {
                        panic!("no file")
                    };
                    let report = report.unwrap();
                    assert!(
                        report.diagnostics().is_empty(),
                        "{:?}",
                        report.diagnostics()
                    );
                    report.into_executable().unwrap()
                } else {
                    Executable::check_script(
                        input,
                        "default",
                        Vec::new(),
                        &header(),
                        check::Options::default(),
                        Limits::default(),
                        ProducerLimits::default(),
                    )
                    .unwrap()
                    .into_executable()
                    .unwrap()
                };
                let reaches_default = !session || index >= 3;
                if !bound && reaches_default {
                    assert!(matches!(
                        machine.run(&code, RunLimits::default()),
                        Err(RunError::MissingMember { .. })
                    ));
                    assert_eq!(calls.get(), 0);
                    assert!(machine
                        .dispatch(&mut (), RunLimits::default())
                        .is_err());
                    break;
                }
                let end = checked(&mut machine, &code);
                assert!(matches!(end, End::Value(_)), "{end:?}");
            }
            assert_eq!(calls.get(), if bound { 2 } else { 0 });
        }
    }
}

#[test]
fn a_written_default_replaces_the_inner_member_of_an_earlier_derived_default() {
    assert_value(
        &[
            DERIVED_LEAF,
            "type Outer: Default { leaf: Leaf, flag: Bool = True }",
            "item = Outer (Leaf 13)",
            "warm = item.default",
            "impl Leaf: Default { default = Leaf 73 }",
            "(item.default).leaf.n",
        ],
        &int(73),
    );
}

#[test]
fn a_derived_default_keeps_declared_fields_in_a_member_chain() {
    assert_value(&[DERIVED_LEAF, "Leaf.default.n"], &int(5));
}

#[test]
fn a_derived_default_keeps_an_unclaimed_records_declared_fields() {
    assert_value(
        &[
            "type Leaf { n: Integer = 5 }",
            "type Outer: Default { leaf: Leaf }",
            "item = Outer (Leaf 13)",
            "(item.default).leaf.n",
        ],
        &int(5),
    );
}
