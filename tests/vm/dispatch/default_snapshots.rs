//! Pending snapshots and effects for intermediate member defaults.

fn assert_intermediate_access_snapshot(typed: &fipe::typed::Typed) {
    use fipe::typed::DefaultValue;
    let mut pending = vec![typed];
    let mut seen = std::collections::BTreeSet::new();
    let mut intermediate_defaults = 0;
    while let Some(tree) = pending.pop() {
        if !seen.insert(std::ptr::from_ref(tree)) {
            continue;
        }
        for instance in
            tree.declared.iter().chain(tree.default_instances.values())
        {
            pending.push(&instance.typed);
        }
        for steps in tree.accesses.values() {
            for (index, step) in steps.iter().enumerate() {
                let Some(bound) = &step.bound else { continue };
                for (_, default) in &bound.defaults {
                    let DefaultValue::Expression(instance) = default else {
                        continue;
                    };
                    if index + 1 < steps.len() {
                        intermediate_defaults += 1;
                    }
                    pending.push(&instance.typed);
                }
            }
        }
    }
    assert!(
        intermediate_defaults > 0,
        "actual intermediate Access.bound retains its expression default"
    );
}

#[test]
fn intermediate_access_defaults_keep_pending_snapshots_and_generic_witnesses() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let header = "pub echo: a -> a\npub type B { pub n: Integer }\npub type A { pub seed: Integer }\nimpl A { pub step: (self: Self) -> (n: Integer = (A.g 7)) -> B = self n => B n, g = x => echo x }\npub entry: (value: Integer = ((A 0).step.n)) -> Integer";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", header)
        .expect("intermediate default header");
    let module = parse(lex("use probe\nprobe.entry")).expect("main");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("resolved main");
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "{errors:?}");
    assert_intermediate_access_snapshot(&typed);
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("intermediate default checks");
    let program = check::program(&unit);
    for wrong in [false, true] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("generic echo precedes entry")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "echo"
        );
        assert_eq!(arguments, vec![Value::Int(7)]);
        let result = machine.reply(
            &program,
            Reply::Value(Ok(if wrong {
                Value::text("wrong")
            } else {
                Value::Int(7)
            })),
        );
        if wrong {
            assert!(matches!(&result, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "the reply is not an Integer"), "wrong String reply must be refused as Integer before entry: {result:?}");
        } else {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = result
            else {
                panic!(
                    "entry follows completed intermediate default: {result:?}"
                )
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "entry"
            );
            assert_eq!(arguments, vec![Value::Int(7)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        }
    }
}

fn assert_distinct_intermediate_snapshots(typed: &fipe::typed::Typed) {
    use fipe::{resolve::Origin, typed::DefaultValue, types::Type};
    let mut pending = vec![typed];
    let mut seen = std::collections::BTreeSet::new();
    let mut observed = false;
    while let Some(tree) = pending.pop() {
        if !seen.insert(std::ptr::from_ref(tree)) {
            continue;
        }
        for instance in
            tree.declared.iter().chain(tree.default_instances.values())
        {
            pending.push(&instance.typed);
        }
        for (site, steps) in &tree.accesses {
            if steps.len() != 3
                || !matches!(&steps[0].head, Type::Named { name, .. } if name.name == "A")
            {
                continue;
            }
            let first_bound =
                steps[0].bound.as_ref().expect("first intermediate Bound");
            let next_bound =
                steps[1].bound.as_ref().expect("second intermediate Bound");
            let [(first_spot, DefaultValue::Expression(first))] =
                first_bound.defaults.as_slice()
            else {
                panic!("first owns exact Expression snapshot")
            };
            let [(next_spot, DefaultValue::Expression(next))] =
                next_bound.defaults.as_slice()
            else {
                panic!("second owns exact Expression snapshot")
            };
            assert_eq!(
                (*first_spot, *next_spot),
                (1, 1),
                "both defaults reuse the same full-span/spot key"
            );
            assert_ne!(
                first_bound.spots[1].0, next_bound.spots[1].0,
                "actual signature source sites differ"
            );
            assert_eq!(first.origin, Origin::Host("probe".into()));
            assert_eq!(next.origin, first.origin);
            assert_ne!(first.value, next.value);
            assert!(!std::rc::Rc::ptr_eq(&first.typed, &next.typed));
            assert!(
                matches!(first.typed.expr(first.value), Some(Type::Named { name, .. }) if name.origin == Origin::Prelude && name.name == "Integer")
            );
            assert!(
                matches!(next.typed.expr(next.value), Some(Type::Named { name, .. }) if name.origin == Origin::Prelude && name.name == "String")
            );
            let final_map = &tree.default_instances[&(site.0, site.1, 1)];
            assert_eq!(final_map.value, next.value);
            assert_ne!(
                final_map.value, first.value,
                "earlier step cannot use the final overwritten map"
            );
            observed = true;
        }
    }
    assert!(
        observed,
        "actual three-step chain and both owned default snapshots"
    );
}

fn intermediate_snapshot_reply_case(
    program: &fipe::mir::Program,
    wrong: usize,
) {
    use fipe::{
        embed::{Outcome, Reply, Request},
        value::Value,
        vm::Machine,
    };
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(program)
    else {
        panic!("first Integer tick")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "tick"
    );
    assert_eq!(arguments, vec![Value::Int(7)]);
    let outcome = machine.reply(
        program,
        Reply::Value(Ok(if wrong == 1 {
            Value::text("wrong")
        } else {
            Value::Int(7)
        })),
    );
    if wrong == 1 {
        assert!(
            matches!(&outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "the reply is not an Integer"),
            "{outcome:?}"
        );
        return;
    }
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("second String tick: {outcome:?}")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "tick"
    );
    assert_eq!(arguments, vec![Value::text("word")]);
    let outcome = machine.reply(
        program,
        Reply::Value(Ok(if wrong == 2 {
            Value::Int(9)
        } else {
            Value::text("word")
        })),
    );
    if wrong == 2 {
        assert!(
            matches!(&outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "the reply is not a String"),
            "{outcome:?}"
        );
        return;
    }
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    else {
        panic!("entry after both defaults: {outcome:?}")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "entry"
    );
    assert_eq!(
        arguments,
        vec![Value::Tuple(std::rc::Rc::new(vec![
            Value::Int(7),
            Value::text("word")
        ]))]
    );
    let expected = arguments[0].clone();
    assert_eq!(
        machine.reply(program, Reply::Value(Ok(expected.clone()))),
        Outcome::Done(Ok(expected))
    );
}

#[test]
fn intermediate_member_defaults_keep_distinct_same_key_snapshots_and_effect_order(
) {
    use fipe::{check, decl::Declarations, lex::lex, parse::parse};
    let header = "pub tick: a -> a\npub type A { pub seed: Integer }\npub type B { pub n: Integer }\npub type C { pub pair: Integer * String }\nimpl A { pub first: (self: Self) -> (value: Integer = (tick 7)) -> B = self value => B value }\nimpl B { pub next: (self: Self) -> (value: String = (tick \"word\")) -> C = self value => C (self.n, value) }\npub entry: (value: (Integer * String) = ((A 0).first.next.pair)) -> (Integer * String)";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", header)
        .expect("two intermediate defaults");
    let module = parse(lex("use probe\nprobe.entry")).expect("main");
    let resolved =
        fipe::resolve::resolve(&module, &declarations, &[]).expect("resolved");
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "{errors:?}");
    assert_distinct_intermediate_snapshots(&typed);
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("checked chain");
    let program = check::program(&unit);
    for wrong in [0, 1, 2] {
        intermediate_snapshot_reply_case(&program, wrong);
    }
}
