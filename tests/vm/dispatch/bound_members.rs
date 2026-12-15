//! Binding receivers, preserving owner witnesses and checking results.
use super::*;

#[test]
fn a_generic_bound_member_call_preserves_its_receiver() {
    let compare = "compare: Ord a => a -> a -> Ordering = a b => a.cmp b\n";
    assert_eq!(
        shown(&format!("{compare}(compare 1 2, compare 2 2, compare 3 2)")),
        "(Less, Equal, Greater)"
    );
    assert_eq!(
        shown("compare: Ord a => a -> a -> Bool = a b => a < b\ncompare 1 2"),
        "True"
    );
}

#[test]
fn a_generic_bound_member_can_be_aliased_grouped_or_returned() {
    for body in ["{ f = a.cmp\nf b }", "(a.cmp) b"] {
        assert_eq!(
            shown(&format!(
                "compare: Ord a => a -> a -> Ordering = a b => {body}\ncompare 1 2"
            )),
            "Less"
        );
    }
    assert_eq!(
        shown(
            "member: Ord a => a -> (a -> Ordering) = a => a.cmp\nf = member 1\nf 2"
        ),
        "Less"
    );
}

#[test]
fn a_bound_member_captures_an_effectful_receiver_before_its_argument() {
    use super::{check, lex, parse, Declarations, Machine, Outcome, Value};
    use fipe::{
        embed::{Reply, Request},
        value::structural,
    };
    let mut declarations = Declarations::new();
    declarations
        .commands("pub receiver_value: () -> Integer\npub argument_value: () -> Integer")
        .unwrap();
    let module = parse(lex("compare: Ord a => (() -> a) -> (() -> a) -> Ordering = f g => (f ()).cmp (g ())\ncompare receiver_value argument_value")).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(super::run::BUDGET));
    let mut outcome = machine.run(&program);
    for (label, answer) in [("receiver_value", 1), ("argument_value", 2)] {
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        else {
            panic!("expected {label}: {outcome:?}")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            label
        );
        assert_eq!(arguments, [Value::Unit]);
        outcome = machine.reply(&program, Reply::Value(Ok(Value::Int(answer))));
    }
    let Outcome::Done(Ok(value)) = outcome else {
        panic!("{outcome:?}")
    };
    assert_eq!(structural::show(&value, &program.tables.borrow()), "Less");
}

#[test]
fn bound_member_calls_preserve_each_written_receiver_position() {
    for (receiver_spot, parameters) in
        ["self other", "other self"].into_iter().enumerate()
    {
        let source = format!(
            "type P: Ord {{ value: Integer }}\nimpl P: Ord {{ cmp = {parameters} => if self.value < other.value {{ Less }} else {{ Greater }} }}\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\ncompare (P 1) (P 2)"
        );
        let program = super::run::program(&source);
        let tables = program.tables.borrow();
        assert!(tables.dispatch.iter().filter(|dispatch| dispatch.label == "cmp").flat_map(|dispatch| &dispatch.rows).any(|row| matches!(&row.receiver, fipe::hir::Type::Meaning {index, ..} if tables.meanings[*index].label == "P") && row.receiver_spot == Some(receiver_spot)));
        assert_eq!(shown(&source), "Less", "receiver parameters {parameters}");
    }
}

#[test]
fn one_generic_member_function_aligns_different_runtime_rows() {
    let types = "type P: Ord { value: Integer }\nimpl P: Ord { cmp = self other => if self.value < other.value { Less } else { Greater } }\ntype Q: Ord { value: Integer }\nimpl Q: Ord { cmp = other self => if self.value < other.value { Less } else { Greater } }\ncompare: Ord a => a -> a -> Ordering = a b => a.cmp b\n";
    for results in [
        "(compare (P 1) (P 2), compare (Q 1) (Q 2), (P 1).cmp (P 2), (Q 1).cmp (Q 2))",
        "(compare (Q 1) (Q 2), compare (P 1) (P 2), (Q 1).cmp (Q 2), (P 1).cmp (P 2))",
    ] {
        assert_eq!(
            shown(&format!("{types}{results}")),
            "(Less, Less, Less, Less)"
        );
    }
}

#[test]
fn bound_member_generic_owner_reply_is_checked() {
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
    let source="use host\ntype W<T> { value: T }\nimpl W<a> { op: Self -> a = self => host.get () }\nget = w => w.op\nget (W 1)";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    for reply in [Value::Int(7), Value::text("wrong")] {
        let mut machine = Machine::new(Some(100_000));
        let outcome = machine.run(&program);
        assert!(matches!(outcome, Outcome::Request(Request::Call { .. })));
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
fn bound_member_owner_witness_reaches_host_before_later_effects() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{Reason, Value},
        vm::{Frame, Machine},
    };
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub get: () -> a\npub after: a -> Integer")
        .unwrap();
    let source="use host\ntype W<T> { value: T }\nimpl W<a> { op: Self -> a = self => host.get () }\nget = w => w.op\nx = get (W 1)\nhost.after x";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    let integer = program
        .tables
        .borrow()
        .meanings
        .iter()
        .position(|meaning| meaning.label == "Integer")
        .unwrap();
    for wrong in [false, true] {
        let mut machine = Machine::new(Some(100_000));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = machine.run(&program)
        else {
            panic!("expected Host get")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "get"
        );
        assert_eq!(arguments, [Value::Unit]);
        let active = machine.program().unwrap();
        let raw = active
            .tables
            .borrow()
            .definitions
            .iter()
            .find(|definition| definition.label == "op")
            .unwrap()
            .body;
        assert!(machine.frames().iter().any(|frame|matches!(frame,Frame::Body(frame) if active.bodies[frame.body].node==raw && frame.meanings==[fipe::hir::Type::Meaning{index:integer,arguments:vec![]}])));
        let outcome = machine.reply(
            &program,
            Reply::Value(Ok(if wrong {
                Value::text("wrong")
            } else {
                Value::Int(7)
            })),
        );
        if wrong {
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
        } else {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("expected after")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments, [Value::Int(7)]);
            assert!(matches!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(77)))),
                Outcome::Done(Ok(Value::Int(77)))
            ));
        }
    }
}

#[test]
fn bound_member_dynamic_function_field_and_reversed_owner_types_work() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::Value,
        vm::Machine,
    };
    assert_eq!(
        shown(
            "type F<T> { op: () -> T }\nget = w => w.op\nget (F (_ => 7)) ()"
        ),
        "7"
    );
    let mut declarations = Declarations::new();
    declarations.module("host", "pub get: () -> a").unwrap();
    for (calls, replies) in [
        (
            "(get (W 1), get (W \"x\"))",
            vec![Value::Int(7), Value::text("ok")],
        ),
        (
            "(get (W \"x\"), get (W 1))",
            vec![Value::text("ok"), Value::Int(7)],
        ),
    ] {
        let source=format!("use host\ntype W<T> {{ value: T }}\nimpl W<a> {{ op: Self -> a = self => host.get () }}\nget = w => w.op\n{calls}");
        let module = parse(lex(&source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        let mut machine = Machine::new(Some(100_000));
        let mut outcome = machine.run(&program);
        for reply in &replies {
            assert!(matches!(outcome, Outcome::Request(Request::Call { .. })));
            outcome = machine.reply(&program, Reply::Value(Ok(reply.clone())));
        }
        assert!(
            matches!(outcome,Outcome::Done(Ok(Value::Tuple(actual))) if *actual==replies)
        );
    }
}

#[test]
fn independent_bound_member_result_must_be_integer() {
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
    declarations
        .module(
            "host",
            "pub type M { pub n: Integer }\nimpl M { op: (self: Self) -> a }",
        )
        .unwrap();
    let source = "use host\nget = m => m.op\nx: Integer = get (host.M 7)\nx";
    let module = parse(lex(source)).unwrap();
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .unwrap();
    let program = check::program(&unit);
    for reply in [Value::Int(7), Value::text("wrong")] {
        let mut machine = Machine::new(Some(100_000));
        let request = machine.run(&program);
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = request
        else {
            panic!("expected op")
        };
        assert_eq!(
            program.tables.borrow().declarations[declaration].label,
            "op"
        );
        assert_eq!(arguments.len(), 1);
        assert!(
            matches!(&arguments[0],Value::Record(record) if record.fields==[Value::Int(7)])
        );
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
fn independent_result_survives_supplied_grouped_and_partial_member_reads() {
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
    declarations.module("host","pub type M { pub n: Integer }\nimpl M { op: Integer -> Integer -> (self: Self) -> a }").unwrap();
    for ending in [
        "x: Integer = get (host.M 7) 3 4\nx",
        "x: Integer = (get (host.M 7)) 3 4\nx",
        "f = get (host.M 7)\ng = f 3\nx: Integer = g 4\nx",
    ] {
        let source = format!("use host\nget = m => m.op\n{ending}");
        let module = parse(lex(&source)).unwrap();
        let unit = check::check(
            &module,
            &declarations,
            &[],
            check::Options::default(),
        )
        .unwrap();
        let program = check::program(&unit);
        for wrong in [false, true] {
            let mut machine = Machine::new(Some(100_000));
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = machine.run(&program)
            else {
                panic!("expected op")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "op"
            );
            assert_eq!(&arguments[..2], &[Value::Int(3), Value::Int(4)]);
            assert!(
                matches!(&arguments[2],Value::Record(record) if record.fields==[Value::Int(7)])
            );
            let outcome = machine.reply(
                &program,
                Reply::Value(Ok(if wrong {
                    Value::text("wrong")
                } else {
                    Value::Int(9)
                })),
            );
            if wrong {
                assert!(
                    matches!(
                        outcome,
                        Outcome::Done(Err(fipe::vm::Fault {
                            reason: Reason::Host(_),
                            ..
                        }))
                    ),
                    "{ending}: {outcome:?}"
                );
            } else {
                assert!(matches!(outcome, Outcome::Done(Ok(Value::Int(9)))));
            }
        }
    }
}
