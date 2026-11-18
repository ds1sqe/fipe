//! Ordinary roots prove written bodies without acquiring main's privileges.
use fipe::{
    admission::{
        CheckedMachine, CheckedSession, Entry, Executable, Interface,
        Invocation, Limits, ProducerLimits, Profile, ProfileLimits, RunError,
        RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::Session,
    value::Value,
    vm::Machine,
};
use std::rc::Rc;

type Calls = Vec<(String, Vec<Value>)>;

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "host",
            "pub good: Integer -> Integer\npub sentinel: Integer -> Integer",
        )
        .unwrap();
    declarations
}

fn profile(good: bool) -> Rc<Profile<'static, Calls, Reply>> {
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let entries = interface
        .members()
        .iter()
        .enumerate()
        .filter(|(_, member)| good && member.member.name == "good")
        .map(|(index, _)| {
            Entry::new(
                interface.provider(index).unwrap(),
                Transport::Value,
                |calls: &mut Calls, call: Invocation<'_>| {
                    calls.push(("good".into(), call.arguments().to_vec()));
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

fn code(source: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(Ok(report)) = source.line(text) else {
        panic!("line")
    };
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

fn checked(
    entries: &[&str],
    script: bool,
    good: bool,
) -> Result<(Value, Calls, u64), RunError> {
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(good), None);
    let mut calls = Vec::new();
    let joined = entries.join("\n");
    let entries = if script {
        vec![joined.as_str()]
    } else {
        entries.to_vec()
    };
    let mut last = Value::Unit;
    for text in entries {
        let code = if script {
            Executable::check_script(
                text,
                "root",
                Vec::new(),
                &header(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap()
            .into_executable()
            .unwrap()
        } else {
            code(&mut source, text)
        };
        let before = machine.charged();
        let mut outcome = match machine.run(&code, RunLimits::default()) {
            Ok(outcome) => outcome,
            Err(error) => {
                assert_eq!(machine.charged(), before);
                assert!(calls.is_empty(), "refused before every Host call");
                assert!(machine
                    .dispatch(&mut calls, RunLimits::default())
                    .is_err());
                return Err(error);
            }
        };
        while let Outcome::Request(_) = outcome {
            let (call, reply) = machine
                .dispatch(&mut calls, RunLimits::default())
                .unwrap()
                .into_parts();
            outcome =
                machine.reply(&call, reply, RunLimits::default()).unwrap();
        }
        let Outcome::Done(Ok(value)) = outcome else {
            panic!("{text}: {outcome:?}")
        };
        last = value;
    }
    Ok((last, calls, machine.charged()))
}

fn ordinary(entries: &[&str], script: bool) -> (Value, Calls, u64) {
    let mut source = Session::new(header());
    let mut machine = Machine::new(None);
    let mut calls = Vec::new();
    let joined = entries.join("\n");
    let entries = if script {
        vec![joined.as_str()]
    } else {
        entries.to_vec()
    };
    let mut last = Value::Unit;
    for text in entries {
        let program = if script {
            let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
            let unit =
                check::check(&ast, &header(), &[], check::Options::default())
                    .unwrap();
            fipe::compile::compile(&unit)
        } else {
            let Outcome::Done(report) = source.line(text) else {
                panic!("line")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            fipe::compile::compile(report.unit.as_ref().unwrap())
        };
        let mut outcome = machine.run(&program);
        while let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = outcome
        {
            let label = machine.program().unwrap().tables.borrow().declarations
                [declaration]
                .label
                .clone();
            assert_ne!(label, "sentinel", "unbound sentinel reached");
            let answer = arguments[0].clone();
            calls.push((label, arguments));
            outcome = machine.reply(&program, Reply::Value(Ok(answer)));
        }
        let Outcome::Done(Ok(value)) = outcome else {
            panic!("{text}: {outcome:?}")
        };
        last = value;
    }
    (last, calls, machine.charged())
}

#[test]
fn stored_collection_roots_prove_each_host_call_before_running() {
    for (claim, ty, expression, member, initial, constructor) in [
        ("Show", "String", "(P 1).show", "show = self => show (if False { host.sentinel 0 } else { host.good self.n })", "\"\"", None),
        ("Eq", "Bool", "(P 1) == (P 2)", "eq = other self => (if False { host.sentinel 0 } else { host.good self.n }) == 1", "True", Some(0)),
        ("Ord", "Ordering", "(P 1).cmp (P 2)", "cmp = other self => if (if False { host.sentinel 0 } else { host.good self.n }) == 1 { Equal } else { Less }", "Less", Some(1)),
    ] {
        let declaration = format!("type P: {claim} {{ n: Integer }}");
        let callable = format!("g: () -> {ty} = u => {expression}");
        let implementation = format!("impl P: {claim} {{ {member} }}");
        let fold = format!("fs.fold {initial} (s f => f ())");
        let entries = ["use host", &declaration, &callable, "fs = [g, g]", &implementation, &fold];
        for script in [false, true] {
            let (expected, calls, fuel) = ordinary(&entries, script);
            let (actual, proved_calls, proved_fuel) = checked(&entries, script, true).unwrap();
            if let Some(constructor) = constructor {
                for value in [&expected, &actual] {
                    assert!(matches!(value, Value::Record(record) if record.constructor == constructor && record.fields.is_empty()));
                }
            } else {
                assert_eq!(actual, expected);
                assert_eq!(actual, Value::text("1"));
            }
            assert_eq!(calls, vec![("good".into(), vec![Value::Int(1)]); 2]);
            assert_eq!(proved_calls, calls);
            assert_eq!(proved_fuel, fuel);
            assert!(matches!(checked(&entries, script, false), Err(RunError::MissingMember { .. })));
        }
    }
}

#[test]
fn retained_collection_roots_with_missing_or_unfollowed_code_still_refuse() {
    for (declaration, callable, implementation) in [
        (
            "type P: Show { n: Integer }",
            "g: () -> String = u => (P 1).show",
            "impl P: Show { show = self => show (host.sentinel self.n) }",
        ),
        // A packed claim field is unsuitable for a data-only written walk.
        (
            "type P: Show { item: Show }",
            "g: () -> String = u => (P 1).show",
            "impl P: Show { show = self => self.item.show }",
        ),
    ] {
        let entries = [
            "use host",
            declaration,
            callable,
            "fs = [g, g]",
            implementation,
            "fs.fold \"\" (s f => f ())",
        ];
        let error = checked(&entries, false, true).unwrap_err();
        assert!(
            matches!(
                error,
                RunError::MissingMember { .. } | RunError::Incomplete { .. }
            ),
            "{error:?}"
        );
    }
}

#[test]
fn retained_root_with_an_unknown_callable_argument_stays_incomplete() {
    let entries = [
        "use host",
        "g: (Integer -> Integer) -> Integer = f => f 1",
        "fs = [g, g]",
        "fs.fold 0 (s f => f (n => host.good n))",
    ];
    assert!(matches!(
        checked(&entries, false, true),
        Err(RunError::Incomplete { .. })
    ));
}

#[test]
fn retained_root_cannot_follow_a_callable_hidden_in_a_native_result() {
    let entries = [
        "use host",
        "g: Integer -> Integer = n => host.good n",
        "fs = [g, g]",
        "fs | enumerate | map ((i, f) => f 1) | sum",
    ];
    assert!(matches!(
        checked(&entries, false, true),
        Err(RunError::Incomplete { .. })
    ));
}

#[test]
fn runtime_supplied_input_roots_prove_their_written_calls() {
    for good in [false, true] {
        for invoke in [false, true] {
            let mut source = CheckedSession::new(
                header(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap();
            let mut machine = CheckedMachine::new(profile(good), None);
            let first = code(&mut source, "use host\ntype P: Show { n: Integer }\nimpl P: Show { show = self => show (if False { host.sentinel 0 } else { host.good self.n }) }\nf: Integer -> String = n => show (P n)\nf");
            let Ok(Outcome::Done(Ok(callback))) =
                machine.run(&first, RunLimits::default())
            else {
                panic!("callback is returned without being called")
            };
            let second = code(
                &mut source,
                if invoke {
                    "apply: (Integer -> String) -> String = f => f 7\napply"
                } else {
                    "ignore: (Integer -> String) -> String = _ => \"unused\"\nignore"
                },
            );
            // No input has arrived: preparing and running the function alone
            // cannot predict the body the host will supply to its parameter.
            assert!(matches!(
                machine.run(&second, RunLimits::default()),
                Ok(Outcome::Done(Ok(Value::Function(_))))
            ));
            let before = machine.charged();
            let outcome =
                machine.run_with_input(&second, callback, RunLimits::default());
            let mut calls = Vec::new();
            if !good {
                assert!(
                    matches!(outcome, Err(RunError::MissingMember { .. })),
                    "{outcome:?}"
                );
                assert_eq!(machine.charged(), before);
                assert!(machine
                    .dispatch(&mut calls, RunLimits::default())
                    .is_err());
                assert!(calls.is_empty());
                continue;
            }
            let mut outcome = outcome.unwrap();
            while let Outcome::Request(_) = outcome {
                let (call, reply) = machine
                    .dispatch(&mut calls, RunLimits::default())
                    .unwrap()
                    .into_parts();
                outcome =
                    machine.reply(&call, reply, RunLimits::default()).unwrap();
            }
            assert_eq!(
                outcome,
                Outcome::Done(Ok(Value::text(if invoke {
                    "7"
                } else {
                    "unused"
                })))
            );
            assert_eq!(
                calls,
                if invoke {
                    vec![("good".into(), vec![Value::Int(7)])]
                } else {
                    Vec::new()
                }
            );
        }
    }
}

#[test]
fn callable_root_cannot_masquerade_as_plain_data() {
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(true), None);
    let first = code(&mut source, "f: Integer -> Integer = n => n\nf");
    let Ok(Outcome::Done(Ok(callback))) =
        machine.run(&first, RunLimits::default())
    else {
        panic!("callback")
    };
    let second = code(&mut source, "take: Integer -> Integer = n => n\ntake");
    let before = machine.charged();
    assert!(matches!(
        machine.run_with_input(&second, callback, RunLimits::default()),
        Err(RunError::InputMismatch { .. })
    ));
    assert_eq!(machine.charged(), before);
    assert!(machine
        .dispatch(&mut Vec::new(), RunLimits::default())
        .is_err());
}

#[test]
fn root_captured_before_withdrawal_cannot_enter_retired_code() {
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(true), None);
    let Outcome::Done(Ok(report)) =
        source.line("use host\nf: Integer -> Integer = n => host.good n\nf")
    else {
        panic!("root")
    };
    let accepted = report.accepted().unwrap().clone();
    assert!(matches!(
        machine.run(report.executable().unwrap(), RunLimits::default()),
        Ok(Outcome::Done(Ok(Value::Function(_))))
    ));
    let root = machine.retain_result().unwrap();
    let withdrawn = source.withdraw(&accepted).unwrap().unwrap();
    machine.withdraw(&withdrawn).unwrap();
    let before = machine.charged();
    assert!(matches!(
        machine.run_root(&root, Some(Value::Int(7)), RunLimits::default()),
        Err(RunError::StaleContext { .. })
    ));
    assert_eq!(machine.charged(), before);
    assert!(machine
        .dispatch(&mut Vec::new(), RunLimits::default())
        .is_err());
}
