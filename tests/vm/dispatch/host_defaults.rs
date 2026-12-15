//! Generic host defaults, their owners and retained witnesses.

#[test]
fn host_written_defaults_deliver_each_generic_instance_to_the_host() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let header="pub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: () -> (Integer * String) = _ => { first: Integer = entry 7\nsecond: String = entry \"word\"\n(first, second) } }\npub entry: (seed: a) -> (n: a = seed) -> a";
    let mut host = Declarations::new();
    host.module("probe", header).unwrap();
    let module = parse(lex("use probe\nprobe.A.f ()")).unwrap();
    let unit =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let mut outcome = machine.run(&program);
    for expected in [Value::Int(7), Value::text("word")] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("entry request: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "entry"
        );
        assert_eq!(arguments, vec![expected.clone(), expected.clone()]);
        outcome = machine.reply(&program, Reply::Value(Ok(expected)));
    }
    assert!(
        matches!(outcome,Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice()==[Value::Int(7),Value::text("word")])
    );
}

#[test]
fn host_written_default_queues_keep_late_plain_and_family_results() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{structural, Value},
        vm::Machine,
    };
    for stage in ["g = x => x", "g = x => Just x"] {
        let header = format!("pub type A {{ pub n: Integer }}\nimpl A {{ n => Self {{ n: n }}, f: Integer -> Maybe<Integer> = seed => entry seed, {stage} }}\npub entry: (seed: Integer) -> (value: Maybe<Integer> = (Just seed |: A.g)) -> Maybe<Integer>");
        let mut declarations = Declarations::new();
        declarations.module("probe", &header).expect("Host header");
        let module = parse(lex("use probe\nprobe.A.f 7")).expect("main");
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .expect("late default stage checks");
        let program = check::program(&unit);
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("one actual entry request")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "entry"
        );
        assert_eq!(arguments.len(), 2);
        assert_eq!(arguments[0], Value::Int(7));
        assert_eq!(
            structural::show(&arguments[1], &program.tables.borrow()),
            "Just 7"
        );
        let Outcome::Done(Ok(value)) =
            machine.reply(&program, Reply::Value(Ok(arguments[1].clone())))
        else {
            panic!("entry reply is terminal")
        };
        assert_eq!(
            structural::show(&value, &program.tables.borrow()),
            "Just 7"
        );
    }
}

#[test]
fn host_written_default_owners_keep_late_field_accesses_per_invocation() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let header = "pub type Box { pub n: Integer }\npub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: () -> (Integer * Integer) = _ => (entry 7, entry 8), g = x => Box x }\npub entry: (seed: Integer) -> (n: Integer = (A.g seed).n) -> Integer";
    let mut declarations = Declarations::new();
    declarations.module("probe", header).expect("Host header");
    let module = parse(lex("use probe\nprobe.A.f ()")).expect("main");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("late field defaults");
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let mut outcome = machine.run(&program);
    for expected in [7, 8] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("one entry per invocation: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "entry"
        );
        assert_eq!(arguments, vec![Value::Int(expected), Value::Int(expected)]);
        outcome =
            machine.reply(&program, Reply::Value(Ok(Value::Int(expected))));
    }
    assert!(
        matches!(outcome, Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice() == [Value::Int(7), Value::Int(8)])
    );
}

#[test]
fn host_written_default_owners_stamp_constrained_callee_and_constructor_work() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::structural,
        vm::Machine,
    };
    let header = "pub type Box<T: Eq>: Eq { pub n: T }\npub type A { pub n: Integer }\nimpl A { n => Self { n: n }, f: Integer -> Box<Integer> = seed => entry seed }\npub take: Eq a => a -> a = x => x\npub entry: (seed: Integer) -> (n: Box<Integer> = (take (Box seed))) -> Box<Integer>";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", header)
        .expect("constrained Host header");
    let module = parse(lex("use probe\nprobe.A.f 7")).expect("main");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("callee and constructor obligations");
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("entry follows written take")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "entry"
    );
    assert_eq!(arguments.len(), 2);
    assert_eq!(
        structural::show(&arguments[1], &program.tables.borrow()),
        "Box 7"
    );
    let Outcome::Done(Ok(value)) =
        machine.reply(&program, Reply::Value(Ok(arguments[1].clone())))
    else {
        panic!("terminal boxed result")
    };
    assert_eq!(structural::show(&value, &program.tables.borrow()), "Box 7");
}

fn assert_record_default_listings(typed: &fipe::typed::Typed) {
    let mut listings = 0;
    for instance in &typed.declared {
        for (site, value) in &instance.typed.derived_defaults {
            let fipe::typed::DefaultValue::Record { ty, fields } = value else {
                continue;
            };
            if !matches!(ty, fipe::types::Type::Named { name, .. } if name.name == "R")
            {
                continue;
            }
            assert_eq!(fields.len(), 2);
            assert!(
                fields.iter().all(|(_, _, value)| matches!(
                    value,
                    fipe::typed::DefaultValue::Expression(_)
                )),
                "listing retains both actual expression snapshots"
            );
            assert!(
                !instance
                    .typed
                    .default_instances
                    .keys()
                    .any(|(start, end, _)| (*start, *end) == *site),
                "temporary listing lookup map is selectively restored"
            );
            listings += 1;
        }
    }
    assert!(
        listings > 0,
        "actual Derived::Default Record listing route must be checked"
    );
}

#[test]
fn host_written_record_default_listing_keeps_instances_and_effect_order() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let header = "pub seed: () -> Integer\npub type R: Default { pub n: Integer = (seed ()), pub doubled: Integer = (n + n) }\npub entry: (value: R = (R.default)) -> R\npub type A { pub n: Integer }\nimpl A { make: () -> (R * R) = _ => (entry, entry) }";
    let mut declarations = Declarations::new();
    declarations
        .module("probe", header)
        .expect("record default header");
    let module = parse(lex("use probe\nprobe.A.make ()")).expect("main");
    let resolved = fipe::resolve::resolve(&module, &declarations, &[])
        .expect("resolved main");
    let (typed, errors) =
        fipe::infer::infer_partial(&module, &resolved, &declarations, &[]);
    assert!(errors.is_empty(), "{errors:?}");
    assert_record_default_listings(&typed);
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("embedded record defaults");
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let mut outcome = machine.run(&program);
    let mut expected = Vec::new();
    for seed in [7, 8] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("seed precedes entry: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "seed"
        );
        assert_eq!(arguments, vec![Value::Unit]);
        outcome = machine.reply(&program, Reply::Value(Ok(Value::Int(seed))));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("entry follows its own record construction: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "entry"
        );
        assert_eq!(arguments.len(), 1);
        let Value::Record(record) = &arguments[0] else {
            panic!("R argument")
        };
        assert_eq!(
            record.fields.as_slice(),
            [Value::Int(seed), Value::Int(seed + seed)]
        );
        expected.push(arguments[0].clone());
        outcome =
            machine.reply(&program, Reply::Value(Ok(arguments[0].clone())));
    }
    assert!(
        matches!(outcome, Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice() == expected.as_slice())
    );
}

#[test]
fn retained_default_witness_checks_host_reply_before_later_effect() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    const HOST: &str = "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, pub result: T = w.op }\npub after: Integer -> Integer\n";
    const SOURCE: &str = "use host\nmake = w => host.R { w: w }\nr = make (host.W 1)\nhost.after r.result\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    for valid in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("get request");
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments.as_slice(), [Value::Unit]);
        let outcome = machine.reply(
            &program,
            Reply::Value(Ok(if valid {
                Value::Int(7)
            } else {
                Value::text("wrong")
            })),
        );
        if valid {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("after exact healthy result: {outcome:?}");
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments.as_slice(), [Value::Int(7)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: Reason::Host(ref message), .. })) if message.contains("Integer")),
                "specific Integer reply refusal before after: {outcome:?}"
            );
        }
    }
}
#[test]
fn retained_private_default_witness_checks_host_reply_before_later_effect() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    const HOST: &str = "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, result: T = w.op }\npub after: Integer -> Integer\npub read: R<a> -> a = r => r.result\n";
    const SOURCE: &str = "use host\nmake = w => host.R { w: w }\nr = make (host.W 1)\nhost.after (host.read r)\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    for valid in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("get request");
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments.as_slice(), [Value::Unit]);
        let outcome = machine.reply(
            &program,
            Reply::Value(Ok(if valid {
                Value::Int(7)
            } else {
                Value::text("wrong")
            })),
        );
        if valid {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("after exact healthy result: {outcome:?}");
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments.as_slice(), [Value::Int(7)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: Reason::Host(ref message), .. })) if message.contains("Integer")),
                "specific Integer reply refusal before after: {outcome:?}"
            );
        }
    }
}

#[test]
fn annotated_default_witness_keeps_caller_rigid_before_later_effect() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    const HOST: &str = "pub get: () -> a\npub type W<T> { pub value: T }\nimpl W<a> { op: Self -> a = self => get () }\npub type R<T> { pub w: W<T>, pub result: T = w.op }\npub after: Integer -> Integer\n";
    const SOURCE: &str = "use host\nmake: host.W<a> -> host.R<a> = w => host.R { w: w }\nr = make (host.W 1)\nhost.after r.result\n";
    let mut declarations = Declarations::new();
    declarations.module("host", HOST).unwrap();
    let module = parse(lex(SOURCE)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    for valid in [true, false] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("get request");
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments.as_slice(), [Value::Unit]);
        let outcome = machine.reply(
            &program,
            Reply::Value(Ok(if valid {
                Value::Int(7)
            } else {
                Value::text("wrong")
            })),
        );
        if valid {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("after exact healthy result: {outcome:?}");
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments.as_slice(), [Value::Int(7)]);
            assert_eq!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(7)))),
                Outcome::Done(Ok(Value::Int(7)))
            );
        } else {
            assert!(
                matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: Reason::Host(ref message), .. })) if message.contains("Integer")),
                "specific Integer reply refusal before after: {outcome:?}"
            );
        }
    }
}
