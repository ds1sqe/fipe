//! Field access, application and evaluation of grouped receiver chains.
use super::*;

#[test]
fn field_dispatch_receiver_keeps_generic_and_anonymous_accessors() {
    for (source, expected) in [
        ("type Record { n: Integer }\nget = r => r.n\na = get (Record 4)\na + 1", "5"),
        ("type R { name: String, size: Integer }\nxs = [R \"a\" 2, R \"b\" 1]\n(xs | map .name, xs | sort -by .size | map .name)", "([\"a\", \"b\"], [\"b\", \"a\"])") ,
        ("type F { op: Integer -> Integer }\nf = F (x => x + 1)\nget = r => r.op\n(get f) 7", "8"),
    ] {
        assert_eq!(shown(source), expected, "{source}");
    }
}

#[test]
fn field_dispatch_receiver_keeps_function_field_and_written_member_order() {
    let source = "type F { op: Integer -> Integer }\ntype M { n: Integer }\nimpl M { op = delta self => self.n + delta }\ncall = x => x.op 7\n(call (F (x => x + 1)), call (M 2))";
    assert_eq!(shown(source), "(8, 9)");
}

#[test]
fn field_dispatch_receiver_applies_multiple_and_partial_arguments() {
    let source = "type F { op: Integer -> Integer -> Integer }\ntype M { n: Integer }\nimpl M { op = a b self => self.n + a * 10 + b }\ncall = x => x.op 3 4\npartial = x => x.op 3\nf = F (a b => a * 10 + b)\n(call f, call (M 2), (partial f) 4, (partial (M 2)) 4)";
    assert_eq!(shown(source), "(34, 36, 34, 36)");
}

#[test]
fn field_dispatch_receiver_runs_supplies_once_and_preserves_body_fault() {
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
    host.module("host", "pub receiver: () -> Integer\npub a: () -> Integer\npub b: () -> Integer\npub body: Integer -> Integer -> Integer\npub after: Integer -> Integer").unwrap();
    let source = "use host\ntype F { op: Integer -> Integer -> Integer }\nmake = _ => { ignored = host.receiver ()\nF (a b => host.body a b) }\ncall = x => x.op (host.a ()) (host.b ())\nhost.after (call (make ()))";
    let module = parse(lex(source)).unwrap();
    let checked =
        check::check(&module, &host, &[], check::Options::default()).unwrap();
    let program = check::program(&checked);
    for fault in [false, true] {
        let mut machine = Machine::new(None);
        let mut outcome = machine.run(&program);
        for (label, arguments, reply) in [
            ("receiver", vec![Value::Unit], Ok(Value::Int(99))),
            ("a", vec![Value::Unit], Ok(Value::Int(3))),
            ("b", vec![Value::Unit], Ok(Value::Int(4))),
            (
                "body",
                vec![Value::Int(3), Value::Int(4)],
                if fault {
                    Err("body denied".into())
                } else {
                    Ok(Value::Int(34))
                },
            ),
        ] {
            let Outcome::Request(Request::Call {
                declaration,
                arguments: actual,
                ..
            }) = outcome
            else {
                panic!("expected {label}: {outcome:?}")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                label
            );
            assert_eq!(actual, arguments);
            outcome = machine.reply(&program, Reply::Value(reply));
        }
        if fault {
            assert!(
                matches!(outcome, Outcome::Done(Err(fipe::vm::Fault { reason: Reason::Host(ref message), .. })) if message == "body denied")
            );
        } else {
            let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = outcome
            else {
                panic!("after")
            };
            assert_eq!(
                program.tables.borrow().declarations[declaration].label,
                "after"
            );
            assert_eq!(arguments, vec![Value::Int(34)]);
            assert!(matches!(
                machine.reply(&program, Reply::Value(Ok(Value::Int(34)))),
                Outcome::Done(Ok(Value::Int(34)))
            ));
        }
    }
}

#[test]
fn an_impl_value_member_is_computed_on_its_first_read() {
    let source =
        "type P { x: Integer }\nimpl P { origin = Self 1 }\nP.origin.x";
    assert_eq!(shown(source), "1");
    let source = "type P { x: Integer }\nimpl P { origin = Self 2 }\n(P.origin.x, P.origin.x + 1)";
    assert_eq!(shown(source), "(2, 3)");
}

#[test]
fn grouped_receivers_keep_whole_chains_single_fields_and_one_evaluation() {
    use fipe::{
        check,
        decl::Declarations,
        embed::{Outcome, Reply, Request},
        lex::lex,
        parse::parse,
        value::{structural, Value},
        vm::Machine,
    };
    let mut declarations = Declarations::new();
    declarations
        .module("probe", "pub tick: () -> Integer")
        .expect("effect header");
    let text = "use probe\ntype Inner { n: Integer }\ntype Outer { n: Integer, inner: Inner }\n((Outer 9 (Inner (probe.tick ()))).inner.n, (Inner 3).n)";
    let module = parse(lex(text)).expect("grouped chains");
    let unit =
        check::check(&module, &declarations, &[], check::Options::default())
            .expect("checked chains");
    let program = check::program(&unit);
    let mut machine = Machine::new(Some(100_000));
    let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("one receiver effect")
    };
    assert_eq!(
        program.tables.borrow().declarations[declaration].label,
        "tick"
    );
    assert_eq!(arguments, vec![Value::Unit]);
    let Outcome::Done(Ok(value)) =
        machine.reply(&program, Reply::Value(Ok(Value::Int(7))))
    else {
        panic!("no duplicate receiver effect")
    };
    assert_eq!(structural::show(&value, &program.tables.borrow()), "(7, 3)");
    let file = parse(lex("pub type Inner { pub n: Integer }\npub type Outer { inner: Inner }\npub item = Outer (Inner 7)\npub inside = (item).inner.n")).expect("private field source");
    let files = vec![("one".into(), file)];
    let module = parse(lex("use one\none.inside")).expect("own-source access");
    let unit = check::check(
        &module,
        &Declarations::new(),
        &files,
        check::Options::default(),
    )
    .expect("private access allowed in owner");
    let program = check::program(&unit);
    assert_eq!(
        Machine::new(Some(100_000)).run(&program),
        Outcome::Done(Ok(Value::Int(7)))
    );
    let module = parse(lex("use one\n(one.item).inner.n"))
        .expect("outside private access");
    let errors = check::check(
        &module,
        &Declarations::new(),
        &files,
        check::Options::default(),
    )
    .expect_err("intermediate private field remains private");
    assert!(errors.iter().any(|error| matches!(error, check::Error::Type(error) if matches!(error.reason, fipe::infer::Reason::PrivateField { .. }))), "{errors:?}");
}
