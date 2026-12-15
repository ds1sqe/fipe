//! Default expressions across files, private scopes and initialization.

#[test]
fn foreign_file_written_defaults_keep_their_checked_member_context() {
    use fipe::{
        check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
        value::structural, vm::Machine,
    };
    for stage in ["g = x => x", "g = x => Just x"] {
        let source = format!("pub type A {{ pub n: Integer }}\nimpl A {{ pub f: Integer -> Maybe<Integer> -> Maybe<Integer> = seed (value = (Just seed |: A.g)) => value, pub {stage} }}");
        let files =
            vec![("probe".into(), parse(lex(&source)).expect("File library"))];
        let module = parse(lex("use probe\nprobe.A.f 7")).expect("main");
        let unit = check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
        let program = check::program(&unit);
        let Outcome::Done(Ok(value)) =
            Machine::new(Some(100_000)).run(&program)
        else {
            panic!("File default must complete without Host effects")
        };
        assert_eq!(
            structural::show(&value, &program.tables.borrow()),
            "Just 7"
        );
    }
}

fn foreign_choose_default(module: &fipe::ast::Module) -> fipe::ast::ExprId {
    use fipe::ast::TypeKind;
    let signature = module
        .entries
        .iter()
        .find_map(|entry| {
            let fipe::ast::Entry::Item(item) = entry else {
                return None;
            };
            let fipe::ast::ItemKind::Declare { name, ty } = &item.kind else {
                return None;
            };
            (name.segments.as_slice() == ["choose"]).then_some(*ty)
        })
        .expect("choose signature");
    let mut pending_types = vec![signature];
    loop {
        let id = pending_types.pop().expect("actual signature default");
        match &module.ty(id).expect("signature type node").kind {
            TypeKind::Function { parameter, result } => {
                pending_types.push(*result);
                pending_types.push(*parameter);
            }
            TypeKind::Labeled {
                default: Some(value),
                ..
            } => break *value,
            TypeKind::Labeled { ty, .. } | TypeKind::Qualified { ty, .. } => {
                pending_types.push(*ty);
            }
            _ => (),
        }
    }
}

#[test]
fn foreign_default_hidden_reads_use_their_own_ast_and_actual_type() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Prelude, Value},
        vm::Machine,
    };
    use std::fmt::Write;
    let mut padding = String::new();
    for index in 0..20 {
        writeln!(&mut padding, "pad{index} = 0").unwrap();
    }
    let header = format!("{padding}pub choose: (seed: a) -> (parsed: Result<a, ParseError> = (read \"7\")) -> Result<a, ParseError>");
    let mut declarations = Declarations::new();
    declarations
        .module("foreign", &header)
        .expect("foreign header");
    let file = parse(lex("use foreign\npub f = seed => foreign.choose seed"))
        .expect("generic File caller");
    let foreign_module = &declarations
        .get_module("foreign")
        .expect("foreign namespace")
        .module;
    let default = foreign_choose_default(foreign_module);
    assert!(foreign_module.expr(default).is_some());
    assert!(
        file.expr(default).is_none(),
        "actual default exists only in its foreign arena"
    );
    let files = vec![("caller".into(), file)];
    for source in [
        "use caller\n(caller.f 0, caller.f 0.0)",
        "use caller\n(caller.f 0.0, caller.f 0)",
    ] {
        let module = parse(lex(source)).expect("main");
        let unit = check::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
        )
        .expect("foreign default checks");
        assert!(
            unit.tables()
                .definitions
                .iter()
                .any(|definition| definition.label == "f"
                    && definition.hidden.len() == 1),
            "generic caller transports the default's Read witness"
        );
        let program = check::program(&unit);
        let expected = if source.contains("f 0.0, caller.f 0)") {
            [Value::F64(7.0), Value::Int(7)]
        } else {
            [Value::Int(7), Value::F64(7.0)]
        };
        let mut machine = Machine::new(Some(100_000));
        let mut outcome = machine.run(&program);
        let mut replies = Vec::new();
        for expected in expected {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("foreign choose request: {outcome:?}")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "choose"
            );
            assert_eq!(arguments.len(), 2);
            let parsed = Prelude::new(&program.tables.borrow()).ok(expected);
            assert_eq!(arguments[1], parsed);
            replies.push(parsed.clone());
            outcome = machine.reply(&program, Reply::Value(Ok(parsed)));
        }
        assert!(
            matches!(outcome, Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice() == replies.as_slice())
        );
    }
}

#[test]
fn file_default_private_members_keep_distinct_files_with_identical_local_sites()
{
    use fipe::{
        ast::{Entry, ImplMember, ItemKind},
        check,
        decl::Declarations,
        embed::Outcome,
        lex::lex,
        parse::parse,
        value::structural,
        vm::Machine,
    };
    let mut files = Vec::new();
    let mut sites = Vec::new();
    for (stem, increment) in [("one", 1), ("two", 2)] {
        let text = format!("pub type A {{ pub n: Integer }}\nimpl A {{ pub f: Integer -> Maybe<Integer> -> Maybe<Integer> = seed (value = (Just seed |: A.g)) => value, g = x => x + {increment} }}");
        let module = parse(lex(&text)).expect("File with private helper");
        let site = module
            .entries
            .iter()
            .find_map(|entry| {
                let Entry::Item(item) = entry else {
                    return None;
                };
                let ItemKind::Impl { members, .. } = &item.kind else {
                    return None;
                };
                members.iter().find_map(|member| {
                    let ImplMember::Named {
                        name,
                        value: Some(value),
                        ..
                    } = member
                    else {
                        return None;
                    };
                    (name.segments.as_slice() == ["g"])
                        .then_some((name.span, *value))
                })
            })
            .expect("actual g site and body");
        sites.push(site);
        files.push((String::from(stem), module));
    }
    assert_eq!(
        sites[0], sites[1],
        "different files deliberately share local span and ExprId"
    );
    let declarations = Declarations::new();
    for (source, expected) in [
        (
            "use one\nuse two\n(one.A.f 7, two.A.f 7)",
            "(Just 8, Just 9)",
        ),
        (
            "use one\nuse two\n(two.A.f 7, one.A.f 7)",
            "(Just 9, Just 8)",
        ),
    ] {
        let module = parse(lex(source)).expect("main");
        let unit = check::check(
            &module,
            &declarations,
            &files,
            check::Options::default(),
        )
        .expect("private helpers visible in their own defaults");
        let program = check::program(&unit);
        let Outcome::Done(Ok(value)) =
            Machine::new(Some(100_000)).run(&program)
        else {
            panic!("ordinary File result")
        };
        assert_eq!(
            structural::show(&value, &program.tables.borrow()),
            expected
        );
    }
    let module = parse(lex("use one\none.A.g 7")).expect("outside private use");
    let errors =
        check::check(&module, &declarations, &files, check::Options::default())
            .expect_err("private helper remains inaccessible outside its File");
    assert!(errors.iter().any(|error| match error {
        check::Error::Resolve(error) => matches!(&error.reason, fipe::resolve::Reason::PrivateMember { member } if member == "g"),
        check::Error::Type(error) => matches!(&error.reason, fipe::infer::Reason::PrivateMember { member } if member == "g"),
        _ => false,
    }), "{errors:?}");
}

#[test]
fn nested_same_file_defaults_keep_owner_bearing_types_in_local_context() {
    use fipe::{
        check, decl::Declarations, embed::Outcome, lex::lex, parse::parse,
        value::Value, vm::Machine,
    };
    let file = "pub type A<T> { pub value: T }\nimpl A<T> { pub f: A<T> -> A<T> -> T = seed (value = (A.g seed)) => value.value, g: A<T> -> A<T> -> A<T> = seed (copy = seed) => copy }";
    let files =
        vec![("one".into(), parse(lex(file)).expect("nested File default"))];
    for source in [
        "use one\n(one.A.f (one.A 7), one.A.f (one.A \"word\"))",
        "use one\n(one.A.f (one.A \"word\"), one.A.f (one.A 7))",
    ] {
        let module = parse(lex(source)).expect("main");
        let unit = check::check(
            &module,
            &Declarations::new(),
            &files,
            check::Options::default(),
        )
        .expect("nested nominal defaults");
        let program = check::program(&unit);
        let Outcome::Done(Ok(Value::Tuple(values))) =
            Machine::new(Some(100_000)).run(&program)
        else {
            panic!("nested defaults complete")
        };
        let expected = if source.contains("f (one.A 7),") {
            vec![Value::Int(7), Value::text("word")]
        } else {
            vec![Value::text("word"), Value::Int(7)]
        };
        assert_eq!(values.as_slice(), expected.as_slice());
    }
}

#[test]
fn only_checked_files_initialize_once_in_dependency_order_with_nested_defaults()
{
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub tick: Integer -> Integer")
        .expect("initializer Host");
    let one = "use host\npub stamp = host.tick 1\npub type A<T> { pub value: T }\nimpl A<T> { pub f: A<T> -> A<T> -> T = seed (value = (A.g seed)) => value.value, g: A<T> -> A<T> -> A<T> = seed (copy = seed) => copy }";
    let two = "use one host\npub stamp = host.tick 2";
    let files = vec![
        ("two".into(), parse(lex(two)).expect("dependent File")),
        ("one".into(), parse(lex(one)).expect("dependency File")),
    ];
    let module = parse(lex("use two one\n(one.stamp, two.stamp, one.A.f (one.A 7), one.A.f (one.A \"word\"))"))
        .expect("main");
    let unit =
        check::check(&module, &declarations, &files, check::Options::default())
            .expect("nested defaults and true File initializers");
    assert_eq!(
        unit.tables()
            .modules
            .iter()
            .map(|module| module.label.as_str())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let mut outcome = machine.run(&program);
    for (argument, reply) in [(1, 11), (2, 22)] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("expected initializer tick {argument}: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "tick"
        );
        assert_eq!(arguments, vec![Value::Int(argument)]);
        outcome = machine.reply(&program, Reply::Value(Ok(Value::Int(reply))));
    }
    let expected = vec![
        Value::Int(11),
        Value::Int(22),
        Value::Int(7),
        Value::text("word"),
    ];
    assert!(
        matches!(outcome, Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice() == expected.as_slice())
    );
    let repeated = machine.run(&program);
    assert!(
        matches!(repeated, Outcome::Done(Ok(Value::Tuple(values))) if values.as_slice() == expected.as_slice()),
        "the same Machine reuses initialized files without more Host calls"
    );
}
