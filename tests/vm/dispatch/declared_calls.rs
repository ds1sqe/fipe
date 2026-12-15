//! Declared call order, operator arguments and generic reply checks.

#[test]
fn a_declared_member_receives_ordered_arguments_before_its_receiver() {
    use super::{check, lex, parse, Declarations, Machine, Outcome, Value};
    use fipe::embed::{Reply, Request};
    let self_spot = 2;
    let signature = "Integer -> Integer -> (self: Self) -> Integer";
    let mut declarations = Declarations::new();
    declarations.module("csv", &format!("pub type Measure where self.mix: Integer -> Integer -> Integer\npub type P: Measure {{ pub value: Integer }}\nimpl P: Measure {{ mix: {signature} }}")).unwrap();
    let module = parse(lex("use csv\ninvoke: csv.Measure a => a -> Integer -> Integer -> Integer = p x y => p.mix x y\ninvoke (csv.P 7) 10 20")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(super::run::BUDGET));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("expected declared member")
    };
    let tables = program.tables.borrow();
    assert_eq!(tables.declarations[declaration].label, "mix");
    assert_eq!(arguments.len(), 3);
    let Value::Record(receiver) = &arguments[self_spot] else {
        panic!("receiver at {self_spot}")
    };
    assert_eq!(tables.meanings[receiver.meaning].label, "P");
    assert_eq!(receiver.fields, [Value::Int(7)]);
    let others: Vec<_> = arguments
        .iter()
        .enumerate()
        .filter(|(spot, _)| *spot != self_spot)
        .map(|(_, value)| value.clone())
        .collect();
    assert_eq!(others, [Value::Int(10), Value::Int(20)]);
    drop(tables);
    assert_eq!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(99)))),
        Outcome::Done(Ok(Value::Int(99)))
    );
}

#[test]
fn adapter_control_concat_protocol_returns_function() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let mut host = Declarations::new();
    host.module("host", "pub type M { pub n: Integer }\npub save: (String -> Integer) -> ()\nimpl M { concat: (self: Self) -> a }").unwrap();
    let source="use host\nhost.save (s => 9)\ntext: String = \"x\"\nanswer: Integer = (host.M 7) ++ text\nanswer";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let first = machine.run(&program);
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = first
    else {
        panic!("save")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "save"
    );
    let [function @ Value::Function(_)] = arguments.as_slice() else {
        panic!("function")
    };
    let function = function.clone();
    let second = machine.reply(&program, Reply::Value(Ok(Value::Unit)));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = second
    else {
        panic!("concat")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "concat"
    );
    assert_eq!(arguments.len(), 1, "self-only protocol");
    let finish = machine.reply(&program, Reply::Value(Ok(function)));
    assert!(matches!(finish, Outcome::Done(Ok(Value::Int(9)))));
}

fn declared_member_order_case(generic: bool) {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let mut host = Declarations::new();
    host.module("host","pub type M { pub n: Integer }\npub save: (String -> Integer) -> ()\npub text: () -> String\nimpl M { concat: (self: Self) -> a }").unwrap();
    let tail = if generic {
        "cat = lhs => lhs ++ (host.text ())\nanswer: Integer = cat (host.M 7)\nanswer"
    } else {
        "answer: Integer = (host.M 7) ++ (host.text ())\nanswer"
    };
    let source = format!("use host\nhost.save (s => 9)\n{tail}");
    let module = parse(lex(&source)).unwrap();
    let unit =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let mut outcome = machine.run(&program);
    let mut saved = None;
    let mut order = Vec::new();
    for _ in 0..5 {
        match outcome {
            Outcome::Done(_) => break,
            Outcome::Request(Request::Call {
                declaration,
                ref arguments,
                ..
            }) => {
                let label = program.tables.borrow().declarations[declaration]
                    .label
                    .clone();
                order.push(label.clone());
                let reply = match label.as_str() {
                    "save" => {
                        let [function @ Value::Function(_)] =
                            arguments.as_slice()
                        else {
                            panic!("saveFn")
                        };
                        saved = Some(function.clone());
                        Value::Unit
                    }
                    "text" => {
                        assert_eq!(arguments.as_slice(), [Value::Unit]);
                        Value::text("x")
                    }
                    "concat" => {
                        assert_eq!(arguments.len(), 1);
                        assert!(
                            matches!(&arguments[0],Value::Record(record)if record.fields==[Value::Int(7)])
                        );
                        saved.clone().unwrap()
                    }
                    _ => panic!("unexpected {label}"),
                };
                outcome = machine.reply(&program, Reply::Value(Ok(reply)));
            }
            Outcome::Request(_) => panic!("unexpectedFile"),
        }
    }
    assert_eq!(
        order,
        ["save", "concat", "text"],
        "callee must execute before returned-function rhs"
    );
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(9)))));
}
#[test]
fn effectful_rhs_order_direct() {
    declared_member_order_case(false);
}
#[test]
fn effectful_rhs_order_generic() {
    declared_member_order_case(true);
}

#[test]
fn declared_function_reply_failure_precedes_rhs_for_direct_and_generic_calls() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    let mut host = Declarations::new();
    host.module("host","pub type M { pub n: Integer }\npub text: () -> String\nimpl M { concat: (self: Self) -> a }").unwrap();
    for ending in ["answer: Integer = (host.M 7) ++ (host.text ())\nanswer","cat = lhs => lhs ++ (host.text ())\nanswer: Integer = cat (host.M 7)\nanswer"] {
        let source=format!("use host\n{ending}");let module=parse(lex(&source)).unwrap();let unit=check::check(&module,&host,&[],check::Options::default()).unwrap();let program=check::program(&unit);let mut machine=Machine::new(Some(100_000));
        let Outcome::Request(Request::Call{declaration,arguments,..})=machine.run(&program)else{panic!("concat")};assert_eq!(program.tables.borrow().declarations[declaration].label,"concat");assert_eq!(arguments.len(),1);
        let result=machine.reply(&program,Reply::Value(Ok(Value::Int(9))));assert!(matches!(result,Outcome::Done(Err(fipe::vm::Fault{reason:Reason::Host(_),..}))),"{ending}: {result:?}");
    }
}

#[test]
fn a_two_formal_generic_operator_waits_for_rhs_before_host_call() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    let mut host = Declarations::new();
    host.module("host","pub type M { pub n: Integer }\npub text: () -> String\nimpl M { concat: String -> (self: Self) -> Integer }").unwrap();
    let source = "use host\ncat = lhs => lhs ++ (host.text ())\ncat (host.M 7)";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("text")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "text"
    );
    assert_eq!(arguments, [Value::Unit]);
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, Reply::Value(Ok(Value::text("x"))))
    else {
        panic!("concat")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "concat"
    );
    assert_eq!(arguments[0], Value::text("x"));
    assert!(
        matches!(&arguments[1],Value::Record(record)if record.fields==[Value::Int(7)])
    );
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(Value::Int(9)))),
        Outcome::Done(Ok(Value::Int(9)))
    ));
}

#[test]
fn declared_generic_replies_check_scalar_and_structured_results_before_later_effects(
) {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Prelude, Value},
        vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations.module("host", "pub echo: a -> a\npub wrapped: a -> Maybe<a>\npub after: Integer -> Integer\npub after_maybe: Maybe<Integer> -> Maybe<Integer>").expect("generic reply contracts");
    for (source, target, after, structured) in [
        ("use host\nforward = x => host.echo x\nhost.after (forward 7)", "echo", "after", false),
        ("use host\nforward = x => host.wrapped x\nhost.after_maybe (forward 7)", "wrapped", "after_maybe", true),
    ] {
        let module = parse(lex(source)).expect("wrapper source");
        let unit = check::check(&module, &declarations, &[], check::Options::default()).expect("checked wrapper");
        let program = check::program(&unit);
        for wrong in [false, true] {
            let mut machine = Machine::new(Some(100_000));
            let Outcome::Request(Request::Call { declaration, arguments, .. }) = machine.run(&program) else { panic!("first generic request") };
            assert_eq!(program.tables.borrow().declarations[declaration].label, target);
            assert_eq!(arguments, vec![Value::Int(7)]);
            let reply = if wrong { Value::text("wrong") } else { Value::Int(7) };
            let reply = if structured { Prelude::new(&program.tables.borrow()).just(reply) } else { reply };
            let outcome = machine.reply(&program, Reply::Value(Ok(reply.clone())));
            if wrong {
                let expected = if structured { "the reply is not a Maybe<Integer>" } else { "the reply is not an Integer" };
                assert!(matches!(&outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(message), .. })) if message == expected), "wrong generic result must fail before {after}: {outcome:?}");
            } else {
                let Outcome::Request(Request::Call { declaration, arguments, .. }) = outcome else { panic!("later effect after valid reply: {outcome:?}") };
                assert_eq!(program.tables.borrow().declarations[declaration].label, after);
                assert_eq!(arguments, vec![reply.clone()]);
                assert_eq!(machine.reply(&program, Reply::Value(Ok(reply.clone()))), Outcome::Done(Ok(reply)));
            }
        }
    }
}

#[test]
fn declared_reply_witnesses_survive_partial_and_returned_functions() {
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
    declarations.module("host", "pub echo: a -> a\npub choose: a -> a -> a\npub after: Integer -> Integer").expect("generic partial contracts");
    for (source, target, expected_args, result) in [
        ("use host\nforward = x y => host.choose x y\npartial = forward 7\nhost.after (partial 9)", "choose", vec![Value::Int(7), Value::Int(9)], 9),
        ("use host\nmake = _ => (x => host.echo x)\nf = make ()\nhost.after (f 7)", "echo", vec![Value::Int(7)], 7),
    ] {
        let module = parse(lex(source)).expect("partial/returned ordinary function");
        let unit = check::check(&module, &declarations, &[], check::Options::default()).expect("checked transport");
        let program = check::program(&unit);
        for wrong in [false, true] {
            let mut machine = Machine::new(Some(100_000));
            let Outcome::Request(Request::Call { declaration, arguments, .. }) = machine.run(&program) else { panic!("generic request after applying retained function") };
            assert_eq!(program.tables.borrow().declarations[declaration].label, target);
            assert_eq!(arguments, expected_args);
            let outcome = machine.reply(&program, Reply::Value(Ok(if wrong { Value::text("wrong") } else { Value::Int(result) })));
            if wrong {
                assert!(matches!(&outcome, Outcome::Done(Err(fipe::vm::Fault { reason: fipe::value::Reason::Host(message), .. })) if message == "the reply is not an Integer"), "{outcome:?}");
            } else {
                let Outcome::Request(Request::Call { declaration, arguments, .. }) = outcome else { panic!("after valid function reply: {outcome:?}") };
                assert_eq!(program.tables.borrow().declarations[declaration].label, "after");
                assert_eq!(arguments, vec![Value::Int(result)]);
                assert_eq!(machine.reply(&program, Reply::Value(Ok(Value::Int(result)))), Outcome::Done(Ok(Value::Int(result))));
            }
        }
    }
}
