//! Limits on defaults, returned members and callable arguments.
use super::*;

#[test]
fn scalar_omitted_default_keeps_its_same_file_limit() {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    let source = "use cli\ntype R { n: U8 = cli.port }\nr = R\nr.n\n";
    for port in [7, 300] {
        let program = super::host::program(source);
        let mut machine = Machine::new(Some(1 << 20));
        let Outcome::Request(Request::Call {
            declaration,
            arguments,
            environment,
        }) = machine.run(&program)
        else {
            panic!("the real omitted default must request cli.port")
        };
        {
            let tables = machine.program().unwrap().tables.borrow();
            let declaration = &tables.declarations[declaration];
            assert_eq!(tables.namespaces[declaration.namespace], "cli");
            assert_eq!(declaration.label, "port");
        }
        assert!(arguments.is_empty());
        assert!(environment.is_empty());
        let Outcome::Done(result) =
            machine.reply(&program, Reply::Value(Ok(Value::Int(port))))
        else {
            panic!("the scalar default must finish without another effect")
        };
        if port == 7 {
            assert_eq!(result.unwrap(), Value::Int(7));
        } else {
            let fault = result.unwrap_err();
            let Reason::Failed { entry, .. } = fault.reason else {
                panic!("{fault:?}")
            };
            let tables = machine.program().unwrap().tables.borrow();
            assert_eq!(tables.entries[entry].label, "U8");
        }
    }
}

#[test]
fn returned_member_original_signed_limits_survive_generic_exposure() {
    use fipe::{
        embed::{Reply, Request},
        value::Value,
    };
    const GENERIC: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> U8 -> U8 = self => (x => x) }\nget = m => m.op\nf = get (M 7)\nhost.after ()\nf (host.arg ())";
    const DIRECT: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> U8 -> U8 = self => (x => x) }\nf = (M 7).op\nhost.after ()\nf (host.arg ())";
    const PLAIN: &str = "use host\nk: Integer -> U8 -> U8 = self => (x => x)\nget = m => k m\nf = get 7\nhost.after ()\nf (host.arg ())";
    for source in [GENERIC, DIRECT, PLAIN] {
        for argument in [3, 300] {
            let mut declarations = Declarations::new();
            declarations.module("host", "pub tick: () -> Integer\npub after: () -> Integer\npub arg: () -> Integer").unwrap();
            let module = parse(lex(source)).unwrap();
            let unit = check::check(
                &module,
                &declarations,
                &[],
                check::Options::default(),
            )
            .unwrap();
            let program = check::program(&unit);
            let mut machine = Machine::new(Some(1 << 20));
            let mut outcome = machine.run(&program);
            let mut calls = Vec::new();
            let mut finished = false;
            for _ in 0..8 {
                match outcome {
                    Outcome::Request(Request::Call {
                        declaration,
                        arguments,
                        ..
                    }) => {
                        assert_eq!(arguments.as_slice(), [Value::Unit]);
                        let label = machine
                            .program()
                            .unwrap()
                            .tables
                            .borrow()
                            .declarations[declaration]
                            .label
                            .clone();
                        let value = match label.as_str() {
                            "after" => {
                                assert!(calls.is_empty());
                                Value::Int(99)
                            }
                            "arg" => {
                                assert_eq!(calls, ["after"]);
                                Value::Int(argument)
                            }
                            _ => panic!("unexpected {label}"),
                        };
                        calls.push(label);
                        outcome =
                            machine.reply(&program, Reply::Value(Ok(value)));
                    }
                    Outcome::Done(result) => {
                        assert_eq!(calls, ["after", "arg"]);
                        if argument == 3 {
                            assert_eq!(result.unwrap(), Value::Int(3));
                        } else {
                            let fault = result.unwrap_err();
                            assert!(
                                matches!(fault.reason, Reason::Failed { ref value, .. } if value == "300"),
                                "{fault:?}"
                            );
                        }
                        finished = true;
                        break;
                    }
                    other @ Outcome::Request(_) => {
                        panic!("unexpected {other:?}")
                    }
                }
            }
            assert!(finished, "bounded original exposure control");
        }
    }
}

#[test]
fn returned_member_predicate_only_witness_survives_dynamic_exposure() {
    const SOURCE: &str = "use host\nstep = { (b, Nothing) x => (b, Just x), (b, Just p) x => (if p <= x { b } else { False }, Just x) }\nis_sorted: Ord a => Vec<a> -> Bool = xs => { (b, _) = xs | fold (True, Nothing) step\n b }\ntype Sorted<T: Ord>: Vec<T> where is_sorted self\ntype M<T: Ord> { n: Integer }\nimpl M<a> { op: Self -> Sorted<a> -> Integer = self => (xs => host.after ()) }\nget = m => m.op\nx: M<Integer> = M 7\nf = get x\nf (host.items ())";
    original_sorted_witness_case(SOURCE, true);
    original_sorted_witness_case(SOURCE, false);
}

fn check_member_result_contract(
    source: &str,
    accepted: bool,
    supplied_name: &str,
) {
    let mut declarations = Declarations::new();
    declarations
        .module("host", "pub after: () -> Integer\npub arg: () -> Integer\n")
        .unwrap();
    let module = parse(lex(source)).unwrap();
    let checked =
        check::check(&module, &declarations, &[], check::Options::default());
    if !accepted {
        let errors = checked.unwrap_err();
        let start = source.rfind(supplied_name).unwrap();
        let expected = fipe::token::Span {
            start,
            end: start + supplied_name.len(),
        };
        assert_eq!(errors.len(), 1, "{source}: {errors:?}");
        assert!(matches!(&errors[0], check::Error::Type(fipe::infer::Error {
            span, reason: fipe::infer::Reason::Limit { message },
        }) if *span == expected && (message == "refuted entry against Integer -> U8"
            || message == "unproved function entry against Integer -> U8")),
            "exact source receiving function must meet its result contract: {errors:?}");
        return;
    }
    let program = check::program(
        &checked.unwrap_or_else(|errors| panic!("{source}: {errors:?}")),
    );
    let mut machine = Machine::new(Some(1 << 20));
    let Outcome::Request(fipe::embed::Request::Call {
        declaration,
        arguments,
        ..
    }) = machine.run(&program)
    else {
        panic!("healthy contract must reach exactly one after request");
    };
    assert_eq!(arguments, vec![fipe::value::Value::Unit]);
    assert_eq!(
        machine.program().unwrap().tables.borrow().declarations[declaration]
            .label,
        "after"
    );
    let Outcome::Done(Ok(value)) = machine.reply(
        &program,
        fipe::embed::Reply::Value(Ok(fipe::value::Value::Int(7))),
    ) else {
        panic!("after is the only effect and result");
    };
    assert_eq!(value, fipe::value::Value::Int(7));
}

#[test]
fn member_callable_contracts_check_whole_and_prestructured_receiving_functions()
{
    const PREFIX: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> Vec<Integer -> U8> -> Integer = self => (fs => host.after ()) }\n";
    for route in [
        "get = m => m.op\nf = get (M 7)\n",
        "invoke = m fs => m.op fs\n",
    ] {
        for (signature, body, accepted) in [
            ("Integer -> U8", "3", true),
            ("Integer -> Integer", "300", false),
            ("Integer -> Integer", "host.arg ()", false),
        ] {
            let call = if route.starts_with("get") {
                "f [provide]"
            } else {
                "invoke (M 7) [provide]"
            };
            let source = format!(
                "{PREFIX}{route}provide: {signature} = n => {body}\n{call}"
            );
            check_member_result_contract(&source, accepted, "provide");
        }
    }
}

#[test]
fn member_callable_contract_ports_follow_aliases_without_narrowing_same_var_siblings(
) {
    const PREFIX: &str = "use host\ntype M { n: Integer }\nimpl M { op: Self -> Vec<Integer -> U8> -> Integer = self => (fs => host.after ()) }\n";
    let alias = format!("{PREFIX}invoke = m fs => {{ copy = fs\n m.op copy }}\nprovide: Integer -> U8 = n => 3\ninvoke (M 7) [provide]");
    check_member_result_contract(&alias, true, "provide");
    let alias_bad = alias.replace(
        "provide: Integer -> U8 = n => 3",
        "provide: Integer -> Integer = n => 300",
    );
    check_member_result_contract(&alias_bad, false, "provide");
    let common = format!("{PREFIX}same = x y => if True {{ x }} else {{ y }}\ninvoke = m x y => {{ _ = same x y\n m.op x }}\ngood: Integer -> U8 = n => 3\nbad: Integer -> Integer = n => 300\n");
    check_member_result_contract(
        &format!("{common}invoke (M 7) [good] [bad]"),
        true,
        "good",
    );
    check_member_result_contract(
        &format!("{common}invoke (M 7) [bad] [good]"),
        false,
        "bad",
    );
}

#[test]
fn member_callable_contracts_keep_both_receiving_obligations_on_one_formal() {
    let prefix = "use host\ntype M { n: Integer }\nimpl M { small: Self -> Vec<Integer -> U8> -> Integer = self => (fs => host.after ()),\n wide: Self -> Vec<Integer -> U16> -> Integer = self => (fs => host.after ()) }\n";
    for body in ["_ = m.small fs\n m.wide fs", "_ = m.wide fs\n m.small fs"] {
        for (value, accepted) in [(200, true), (300, false)] {
            let source = format!("{prefix}invoke = m fs => {{ {body} }}\nprovide: Integer -> Integer = n => {value}\ninvoke (M 7) [provide]");
            let mut declarations = Declarations::new();
            declarations
                .module("host", "pub after: () -> Integer\n")
                .unwrap();
            let module = parse(lex(&source)).unwrap();
            let checked = check::check(
                &module,
                &declarations,
                &[],
                check::Options::default(),
            );
            if accepted {
                let unit = checked
                    .unwrap_or_else(|errors| panic!("{source}: {errors:?}"));
                let _ = check::program(&unit);
            } else {
                let errors = checked.unwrap_err();
                let start = source.rfind("provide").unwrap();
                let span = fipe::token::Span {
                    start,
                    end: start + "provide".len(),
                };
                assert_eq!(errors.len(), 1, "{source}: {errors:?}");
                assert!(
                    matches!(&errors[0], check::Error::Type(fipe::infer::Error {
                    span: actual, reason: fipe::infer::Reason::Limit { message },
                }) if *actual == span && message == "refuted entry against Integer -> U8"),
                    "the U8 obligation survives either read order: {errors:?}"
                );
            }
        }
    }
}
