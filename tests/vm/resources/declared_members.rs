//! Host results and budgets for declared resource members.
use super::*;

#[test]
fn resource_declared_eq_and_nested_show_use_host_once_with_frozen_scalar_results(
) {
    let declarations="pub type resource Rd<T>\npub first: Rd<()>\npub second: Rd<()>\npub after: String -> String\nimpl Rd<a>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Rd<a>: Show { show: (self: Self) -> String }";
    let equality = program(
        declarations,
        "use csv\nx: Eq=csv.first\ny: Eq=csv.second\nx==y",
    );
    let mut machine = Machine::new(None);
    assert!(matches!(machine.run(&equality), Outcome::Request(_)));
    let ty = machine.pending_resource_type().unwrap();
    let domain = ResourceDomain::new();
    let left = domain.issue(&ty, Rc::from(&b"left"[..]));
    let right = domain.issue(&ty, Rc::from(&b"right"[..]));
    assert!(matches!(
        machine.reply(&equality, Reply::Value(Ok(left.clone()))),
        Outcome::Request(_)
    ));
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&equality, Reply::Value(Ok(right.clone())))
    else {
        panic!("declared equality")
    };
    assert_eq!(
        equality.tables.borrow().declarations[declaration].label,
        "eq"
    );
    assert_eq!(arguments, [right, left]);
    let truth = fipe::value::Prelude::new(&equality.tables.borrow()).bool(true);
    assert!(
        matches!(machine.reply(&equality,Reply::Value(Ok(truth.clone()))),Outcome::Done(Ok(value)) if value==truth)
    );
    for wrong in [false, true] {
        let shown = program(
            declarations,
            "use csv\nx=csv.first\ns=show [x]\ncsv.after s",
        );
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&shown), Outcome::Request(_)));
        let alias = domain.issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"shown"[..]),
        );
        let Outcome::Request(fipe::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.reply(&shown, Reply::Value(Ok(alias.clone())))
        else {
            panic!("declared show")
        };
        assert_eq!(
            shown.tables.borrow().declarations[declaration].label,
            "show"
        );
        assert_eq!(arguments.as_slice(), std::slice::from_ref(&alias));
        let outcome = machine.reply(
            &shown,
            Reply::Value(Ok(if wrong {
                alias
            } else {
                Value::text("visible")
            })),
        );
        if wrong {
            assert!(matches!(
                outcome,
                Outcome::Done(Err(fipe::vm::Fault {
                    reason: fipe::value::Reason::Host(_),
                    ..
                }))
            ));
        } else {
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("after show")
            };
            assert_eq!(
                shown.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments, [Value::text("[visible]")]);
            assert!(
                matches!(machine.reply(&shown,Reply::Value(Ok(Value::text("done")))),Outcome::Done(Ok(value)) if value==Value::text("done"))
            );
        }
    }
}
fn assert_generic_factory_result(
    program: &fipe::mir::Program,
    result: &Result<Value, fipe::vm::Fault>,
    aliases: &[(ResourceType, Value)],
    counts: (usize, usize, usize),
    wrong_read: bool,
) {
    let (defaults, zeros, reads) = counts;
    assert_eq!((defaults, zeros), (2, 2));
    assert_eq!(reads, if wrong_read { 1 } else { 2 });
    if wrong_read {
        assert!(matches!(
            result,
            Err(fipe::vm::Fault {
                reason: fipe::value::Reason::Host(_),
                ..
            })
        ));
    } else {
        let expected = Value::Tuple(Rc::new(vec![
            aliases[0].1.clone(),
            aliases[1].1.clone(),
            aliases[0].1.clone(),
            aliases[1].1.clone(),
            fipe::value::Prelude::new(&program.tables.borrow())
                .ok(aliases[0].1.clone()),
            fipe::value::Prelude::new(&program.tables.borrow())
                .ok(aliases[1].1.clone()),
        ]));
        assert_eq!(result, &Ok(expected));
    }
}
fn issue_generic_factory_alias(
    machine: &Machine,
    domain: &ResourceDomain,
    aliases: &mut Vec<(ResourceType, Value)>,
) -> Value {
    let index = aliases.len();
    let ty = machine.pending_resource_type().unwrap();
    let alias = domain.issue(
        &ty,
        Rc::from(if index == 0 {
            &b"first"[..]
        } else {
            &b"second"[..]
        }),
    );
    aliases.push((ty, alias.clone()));
    alias
}
fn generic_read_reply(
    program: &fipe::mir::Program,
    machine: &Machine,
    arguments: &[Value],
    aliases: &[(ResourceType, Value)],
    reads: &mut usize,
    read_case: &str,
) -> Value {
    assert_eq!(
        arguments,
        [Value::text(if *reads == 0 { "first" } else { "second" })]
    );
    assert_eq!(
        machine.pending_resource_type(),
        Err(ResourceError::NotResourceResult)
    );
    let alias = aliases[if read_case == "wrong-leaf" {
        1 - *reads
    } else {
        *reads
    }]
    .1
    .clone();
    *reads += 1;
    if read_case == "bare" {
        alias
    } else {
        fipe::value::Prelude::new(&program.tables.borrow()).ok(alias)
    }
}
#[test]
#[expect(
    clippy::excessive_nesting,
    reason = "nesting ratchet: restructure when this function is next changed"
)]
fn resource_declared_generic_leaf_defaults_zero_and_whole_read_results_ignore_first_use(
) {
    let declarations="pub type resource Rd<T>\npub integer: Rd<Integer>\npub text: Rd<String>\nimpl Rd<a>: Default { default: Self }\nimpl Rd<a>: Zero { zero: Self }\nimpl Rd<a>: Add { add: Self -> (self: Self) -> Self }\nimpl Rd<a>: Read { read: String -> Result<Self, ParseError> }";
    for reverse in [false, true] {
        for read_case in ["healthy", "bare", "wrong-leaf"] {
            let wrong_read = read_case != "healthy";
            let order = if reverse {
                ["String", "Integer"]
            } else {
                ["Integer", "String"]
            };
            let factory =
                |kind| if kind == "Integer" { "integer" } else { "text" };
            let source=format!("use csv\ntype Wrap<T> {{ value: csv.Rd<T> }}\na=csv.{}\nb=csv.{}\nd0:Wrap<{}> = Wrap\nd1:Wrap<{}> = Wrap\nz0:csv.Rd<{}> = [] | sum\nz1:csv.Rd<{}> = [] | sum\nr0:Result<csv.Rd<{}>,ParseError> = read \"first\"\nr1:Result<csv.Rd<{}>,ParseError> = read \"second\"\n(d0.value,d1.value,z0,z1,r0,r1)",factory(order[0]),factory(order[1]),order[0],order[1],order[0],order[1],order[0],order[1]);
            let program = program(declarations, &source);
            let domain = ResourceDomain::new();
            let mut aliases: Vec<(ResourceType, Value)> = Vec::new();
            let mut machine = Machine::new(None);
            let mut outcome = machine.run(&program);
            let (mut defaults, mut zeros, mut reads) = (0, 0, 0);
            loop {
                match outcome {
                    Outcome::Request(fipe::embed::Request::Call {
                        declaration,
                        arguments,
                        ..
                    }) => {
                        let label = program.tables.borrow().declarations
                            [declaration]
                            .label
                            .clone();
                        let value = match label.as_str() {
                            "integer" | "text" => {
                                assert!(arguments.is_empty());
                                let index = aliases.len();
                                assert_eq!(label, factory(order[index]));
                                issue_generic_factory_alias(
                                    &machine,
                                    &domain,
                                    &mut aliases,
                                )
                            }
                            "default" | "zero" => {
                                assert!(arguments.is_empty());
                                let count = if label == "default" {
                                    &mut defaults
                                } else {
                                    &mut zeros
                                };
                                assert_eq!(
                                    machine.pending_resource_type().unwrap(),
                                    aliases[*count].0
                                );
                                let alias = aliases[*count].1.clone();
                                *count += 1;
                                alias
                            }
                            "read" => generic_read_reply(
                                &program, &machine, &arguments, &aliases,
                                &mut reads, read_case,
                            ),
                            _ => panic!("unexpected callback {label}"),
                        };
                        outcome =
                            machine.reply(&program, Reply::Value(Ok(value)));
                    }
                    Outcome::Done(result) => {
                        assert_generic_factory_result(
                            &program,
                            &result,
                            &aliases,
                            (defaults, zeros, reads),
                            wrong_read,
                        );
                        break;
                    }
                    Outcome::Request(_) => panic!("no source I/O during VM"),
                }
            }
        }
    }
}

#[test]
fn resource_declared_comparison_walks_keep_fixed_results_in_count_and_sort() {
    let declarations="pub type resource Table\npub rows: Vec<Table>\nimpl Table: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Table: Ord { cmp: Self -> (self: Self) -> Ordering }";
    for operation in ["count", "sort"] {
        let program =
            program(declarations, &format!("use csv\ncsv.rows | {operation}"));
        let ty =
            ResourceType::registered(&program.tables.borrow(), "csv", "Table")
                .unwrap();
        let domain = ResourceDomain::new();
        let a = domain.issue(&ty, Rc::from(&b"a"[..]));
        let b = if operation == "count" {
            a.clone()
        } else {
            domain.issue(&ty, Rc::from(&b"b"[..]))
        };
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let Outcome::Request(fipe::embed::Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.reply(
            &program,
            Reply::Value(Ok(Value::seq(vec![a.clone(), b.clone()]))),
        )
        else {
            panic!("nested comparison callback")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            if operation == "count" { "eq" } else { "cmp" }
        );
        assert_eq!(
            arguments,
            [a.clone(), b.clone()],
            "nested comparison preserves other/self operand order"
        );
        let prelude = fipe::value::Prelude::new(&program.tables.borrow());
        let reply = if operation == "count" {
            prelude.bool(true)
        } else {
            prelude.ordering(std::cmp::Ordering::Equal)
        };
        let Outcome::Done(Ok(Value::Seq(values))) =
            machine.reply(&program, Reply::Value(Ok(reply)))
        else {
            panic!("fixed result must fit, not enclosing sequence")
        };
        if operation == "sort" {
            assert_eq!(values.as_slice(), [a, b]);
        } else {
            assert_eq!(values.len(), 1);
            let Value::Record(record) = &values[0] else {
                panic!("count record")
            };
            assert!(record.fields.contains(&a));
            assert!(record.fields.contains(&Value::Int(2)));
        }
    }
}
#[test]
fn resource_declared_show_budget_prevents_callback_with_a_finite_positive_control(
) {
    let program=program("pub type resource Table\npub first: Table\nimpl Table: Show { show: (self: Self) -> String }","use csv\nx=csv.first\nshow [x]");
    let domain = ResourceDomain::new();
    let mut alias = None;
    let mut before = 0;
    // Warm sparse identity first, then measure the identical stable-cache path.
    for _ in 0..2 {
        let mut machine = Machine::new(None);
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let value = domain.issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"entry"[..]),
        );
        alias = Some(value.clone());
        let Outcome::Request(fipe::embed::Request::Call {
            declaration, ..
        }) = machine.reply(&program, Reply::Value(Ok(value)))
        else {
            panic!("show calibration")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "show"
        );
        before = machine.charged();
        assert!(machine.abandon());
    }
    let alias = alias.unwrap();
    assert!(before > 0);
    for allowed in [true, false] {
        let allowance = if allowed { before } else { before - 1 };
        let mut machine = Machine::new(Some(allowance));
        assert!(matches!(machine.run(&program), Outcome::Request(_)));
        let outcome = machine.reply(&program, Reply::Value(Ok(alias.clone())));
        if allowed {
            let Outcome::Request(fipe::embed::Request::Call {
                declaration,
                ..
            }) = outcome
            else {
                panic!("finite positive reaches show")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "show"
            );
            assert!(machine.abandon());
        } else {
            assert!(matches!(
                outcome,
                Outcome::Done(Err(fipe::vm::Fault {
                    reason: fipe::value::Reason::Budget,
                    ..
                }))
            ));
            assert_eq!(machine.charged(), allowance);
        }
    }
}
