//! Receiver positions, arity, callable copies and resource arguments.
use super::*;

#[test]
fn receiverless_conversion_adapters_keep_their_declared_argument_order() {
    assert_eq!(shown("type Box: From<Integer> { value: Integer }\nimpl Box: From<Integer> { from = n => Self n }\n1 | try<Box>"), "Ok (Box 1)");
    assert_eq!(shown("type Box: TryFrom<Integer, String> { value: Integer }\nimpl Box: TryFrom<Integer, String> { try_from = n => Ok (Self n) }\n1 | to<Box>"), "Box 1");
}

#[test]
fn receiver_adapters_preserve_static_prefix_and_self_positions() {
    let prefix = "type M { n: Integer }\nimpl M { first = self a b => self.n + a * 10 + b }\nimpl M { middle = a self b => self.n + a * 10 + b }\nimpl M { last = a b self => self.n + a * 10 + b }\n";
    for tail in [
        "p = M.first (M 2)\np 3 4",
        "p = M.middle 3\np (M 2) 4",
        "p = M.last 3\np 4 (M 2)",
        "get = m => m.last\np = get (M 2)\np 3 4",
    ] {
        assert_eq!(shown(&format!("{prefix}{tail}")), "36", "{tail}");
    }
}

#[test]
fn receiver_adapters_keep_declared_function_result_out_of_formal_arity() {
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
    declarations.module("host", "pub type M { pub n: Integer }\npub save: (Integer -> Integer) -> ()\nimpl M { op: (self: Self) -> a }").unwrap();
    let source = "use host\nhost.save (n => n + 1)\ngetInt = m => { x: Integer = m.op\nx }\ngetFunction = m => { x: Integer -> Integer = m.op\nx }\nx = host.M 7\nfirst = getInt x\nsecond = getFunction x\nsecond 3";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    assert!(
        !program.receiver_adapters.is_empty(),
        "exercise actual dynamic declared adapters"
    );
    let rows = &program.tables.borrow().dispatch;
    assert!(rows
        .iter()
        .filter(|member| member.label == "op")
        .flat_map(|member| &member.rows)
        .all(|row| row.declared_arity == Some(1)));
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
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
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, Reply::Value(Ok(Value::Unit)))
    else {
        panic!("first op")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "op"
    );
    assert_eq!(arguments.len(), 1);
    let receiver = arguments[0].clone();
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.reply(&program, Reply::Value(Ok(Value::Int(10))))
    else {
        panic!("second op")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "op"
    );
    assert_eq!(arguments, [receiver]);
    assert!(matches!(
        machine.reply(&program, Reply::Value(Ok(function))),
        Outcome::Done(Ok(Value::Int(4)))
    ));
    let mut bad = Machine::new(Some(100_000));
    assert!(matches!(bad.run(&program), Outcome::Request(_)));
    assert!(matches!(
        bad.reply(&program, Reply::Value(Ok(Value::Unit))),
        Outcome::Request(_)
    ));
    let refused = bad.reply(&program, Reply::Value(Ok(Value::text("wrong"))));
    assert!(
        matches!(
            refused,
            Outcome::Done(Err(fipe::vm::Fault {
                reason: fipe::value::Reason::Host(_),
                ..
            }))
        ),
        "{refused:?}"
    );
}

#[test]
fn receiver_adapters_run_self_only_body_before_returned_function_is_called() {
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
        .module("host", "pub tick: () -> ()\npub after: () -> ()")
        .unwrap();
    let source = "use host\ntype M { n: Integer }\nimpl M { op = self => { host.tick ()\nx => self.n + x } }\nget = m => m.op\nf = get (M 7)\nhost.after ()\nf 3";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let mut outcome = machine.run(&program);
    for expected in ["tick", "after"] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("{expected}: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            expected
        );
        assert_eq!(arguments, [Value::Unit]);
        outcome = machine.reply(&program, Reply::Value(Ok(Value::Unit)));
    }
    assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(10)))));
}

#[test]
fn receiver_adapters_preserve_direct_definition_concrete_result() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations.module("host", "pub get: () -> a").unwrap();
    let source = "use host\ntype W<T> { value: T }\nimpl W<a> { op: Self -> a = self => host.get () }\nw: W<Integer> = W 1\nw.op";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    assert!(
        program.receiver_adapters.is_empty(),
        "concrete member resolves directly to a definition"
    );
    for reply in [Value::Int(7), Value::text("wrong")] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("get")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments, [Value::Unit]);
        let outcome = machine.reply(&program, Reply::Value(Ok(reply.clone())));
        if reply == Value::Int(7) {
            assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(7)))));
        } else {
            assert!(
                matches!(
                    outcome,
                    Outcome::Done(Err(fipe::vm::Fault {
                        reason: Reason::Host(_),
                        ..
                    }))
                ),
                "{outcome:?}"
            );
        }
    }
}

#[test]
fn receiver_adapters_keep_genuine_resource_prefix_and_generic_protocol() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{resource::ResourceDomain, Reason, Value},
        vm::Machine,
    };
    use std::rc::Rc;
    let mut declarations = Declarations::new();
    declarations.module("host", "pub type resource Rd<T>\npub open: Rd<Integer>\npub after: () -> ()\nimpl Rd<a> { op: Integer -> Integer -> (self: Self) -> a }").unwrap();
    let source =
        "use host\nget = r => r.op\nf = get host.open\nhost.after ()\nf 3 4";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let adapter = program
        .receiver_adapters
        .iter()
        .find(|adapter| {
            program.tables.borrow().dispatch[adapter.member].label == "op"
        })
        .unwrap();
    assert!(matches!(
        adapter.target,
        fipe::mir::ReceiverTarget::Declared(_)
    ));
    assert_eq!(program.bodies[adapter.body].arity, 3);
    assert_eq!(adapter.receiver_spot, 2);
    assert_eq!(
        program.tables.borrow().dispatch[adapter.member].rows[adapter.row]
            .declared_arity,
        Some(3)
    );
    for reply in [Value::Int(7), Value::text("wrong")] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call { declaration, .. }) =
            machine.run(&program)
        else {
            panic!("open")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "open"
        );
        let alias = ResourceDomain::new().issue(
            &machine.pending_resource_type().unwrap(),
            Rc::from(&b"entry"[..]),
        );
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.reply(&program, Reply::Value(Ok(alias.clone())))
        else {
            panic!("after")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "after"
        );
        assert_eq!(arguments, [Value::Unit]);
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.reply(&program, Reply::Value(Ok(Value::Unit)))
        else {
            panic!("op")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "op"
        );
        assert_eq!(arguments, [Value::Int(3), Value::Int(4), alias.clone()]);
        let (Value::Resource(expected), Value::Resource(actual)) =
            (&alias, &arguments[2])
        else {
            panic!("genuine alias")
        };
        assert!(Rc::ptr_eq(expected, actual));
        let outcome = machine.reply(&program, Reply::Value(Ok(reply.clone())));
        if reply == Value::Int(7) {
            assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(7)))));
        } else {
            assert!(
                matches!(
                    outcome,
                    Outcome::Done(Err(fipe::vm::Fault {
                        reason: Reason::Host(_),
                        ..
                    }))
                ),
                "{outcome:?}"
            );
        }
    }
}

#[test]
fn receiver_adapter_resource_free_callable_copy_spends_budget_before_host() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations.module("host", "pub type M<T> { pub n: Integer }\nimpl M<a> { op: (self: Self) -> Integer }").unwrap();
    let program = |depth: usize| {
        let mut phantom = "()".to_owned();
        for _ in 0..depth {
            phantom = format!("Vec<{phantom}>");
        }
        let source = format!(
            "use host\nget = m => m.op\nx: host.M<{phantom}> = host.M 7\nget x"
        );
        let module = parse(lex(&source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        assert!(!program.tables.borrow().has_resources);
        assert!(program
            .receiver_contexts
            .iter()
            .flatten()
            .any(|context| context.protocol_result.is_some()));
        program
    };
    let shallow = program(0);
    let deep = program(32);
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call { declaration, .. }) =
        machine.run(&shallow)
    else {
        panic!("shallow op")
    };
    assert_eq!(
        shallow.tables.borrow().declarations[declaration].label,
        "op"
    );
    let shallow_cost = machine.charged();
    assert!(matches!(
        machine.reply(&shallow, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    let Outcome::Request(Request::Call { declaration, .. }) =
        machine.run(&deep)
    else {
        panic!("deep op")
    };
    assert_eq!(deep.tables.borrow().declarations[declaration].label, "op");
    let deep_cost = machine.charged();
    assert!(deep_cost > shallow_cost + 32, "new callable copy must charge phantom syntax: {shallow_cost}/{deep_cost}");
    // Abandon a genuine deep pending request, then force failure during its
    // copied witness before another Host call can be presented.
    machine.set_budget(Some(shallow_cost));
    assert!(matches!(
        machine.run(&deep),
        Outcome::Done(Err(fipe::vm::Fault {
            reason: Reason::Budget,
            ..
        }))
    ));
    machine.set_budget(Some(100_000));
    assert!(matches!(
        machine.run(&shallow),
        Outcome::Request(Request::Call { .. })
    ));
    assert!(matches!(
        machine.reply(&shallow, Reply::Value(Ok(Value::Int(7)))),
        Outcome::Done(Ok(Value::Int(7)))
    ));
}
