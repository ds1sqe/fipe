//! Whole-run re-proofs preserve the constructor facts that admitted the run.
use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Entry, Executable,
    Invocation, Limits, ProducerLimits, Profile, ProfileLimits, RunError,
    RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::Session,
    vm::Machine,
};
use std::rc::Rc;

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("fs", "pub good: Integer -> Integer\npub echo: Integer -> Integer\npub keepr: Result<Integer, Integer -> Integer> -> Result<Integer, Integer -> Integer>\npub boxed: (Integer -> Integer) -> Integer").unwrap();
    declarations
}

fn profile() -> Rc<Profile<'static, Vec<String>, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let entries = ["good", "keepr", "boxed"]
        .into_iter()
        .map(|name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|m| m.member.name == name)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                if name == "boxed" {
                    Transport::Scalar
                } else {
                    Transport::Value
                },
                move |calls: &mut Vec<String>, call: Invocation<'_>| {
                    calls.push(name.into());
                    assert_ne!(
                        name, "boxed",
                        "the skipped call must never run"
                    );
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

fn line(session: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = session.line(text) else {
        panic!("no files")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

fn session() -> CheckedSession {
    CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

const INCOMPLETE: &str = "type B<T>: Add & Zero { n: Integer }\nimpl B<a>: Add { add = other self => self }\nimpl B<a>: Zero { zero = B 0 }\nv: B<Integer> = [B x, B 2] | sum\nv.n";
const TAILS: [&str; 3] =
    ["fs.echo (x + 1)", "fs.boxed (n => n + x)", INCOMPLETE];

fn reprove(tail: &str, callable: bool, chunk: bool) {
    let limits = RunLimits::default();
    let mut producer = session();
    let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
    let mut old_session = Session::new(header());
    let mut old = Machine::new(Some(1_000_000));
    let mut calls = Vec::new();
    let mut expected_calls = Vec::new();
    let start = if callable {
        "q = fs.keepr (Err (n => n + 1))"
    } else {
        "g = fs.good 0"
    };
    let binding = "r: Result<Integer, String> = Err \"e\"";
    let body = format!("{start}\nOk x = r\n{tail}");
    let lines = if chunk {
        vec!["use fs".to_string(), format!("{binding}\n{body}")]
    } else {
        vec!["use fs".to_string(), binding.to_string(), body]
    };
    for text in lines {
        let code = line(&mut producer, &text);
        let mut actual = machine.run(&code, limits).unwrap();
        while let Outcome::Request(_) = actual {
            if !callable {
                machine.replace_profile(profile(), limits).unwrap();
            }
            let (call, reply) =
                machine.dispatch(&mut calls, limits).unwrap().into_parts();
            // The callable reply forces a whole-run proof after the handler.
            actual = machine.reply(&call, reply, limits).unwrap();
        }
        let Outcome::Done(report) = old_session.line(&text) else {
            panic!("no files")
        };
        assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
        let program = fipe::check::program(&report.unit.unwrap());
        let mut expected = old.run(&program);
        while let Outcome::Request(Request::Call {
            declaration,
            arguments,
            ..
        }) = expected
        {
            let name = program.tables.borrow().declarations[declaration]
                .label
                .clone();
            assert!(matches!(name.as_str(), "keepr" | "good"), "{name}");
            expected_calls.push(name);
            expected =
                old.reply(&program, Reply::Value(Ok(arguments[0].clone())));
        }
        assert_eq!(actual, expected, "{text}");
        assert_eq!(calls, expected_calls, "{text}");
        assert_eq!(machine.lines(), old.lines());
    }
    assert_eq!(calls, [if callable { "keepr" } else { "good" }]);
}

#[test]
fn callable_replies_keep_the_runs_initial_constructor_facts() {
    for tail in TAILS {
        for chunk in [false, true] {
            reprove(tail, true, chunk);
        }
    }
}

#[test]
fn paused_profile_replacement_keeps_the_runs_initial_constructor_facts() {
    for tail in TAILS {
        for chunk in [false, true] {
            reprove(tail, false, chunk);
        }
    }
}

#[test]
fn reachable_twins_refuse_before_the_first_effect() {
    let limits = RunLimits::default();
    for (index, tail) in TAILS.into_iter().enumerate() {
        let mut producer = session();
        let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
        for text in ["use fs", "r: Result<Integer, String> = Ok 1"] {
            let code = line(&mut producer, text);
            assert!(matches!(
                machine.run(&code, limits),
                Ok(Outcome::Done(Ok(_)))
            ));
        }
        let code =
            line(&mut producer, &format!("g = fs.good 0\nOk x = r\n{tail}"));
        let result = machine.begin(&code, limits);
        assert!(
            match index {
                0 => matches!(result, Err(RunError::MissingMember { .. })),
                1 =>
                    matches!(result, Err(RunError::UnsupportedTransport { .. })),
                2 => matches!(result, Err(RunError::Incomplete { .. })),
                _ => unreachable!(),
            },
            "{tail}: {result:?}"
        );
    }
}

fn counting_reply(
    name: &str,
    argument: &fipe::value::Value,
    calls: &mut Vec<String>,
) -> Reply {
    let value = if name == "good" {
        fipe::value::Value::Int(
            i64::try_from(calls.iter().filter(|name| *name == "good").count())
                .unwrap(),
        )
    } else {
        argument.clone()
    };
    calls.push(name.into());
    Reply::Value(Ok(value))
}

#[test]
fn later_runs_and_profile_reloads_collect_fresh_entry_facts() {
    let limits = RunLimits::default();
    let reload = || {
        let checked_declarations =
            CheckedDeclarations::check(&header(), &[], Limits::default())
                .unwrap();
        let entries = ["good", "keepr", "echo"]
            .into_iter()
            .map(|name| {
                let selector = checked_declarations
                    .members()
                    .iter()
                    .position(|m| m.member.name == name)
                    .unwrap();
                Entry::new(
                    checked_declarations.declaration(selector).unwrap(),
                    Transport::Value,
                    move |calls: &mut Vec<String>, call: Invocation<'_>| {
                        counting_reply(name, &call.arguments()[0], calls)
                    },
                )
            })
            .collect();
        Rc::new(
            Profile::new(
                checked_declarations,
                entries,
                ProfileLimits::default(),
            )
            .unwrap(),
        )
    };
    let mut producer = session();
    let writer = line(&mut producer, "use fs\nn = fs.good 0\nr: Result<Integer, String> = if n == 0 { Err \"e\" } else { Ok 1 }");
    let reader = line(
        &mut producer,
        "q = fs.keepr (Err (n => n + 1))\nOk x = r\nfs.echo (x + 1)",
    );
    let mut old_session = Session::new(header());
    let programs = [
        "use fs\nn = fs.good 0\nr: Result<Integer, String> = if n == 0 { Err \"e\" } else { Ok 1 }",
        "q = fs.keepr (Err (n => n + 1))\nOk x = r\nfs.echo (x + 1)",
    ].map(|source| {
        let Outcome::Done(report) = old_session.line(source) else { panic!("no files") };
        assert!(report.diagnostics.is_empty());
        fipe::check::program(&report.unit.unwrap())
    });
    let mut old = Machine::new(Some(1_000_000));
    let mut expected_calls: Vec<String> = Vec::new();
    let mut machine = CheckedMachine::new(reload(), Some(1_000_000));
    let mut calls = Vec::new();
    for second in [false, true] {
        // Re-running the same writer overwrites the same original global slot.
        for (index, (code, program)) in
            [&writer, &reader].into_iter().zip(&programs).enumerate()
        {
            let mut result = machine.run(code, limits).unwrap();
            while let Outcome::Request(_) = result {
                let (call, reply) =
                    machine.dispatch(&mut calls, limits).unwrap().into_parts();
                result = machine.reply(&call, reply, limits).unwrap();
            }
            let mut expected = old.run(program);
            while let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = expected
            {
                let name = program.tables.borrow().declarations[declaration]
                    .label
                    .clone();
                let reply =
                    counting_reply(&name, &arguments[0], &mut expected_calls);
                expected = old.reply(program, reply);
            }
            assert_eq!(result, expected);
            assert_eq!(calls, expected_calls);
            assert_eq!(machine.lines(), old.lines());
            if index == 1 {
                assert!(matches!(result, Outcome::Done(Ok(_))));
                assert_eq!(
                    calls.iter().filter(|name| *name == "echo").count(),
                    usize::from(second)
                );
            }
        }
        machine.replace_profile(reload(), limits).unwrap();
    }
    assert_eq!(calls, ["good", "keepr", "good", "keepr", "echo"]);
}
