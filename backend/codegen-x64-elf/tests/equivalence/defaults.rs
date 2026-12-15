//! Retained defaults, replay decisions and written default dependencies.

use super::*;

#[test]
fn retained_default_tests_follow_used_and_nested_replays_only() {
    const HOST: &str = "pub type Leaf { pub n: U64 = 1 }\npub type Outer { pub leaf: Leaf = Leaf }\n";
    for (source, layers) in [
        ("use host\nhost.Leaf\n", 1),
        ("use host\nhost.Outer\n", 2),
        ("use host\n1\n", 0),
    ] {
        let (_, program) =
            Unit::new(source, vec![("host".into(), HOST.into())], vec![])
                .unwrap();
        let mut machine = Machine::new(None);
        let Outcome::Done(Ok(mut value)) = machine.run(&program) else {
            panic!("literal defaults require no host effect")
        };
        assert!(
            machine
                .program()
                .unwrap()
                .tables
                .borrow()
                .entries
                .is_empty(),
            "proved literal defaults have no executable open check"
        );
        for _ in 0..layers {
            let Value::Record(record) = value else {
                panic!("actual declared record layer")
            };
            assert_eq!(record.fields.len(), 1);
            value = record.fields[0].clone();
        }
        assert_eq!(value, Value::Int(1));
        if layers == 0 {
            assert!(
                machine.program().unwrap().tables.borrow().tests.is_empty(),
                "unused defaults introduce no test catalog"
            );
        }
    }
}

fn retained_u64_test(program: &Program) -> usize {
    let tables = program.tables.borrow();
    let tests: Vec<_> = tables
        .tests
        .iter()
        .enumerate()
        .filter_map(|(index, test)| {
            (tables.namespaces[test.namespace] == "prelude"
                && decl::prelude_source().get(test.span.start..test.span.end)
                    == Some("self <= 18446744073709551615"))
            .then_some(index)
        })
        .collect();
    assert_eq!(
        tests.len(),
        1,
        "the unknown default requires the actual U64 test"
    );
    assert!(program.tests[tests[0]].is_some());
    tests[0]
}

fn retained_dynamic_u64_case(
    name: &str,
    source: &str,
    supplied: &Value,
    healthy: bool,
) {
    const HOST: &str = "pub value: () -> Integer\npub after: Integer -> Integer\npub type Leaf { pub n: U64 = (value ()) }\npub type Outer { pub leaf: Leaf = Leaf }\n";
    let (unit, program) =
        Unit::new(source, vec![("host".into(), HOST.into())], vec![]).unwrap();
    let _test = retained_u64_test(&program);
    let reply = |request: &Request| {
        let Request::Call {
            declaration,
            arguments,
            environment,
        } = request
        else {
            panic!("{request:?}")
        };
        let tables = program.tables.borrow();
        let declaration = &tables.declarations[*declaration];
        assert_eq!(tables.namespaces[declaration.namespace], "host");
        assert!(environment.is_empty());
        match declaration.label.as_str() {
            "value" => {
                assert_eq!(arguments, &[Value::Unit]);
                supplied.clone()
            }
            "after" => {
                assert!(healthy);
                assert_eq!(arguments, &[Value::Int(7)]);
                Value::Int(9)
            }
            label => panic!("unexpected {label}"),
        }
    };
    let whole = host_run_vm(&program, None, reply);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| {
            let Request::Call { declaration, .. } = request else {
                panic!("{request:?}")
            };
            program.tables.borrow().declarations[*declaration]
                .label
                .clone()
        })
        .collect();
    if healthy {
        assert_eq!(labels, ["value", "after"]);
        assert_eq!(whole.0.as_ref().unwrap(), &Value::Int(9));
    } else {
        assert_eq!(labels, ["value"], "the own U64 refusal precedes after");
        let fault = whole.0.as_ref().unwrap_err();
        let Reason::Failed { entry, value } = &fault.reason else {
            panic!("{fault:?}")
        };
        assert_eq!(value, "18446744073709551616");
        let mut machine = Machine::new(None);
        let Outcome::Request(request) = machine.run(&program) else {
            panic!("the default must request its value")
        };
        let answer = reply(&request);
        let Outcome::Done(Err(joined_fault)) =
            machine.reply(&program, Reply::Value(Ok(answer)))
        else {
            panic!("the oversized default must refuse immediately")
        };
        assert_eq!(&joined_fault, fault);
        let joined = machine.program().unwrap();
        let joined_test = retained_u64_test(joined);
        let tables = joined.tables.borrow();
        let mut pending = vec![&tables.entries[*entry].predicate];
        let mut own = false;
        while let Some(predicate) = pending.pop() {
            match predicate {
                hir::Predicate::All(parts) | hir::Predicate::Any(parts) => {
                    pending.extend(parts);
                }
                hir::Predicate::Not(inner) => pending.push(inner),
                hir::Predicate::Function { parameter, result } => {
                    pending.push(parameter);
                    pending.push(result);
                }
                hir::Predicate::Test { index, .. } => {
                    own |= *index == joined_test;
                }
                hir::Predicate::Nonzero { .. } => {}
            }
        }
        assert!(
            own,
            "the failed entry contains the actual U64 upper-bound test"
        );
    }
    let executable = common::executable(name, &unit, &program);
    assert_eq!(host_run_native(&executable, None, reply), whole);
    for limit in [whole.3 / 2, whole.3.saturating_sub(1)] {
        let vm = host_run_vm(&program, Some(limit), reply);
        assert!(matches!(&vm.0, Err(fault) if fault.reason == Reason::Budget));
        assert_eq!(host_run_native(&executable, Some(limit), reply), vm);
    }
}

#[test]
fn dynamic_retained_default_tests_cover_used_nested_and_unused_sources() {
    const HOST: &str = "pub value: () -> Integer\npub type Leaf { pub n: U64 = (value ()) }\npub type Outer { pub leaf: Leaf = Leaf }\n";
    let too_big = Value::integer(
        false,
        token::Magnitude::parse("18446744073709551616", 10).unwrap(),
    );
    for (label, source) in [
        ("leaf", "use host\nhost.after ((host.Leaf).n)\n"),
        ("outer", "use host\nhost.after ((host.Outer).leaf.n)\n"),
    ] {
        retained_dynamic_u64_case(
            &format!("dynamic-default-{label}-good"),
            source,
            &Value::Int(7),
            true,
        );
        retained_dynamic_u64_case(
            &format!("dynamic-default-{label}-bad"),
            source,
            &too_big,
            false,
        );
    }
    let (_, program) =
        Unit::new("use host\n1\n", vec![("host".into(), HOST.into())], vec![])
            .unwrap();
    let mut machine = Machine::new(None);
    assert_eq!(
        machine.run(&program),
        Outcome::Done(Ok(Value::Int(1))),
        "unused defaults do not request the host"
    );
    let tables = machine.program().unwrap().tables.borrow();
    assert!(
        !tables
            .tests
            .iter()
            .any(|test| tables.namespaces[test.namespace] == "prelude"
                && decl::prelude_source().get(test.span.start..test.span.end)
                    == Some("self <= 18446744073709551615")),
        "unused defaults do not emit the U64 test catalog"
    );
}

#[test]
fn default_check_reports_preserve_strict_and_compile_decisions() {
    let mut declarations = decl::Declarations::new();
    declarations
        .module("host", "pub value: () -> Integer\n")
        .unwrap();
    let dynamic = "use host\ntype Positive: Integer where self > 0\ntype R { n: Positive = (host.value ()) }\nR\n";
    let checked = |source: &str, options| {
        let module = parse::parse(lex::lex(source)).unwrap();
        check::check(&module, &declarations, &[], options)
    };
    let module = parse::parse(lex::lex(dynamic)).unwrap();
    let resolved = resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed = infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let receiving = dynamic.rfind("\nR\n").unwrap() + 1;
    assert!(typed.checks.iter().any(|check| check.name == "Positive"
        && check.role == limits::CheckRole::CallerReport
        && check.place.start == receiving
        && check.place.end == receiving + 1));
    assert!(
        typed.default_instances.values().any(|instance| instance
            .typed
            .checks
            .iter()
            .any(|check| check.name == "Positive"
                && check.role == limits::CheckRole::Local)),
        "the retained default owns the executable check"
    );
    let strict = |source: &str, errors: &[check::Error]| {
        let receiving = source.rfind("\nR\n").unwrap() + 1;
        assert!(errors.iter().any(|error| matches!(error,
            check::Error::Type(infer::Error { span, reason: infer::Reason::Limit { message } })
                if span.start == receiving && span.end == receiving + 1
                    && message.starts_with("open entry against Positive in strict session:"))),
            "the caller R span owns the Positive strict diagnostic: {errors:?}");
    };
    strict(
        dynamic,
        &checked(
            dynamic,
            check::Options {
                strict: true,
                ..Default::default()
            },
        )
        .unwrap_err(),
    );
    let good = "is_positive: Integer -> Bool = n => n > 0\ntype Positive: Integer where is_positive self\ntype R { n: Positive = 7 }\nR\n";
    let bad = good.replace("= 7", "= 0");
    let unit = checked(good, check::Options::default()).unwrap();
    assert!(
        unit.plan.is_empty(),
        "the actual default entry settles at compile time"
    );
    let bad_errors = checked(&bad, check::Options::default()).unwrap_err();
    assert!(bad_errors.iter().any(|error| matches!(error,
        check::Error::Compile { what: check::Evaluated::Entry { limit, value: Some(value) }, reason: Reason::Failed { .. }, .. }
            if limit == "Positive" && value == "0")),
        "known bad default reports the actual Positive compile refusal: {bad_errors:?}");
    let exhausted = checked(
        good,
        check::Options {
            compile_budget: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(
        exhausted
            .plan
            .iter()
            .any(|entry| entry.reason == hir::Reason::CompileBudget),
        "the actual exhausted default entry stays open"
    );
    strict(
        good,
        &checked(
            good,
            check::Options {
                compile_budget: 1,
                strict: true,
            },
        )
        .unwrap_err(),
    );
}

// An intermediate value default must reach the runtime structural default walker.
const WRITTEN_DEFAULT_HEADER: &str = "pub type Key<T>: Eq & Ord & Show & Len & Add & Zero & Default { pub n: T }\nimpl Key<T>: Eq { eq: Self -> (self: Self) -> Bool }\nimpl Key<T>: Ord { cmp: Self -> (self: Self) -> Ordering }\nimpl Key<T>: Show { show: (self: Self) -> String }\nimpl Key<T>: Len { len: (self: Self) -> Natural }\nimpl Key<T>: Add { add: Self -> (self: Self) -> Self }\nimpl Key<T>: Zero { zero: Self }\nimpl Key<T>: Default { default: Self }\npub keep: Key<Integer> -> ()\npub keep_wrong: Key<String> -> ()\npub after: ()";
const WRITTEN_DEFAULT_SOURCE: &str = "use probe\nx: probe.Key<Integer> = probe.Key 7\nprobe.keep x\nanswer = with lang \"audit\" { x.default.n }\nprobe.after\nanswer";

fn assert_generic_written_default_producer(program: &Program) {
    let mut declarations = decl::Declarations::new();
    declarations
        .module("probe", WRITTEN_DEFAULT_HEADER)
        .unwrap();
    let module = parse::parse(lex::lex(WRITTEN_DEFAULT_SOURCE)).unwrap();
    let resolved = resolve::resolve(&module, &declarations, &[]).unwrap();
    let typed = infer::infer(&module, &resolved, &declarations, &[]).unwrap();
    let start = WRITTEN_DEFAULT_SOURCE.find("x.default.n").unwrap();
    let site = (start, start + "x.default.n".len());
    let accesses = &typed.accesses[&site];
    assert!(
        matches!(
            accesses.as_slice(),
            [
                typed::Access {
                    selected: typed::Selected::Derived {
                        kind: hir::Derived::Default,
                        ty: types::Type::Named { .. }
                    },
                    ..
                },
                typed::Access {
                    selected: typed::Selected::Field { index: 0, .. },
                    ..
                }
            ]
        ),
        "actual intermediate default then n field"
    );
    assert!(
        !typed.derived_defaults.contains_key(&site),
        "intermediate default is not replaced by a prepared Host call"
    );
    let tables = program.tables.borrow();
    let actual = assert_written_default_rows(&tables);
    assert_written_default_dependency(program, &tables, &actual, site);
}

fn assert_written_default_rows(tables: &hir::Tables) -> hir::Type {
    let prelude = value::Prelude::new(tables);
    let key = tables
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Key")
        .unwrap();
    let actual = hir::Type::Meaning {
        index: key,
        arguments: vec![hir::Type::Meaning {
            index: prelude.integer.unwrap(),
            arguments: Vec::new(),
        }],
    };
    let rows: Vec<_> = tables.dispatch.iter()
        .filter(|member| member.label == "default")
        .flat_map(|member| &member.rows)
        .filter(|row| matches!(&row.receiver,
            hir::Type::Meaning { index, .. } if *index == key))
        .filter(|row| matches!(row.target, hir::Implementation::Declared(index)
            if tables.declarations[index].label == "default"
            && tables.namespaces[tables.declarations[index].namespace] == "probe"))
        .collect();
    let [generic, instantiated] = rows.as_slice() else {
        panic!("exact generic and instantiated Key-owned default rows")
    };
    let hir::Implementation::Declared(target) = generic.target else {
        unreachable!()
    };
    assert_eq!(
        instantiated.target, generic.target,
        "both checked receiver shapes select the same supplied declaration"
    );
    assert_eq!(generic.receiver_spot, None);
    assert_eq!(instantiated.receiver_spot, None);
    assert_eq!(
        generic.receiver, tables.declarations[target].ty,
        "generic row retains the actual declaration's full binder"
    );
    assert_eq!(
        instantiated.receiver, actual,
        "second row is the actual script-issued Key<Integer> shape"
    );
    let hir::Type::Meaning { arguments, .. } = &generic.receiver else {
        unreachable!()
    };
    let [hir::Type::Parameter(parameter)] = arguments.as_slice() else {
        panic!("the generic Key row retains exactly its own binder")
    };
    let integer = hir::Type::Meaning {
        index: prelude.integer.unwrap(),
        arguments: Vec::new(),
    };
    assert_eq!(
        generic.receiver.substituted(&[*parameter], &[integer]),
        actual,
        "generic first-match binding and instantiated row agree exactly"
    );
    actual
}

fn assert_written_default_dependency(
    program: &Program,
    tables: &hir::Tables,
    actual: &hir::Type,
    site: (usize, usize),
) {
    let start = site.0;
    assert!(
        tables.nodes.iter().any(|node| {
            if node.span.start != start || node.span.end != site.1 {
                return false;
            }
            let hir::Kind::Field { value, index: 0 } = node.kind else {
                return false;
            };
            let call = &tables.nodes[value];
            if call.span != node.span || call.ty != *actual {
                return false;
            }
            let hir::Kind::Call {
                callee,
                slots,
                supplies,
                defaults,
                open,
            } = &call.kind
            else {
                return false;
            };
            let derived = &tables.nodes[*callee];
            slots.is_empty()
                && supplies.is_empty()
                && defaults.is_empty()
                && open.is_empty()
                && derived.span == node.span
                && derived.ty == *actual
                && matches!(&derived.kind, hir::Kind::Derived {
                kind: hir::Derived::Default, ty } if ty == actual)
        }),
        "actual field reads its exact zero-argument derived-default call"
    );
    assert!(program.bodies.iter().any(|body| body.blocks.iter().any(|block| {
        let mir::Terminator::Call { callee: mir::Callee::Derived {
            kind: hir::Derived::Default, ty }, dest, .. } = &block.terminator
        else { return false };
        ty == actual && body.blocks.iter().flat_map(|next| &next.statements).any(|statement|
            matches!(statement, mir::Statement::Assign(_, mir::Rvalue::Field(
                mir::Operand::Local(value), 0)) if value == dest))
    })), "MIR n field reads the same derived-default destination");
}

#[test]
fn written_default_retains_its_binder_across_concrete_call_orders() {
    use fipe_hir::hir::{Implementation, Type};

    for reads in [
        "num.default.n, txt.default.n",
        "txt.default.n, num.default.n",
    ] {
        let source = format!(
            "use probe\nnum: probe.Key<Integer> = probe.Key 7\n\
             txt: probe.Key<String> = probe.Key \"seven\"\n({reads})"
        );
        let (_, program) = Unit::new(
            &source,
            vec![("probe".into(), WRITTEN_DEFAULT_HEADER.into())],
            vec![],
        )
        .unwrap();
        let tables = program.tables.borrow();
        let mut defaults =
            tables.declarations.iter().enumerate().filter(|(_, decl)| {
                decl.label == "default"
                    && tables.namespaces[decl.namespace] == "probe"
            });
        let (target, declaration) = defaults.next().unwrap();
        assert!(defaults.next().is_none(), "one shared declaration");
        let Type::Meaning { index, arguments } = &declaration.ty else {
            panic!("expected Key<T>");
        };
        assert_eq!(tables.meanings[*index].label, "Key");
        assert!(matches!(arguments.as_slice(), [Type::Parameter(_)]));
        let prelude = value::Prelude::new(&tables);
        for (read, argument) in [
            ("num.default.n", prelude.integer),
            ("txt.default.n", prelude.string),
        ] {
            let actual = Type::Meaning {
                index: *index,
                arguments: vec![Type::Meaning {
                    index: argument.unwrap(),
                    arguments: Vec::new(),
                }],
            };
            assert!(tables
                .dispatch
                .iter()
                .filter(|member| member.label == "default")
                .flat_map(|member| &member.rows)
                .any(|row| row.receiver == actual
                    && row.target == Implementation::Declared(target)));
            let start = source.find(read).unwrap();
            assert_written_default_dependency(
                &program,
                &tables,
                &actual,
                (start, start + read.len()),
            );
        }
    }
}

#[test]
fn intermediate_value_default_intercepts_the_written_host_default() {
    let (unit, program) = Unit::new(
        WRITTEN_DEFAULT_SOURCE,
        vec![("probe".into(), WRITTEN_DEFAULT_HEADER.into())],
        vec![],
    )
    .expect("intermediate value default is admitted");
    assert_generic_written_default_producer(&program);
    let tables = program.tables.borrow();
    let on_vm = |budget| {
        let mut saved = (None, None);
        host_run_vm(&program, budget, |request| {
            supplied_host_reply(&tables, request, &mut saved, false)
        })
    };
    let whole = on_vm(None);
    let labels: Vec<_> = whole
        .1
        .iter()
        .map(|(request, _, _)| {
            let Request::Call { declaration, .. } = request else {
                panic!("call")
            };
            tables.declarations[*declaration].label.as_str()
        })
        .collect();
    assert_eq!(labels, ["keep", "default", "after"]);
    assert_eq!(whole.0.as_ref().expect("default n result"), &Value::Int(7));
    let executable =
        common::executable("intermediate-written-default", &unit, &program);
    let on_native = |budget| {
        let mut saved = (None, None);
        host_run_native(&executable, budget, |request| {
            supplied_host_reply(&tables, request, &mut saved, false)
        })
    };
    assert_eq!(on_native(None), whole);
    for limit in [whole.3 / 3, whole.3 / 2, whole.3.saturating_sub(1)] {
        let vm = on_vm(Some(limit));
        assert!(matches!(&vm.0, Err(fault) if fault.reason == Reason::Budget));
        assert_eq!(on_native(Some(limit)), vm);
    }
}
