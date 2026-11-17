//! Constructor feasibility preserves early exits and all reachable host calls.

use fipe::admission::{
    CheckedMachine, CheckedSession, Entry, Executable, Interface, Invocation,
    Limits, ProducerLimits, Profile, ProfileLimits, RunError, RunLimits,
    Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::Session,
    value::Value,
    vm::Machine,
};
use std::rc::Rc;

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "fs",
            "pub good: Integer -> Integer\npub echo: Integer -> Integer\npub failed: Integer -> Result<Integer, String>\npub ok: Integer -> Result<Integer, String>",
        )
        .unwrap();
    declarations
}

fn profile() -> Rc<Profile<'static, Vec<String>, Reply>> {
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let entries = ["good", "failed", "ok"]
        .into_iter()
        .map(|name| {
            let selector = interface
                .members()
                .iter()
                .position(|m| m.member.name == name)
                .unwrap();
            Entry::new(
                interface.provider(selector).unwrap(),
                Transport::Value,
                move |calls: &mut Vec<String>, call: Invocation<'_>| {
                    calls.push(name.into());
                    let value = if name == "good" {
                        call.arguments()[0].clone()
                    } else {
                        let fipe::ir::Type::Meaning { index, .. } =
                            call.result()
                        else {
                            panic!("Result reply");
                        };
                        Value::Record(Rc::new(fipe::value::Record {
                            meaning: *index,
                            constructor: usize::from(name == "failed"),
                            fields: vec![if name == "failed" {
                                Value::text("e")
                            } else {
                                Value::Int(1)
                            }],
                        }))
                    };
                    Reply::Value(Ok(value))
                },
            )
        })
        .collect();
    Rc::new(Profile::new(interface, entries, ProfileLimits::default()).unwrap())
}

fn script(text: &str) -> Executable {
    let report = Executable::check_script(
        text,
        "program",
        Vec::new(),
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{text}: {:?}",
        report.diagnostics()
    );
    report.into_executable().unwrap()
}

fn legacy(
    machine: &mut Machine,
    program: &fipe::mir::Program,
    calls: &mut Vec<String>,
) -> Outcome<Result<Value, fipe::vm::Fault>> {
    let mut outcome = machine.run(program);
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    {
        let name = program.tables.borrow().declarations[declaration]
            .label
            .clone();
        assert_eq!(name, "good");
        calls.push(name);
        outcome =
            machine.reply(program, Reply::Value(Ok(arguments[0].clone())));
    }
    outcome
}

fn checked(
    machine: &mut CheckedMachine<'_, Vec<String>, Reply>,
    code: &Executable,
    calls: &mut Vec<String>,
) -> Result<Outcome<Result<Value, fipe::vm::Fault>>, RunError> {
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine.dispatch(calls, limits)?.into_parts();
        outcome = machine.reply(&call, reply, limits)?;
    }
    Ok(outcome)
}

fn assert_equal(lines: &[&str], expected_calls: usize) {
    assert_equal_counts(lines, expected_calls, expected_calls);
}

fn assert_equal_counts(
    lines: &[&str],
    script_calls: usize,
    session_calls: usize,
) {
    let source = lines.join("\n");
    let code = script(&source);
    let ast = fipe::parse::parse(fipe::lex::lex(&source)).unwrap();
    let unit = check::check_at(
        &ast,
        &header(),
        &[],
        check::Options::default(),
        Some("program"),
    )
    .unwrap();
    let program = fipe::compile::compile(&unit);
    let mut actual_calls = Vec::new();
    let mut expected = Vec::new();
    let mut script_machine = CheckedMachine::new(profile(), Some(1_000_000));
    let mut script_old = Machine::new(Some(1_000_000));
    let outcome =
        checked(&mut script_machine, &code, &mut actual_calls).unwrap();
    assert_eq!(
        outcome,
        legacy(&mut script_old, &program, &mut expected),
        "{source}"
    );
    assert_eq!(actual_calls, expected, "{source}");
    assert_eq!(actual_calls.len(), script_calls, "{source}");
    assert_eq!(
        script_machine
            .lines()
            .iter()
            .map(|(_, value)| value)
            .collect::<Vec<_>>(),
        script_old
            .lines()
            .iter()
            .map(|(_, value)| value)
            .collect::<Vec<_>>()
    );

    let mut producer = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut ordinary = Session::new(header());
    let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
    let mut old = Machine::new(Some(1_000_000));
    actual_calls.clear();
    expected.clear();
    for line in lines {
        let Outcome::Done(report) = producer.line(line) else {
            panic!("no files")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{line}: {:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        let Outcome::Done(report) = ordinary.line(line) else {
            panic!("no files")
        };
        assert!(
            report.diagnostics.is_empty(),
            "{line}: {:?}",
            report.diagnostics
        );
        let program = fipe::compile::compile(report.unit.as_ref().unwrap());
        assert_eq!(
            checked(&mut machine, &code, &mut actual_calls).unwrap(),
            legacy(&mut old, &program, &mut expected),
            "{line}"
        );
        assert_eq!(actual_calls, expected, "{line}");
        assert_eq!(
            machine
                .lines()
                .iter()
                .map(|(_, value)| value)
                .collect::<Vec<_>>(),
            old.lines()
                .iter()
                .map(|(_, value)| value)
                .collect::<Vec<_>>()
        );
    }
    assert_eq!(actual_calls.len(), session_calls, "{source}");
}

fn assert_refusal(lines: &[&str], missing: bool) {
    let source = lines.join("\n");
    let code = script(&source);
    let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
    let mut calls = Vec::new();
    let matches = |error: &RunError| match error {
        RunError::MissingMember { .. } => missing,
        RunError::Incomplete { .. } => !missing,
        _ => false,
    };
    let result = checked(&mut machine, &code, &mut calls);
    assert!(result.as_ref().is_err_and(matches), "{source}: {result:?}");
    assert!(calls.is_empty());
    let mut producer = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
    let mut refused = false;
    for line in lines {
        let Outcome::Done(report) = producer.line(line) else {
            panic!("no files")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{line}: {:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        let before = calls.len();
        match checked(&mut machine, &code, &mut calls) {
            Err(error) if matches(&error) => {
                assert_eq!(calls.len(), before);
                refused = true;
                break;
            }
            Ok(_) => (),
            result => panic!("{line}: {result:?}"),
        }
    }
    assert!(refused, "{source}");
}

#[test]
fn failed_bindings_keep_the_original_outcome() {
    for (binding, pattern, tail) in [
        (
            "r: Result<Integer, String> = Err \"e\"",
            "Ok x = r",
            "x + 1",
        ),
        ("r: Result<(), String> = Err \"e\"", "Ok x = r", "x"),
        ("r: Result<Integer, String> = Ok 1", "Ok x = r", "x + 1"),
        ("r: Maybe<Integer> = Nothing", "Just x = r", "x + 1"),
        ("r: Maybe<Integer> = Just 1", "Just x = r", "x + 1"),
    ] {
        let chunk = format!("{binding}\n{pattern}\n{tail}");
        assert_equal(&[&chunk], 0);
    }
}

#[test]
fn unreachable_calls_do_not_require_host_bindings() {
    for (binding, pattern) in [
        ("r: Result<Integer, String> = Err \"e\"", "Ok x = r"),
        ("r: Maybe<Integer> = Nothing", "Just x = r"),
    ] {
        let chunk =
            format!("g = fs.good 0\n{binding}\n{pattern}\nfs.echo (x + 1)");
        assert_equal(&["use fs", &chunk], 1);
        let function =
            format!("f = () => {{ {binding}\n{pattern}\nfs.echo (x + 1) }}");
        assert_equal(&["use fs", &function, "g = fs.good 0", "f ()"], 1);
    }
}

#[test]
fn successful_bindings_require_the_continuations_host_calls() {
    for (binding, pattern) in [
        ("r: Result<Integer, String> = Ok 1", "Ok x = r"),
        ("r: Maybe<Integer> = Just 1", "Just x = r"),
    ] {
        let chunk =
            format!("g = fs.good 0\n{binding}\n{pattern}\nfs.echo (x + 1)");
        assert_refusal(&["use fs", &chunk], true);
    }
}

#[test]
fn failed_outcomes_keep_unchanged_fields_when_the_unused_type_changes() {
    for source in [
        "r: Result<(), String> = Err \"e\"\nOk x = r\n1",
        "r: Result<Integer, String> = Err \"e\"\nOk x = r",
        "r: Maybe<Integer> = Nothing\nJust x = r",
        "r: Maybe<Integer * Integer> = Nothing\nJust (a, b) = r\na + b",
    ] {
        assert_equal(&[source], 0);
    }
}

#[test]
fn plain_native_and_host_calls_preserve_a_known_constructor() {
    for middle in ["n = 1 + 2", "n = fs.good 1"] {
        let count = usize::from(middle.contains("good"));
        let failed = format!(
            "r: Result<Integer, String> = Err \"e\"\n{middle}\nOk x = r\nx + 1"
        );
        assert_equal(&["use fs", &failed], count);
        let failed = format!("r: Result<Integer, String> = Err \"e\"\n{middle}\nOk x = r\nfs.echo (x + 1)");
        assert_equal(&["use fs", &failed], count);
        let succeeds = format!("r: Result<Integer, String> = Ok 1\n{middle}\nOk x = r\nfs.echo (x + 1)");
        assert_refusal(&["use fs", &succeeds], true);
    }
}

#[test]
fn a_prior_session_value_selects_only_its_feasible_continuation() {
    for (binding, pattern) in [
        ("r: Result<Integer, String> = Err \"e\"", "Ok x = r"),
        ("r: Maybe<Integer> = Nothing", "Just x = r"),
    ] {
        let continuation = format!("{pattern}\nfs.echo (x + 1)");
        assert_equal(&["use fs", binding, &continuation], 0);
        // A later submission is a new run, independent of the earlier miss.
        assert_equal_counts(&["use fs", binding, pattern, "fs.good 3"], 0, 1);
    }
}

#[test]
fn a_host_replys_constructor_is_unknown_before_dispatch() {
    for member in ["failed", "ok"] {
        let continuation =
            format!("r = fs.{member} 1\nOk x = r\nfs.echo (x + 1)");
        assert_refusal(&["use fs", &continuation], true);
    }
}

#[test]
fn actual_input_failures_keep_their_input_error() {
    let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
    let callable = script("x => x + 1");
    assert!(matches!(
        machine.run_with_input(
            &callable,
            Value::text("wrong"),
            RunLimits::default()
        ),
        Err(RunError::InputMismatch { .. })
    ));
}

#[test]
fn joining_constructor_alternatives_keeps_both_continuations() {
    assert_refusal(&["use fs", "r: Result<Integer, String> = if (fs.good 1) == 1 { Err \"e\" } else { Ok 1 }\nOk x = r\nfs.echo (x + 1)"], true);
}

#[test]
fn failed_bindings_keep_their_error_payload_and_its_code() {
    assert_equal(
        &[
            "type Payload { n: Integer }",
            "r: Result<Integer, Payload> = Err (Payload 3)\nOk x = r\nx + 1",
        ],
        0,
    );
    for source in [
        "r: Result<Integer, Integer -> Integer> = Err (n => fs.echo n)\nOk x = r\nx + 1",
        "f = a n => fs.echo (a + n)\nr: Result<Integer, Integer -> Integer> = Err (f 3)\nOk x = r\nx + 1",
        "r: Result<Integer, Integer -> Integer> = Err (n => fs.echo n)\nr |! (f => f 1)",
    ] { assert_refusal(&["use fs", source], true); }
}

#[test]
fn a_pure_user_call_preserves_values_but_its_unknown_edge_keeps_host_obligations(
) {
    let source = "f = n => n + 1\nr: Result<Integer, String> = Err \"e\"\nn = f 1\nOk x = r\nx + 1";
    assert_equal(&[source], 0);
    assert_refusal(&["use fs", "f = n => n + 1\nr: Result<Integer, String> = Err \"e\"\nn = f 1\nOk x = r\nfs.echo (x + 1)"], true);
}

#[test]
fn marked_conversions_and_nested_bindings_keep_legacy_outcomes() {
    for lines in [
        vec![
            "take: Vec<U8> -> Integer = xs => len xs",
            "r: Result<String, String> = Ok \"abc\"",
            "r |: take",
        ],
        vec![
            "take: U8 -> Integer = n => n",
            "r: Result<String,String> = Ok \"7\"",
            "r |: take",
        ],
        vec!["Ok 1 |! (e => 3)"],
        vec![
            "take: Vec<U8> -> Integer = xs => len xs",
            "r: Result<String, String> = Err \"abc\"",
            "r |! take",
        ],
        vec![
            "take: Vec<U8> -> Integer = xs => len xs",
            "r: Result<String, String> = Ok \"abc\"",
            "r |: (x => take x)",
        ],
        vec!["r: Result<Integer, String> = Err \"e\"", "Ok x = r\nx + 1"],
        vec!["m: Maybe<Integer> = Nothing", "m |: (_ => fault \"no\")"],
        vec![
            "n: Maybe<Integer * Integer> = Nothing",
            "((Just (a, b))) = n\na + b",
        ],
        vec!["1 + 1", "m: Maybe<Integer> = Nothing", "[:e] = m\ne + 1"],
    ] {
        assert_equal(&lines, 0);
    }
}

#[test]
fn native_outcome_passthroughs_keep_data_arguments_complete() {
    let source = include_str!("../Documentation/dogfood/calc.fipe");
    let code = script(source);
    let ast = fipe::parse::parse(fipe::lex::lex(source)).unwrap();
    let unit = check::check_at(
        &ast,
        &header(),
        &[],
        check::Options::default(),
        Some("program"),
    )
    .unwrap();
    let program = fipe::compile::compile(&unit);
    let input = Value::text("1 + 2\na b\n");
    let expected = Machine::new(Some(1_000_000))
        .run_with_input(&program, input.clone())
        .unwrap();
    let actual = CheckedMachine::new(profile(), Some(1_000_000))
        .run_with_input(&code, input, RunLimits::default())
        .unwrap();
    assert_eq!(actual, expected);
}

#[test]
fn a_callers_global_write_keeps_a_later_callback_source_uncertain() {
    let interface =
        Interface::check(&header(), &[], Limits::default()).unwrap();
    let selector = interface
        .members()
        .iter()
        .position(|m| m.member.name == "good")
        .unwrap();
    let entry = Entry::new(
        interface.provider(selector).unwrap(),
        Transport::Value,
        |calls: &mut Vec<String>, _: Invocation<'_>| {
            let answer = Value::Int(i64::from(!calls.is_empty()));
            calls.push("good".into());
            Reply::Value(Ok(answer))
        },
    );
    let profile = Rc::new(
        Profile::new(interface, vec![entry], ProfileLimits::default()).unwrap(),
    );
    let mut machine = CheckedMachine::new(profile, Some(1_000_000));
    let mut producer = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let publish = |producer: &mut CheckedSession, source| {
        let Outcome::Done(report) = producer.line(source) else {
            panic!("no files");
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        report.into_executable().unwrap()
    };
    let mut calls = Vec::new();
    let noop = publish(
        &mut producer,
        "noop: () -> Result<Integer, String> = () => Ok 0\nnoop",
    );
    let Outcome::Done(Ok(noop)) =
        checked(&mut machine, &noop, &mut calls).unwrap()
    else {
        panic!("noop callable");
    };
    let writer = publish(&mut producer, "use fs\nn = fs.good 0\nr: Result<() -> Integer, String> = if n == 0 { Err \"e\" } else { Ok (() => fs.echo 9) }\nexecute: (() -> Result<Integer, String>) -> Result<Integer, String> = callback => callback ()\nexecute");
    let mut outcome = machine
        .run_with_input(&writer, noop, RunLimits::default())
        .unwrap();
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine
            .dispatch(&mut calls, RunLimits::default())
            .unwrap()
            .into_parts();
        outcome = machine.reply(&call, reply, RunLimits::default()).unwrap();
    }
    assert_eq!(calls.len(), 1);
    let reader = publish(
        &mut producer,
        "reader = () => {\nOk callback = r\ncallback ()\n}\nreader",
    );
    let Outcome::Done(Ok(reader)) =
        checked(&mut machine, &reader, &mut calls).unwrap()
    else {
        panic!("reader callable");
    };
    // Re-entering the writer stores Ok before the supplied reader runs;
    // its old Err slot cannot prove the reader's successful path impossible.
    let result = machine.run_with_input(&writer, reader, RunLimits::default());
    assert!(
        matches!(
            result,
            Err(RunError::MissingMember { .. }
                | RunError::Incomplete { .. }
                | RunError::ValueProof { .. })
        ),
        "{result:?}"
    );
    assert_eq!(calls.len(), 1);
}

#[test]
fn callable_outcomes_survive_type_changing_copies_and_later_matches() {
    let matched = "q | {\n    [:v] => 0,\n    [!e] => e 1,\n}";
    assert_equal(
        &[
            "use fs",
            "r: Result<Integer, Integer -> Integer> = Err (n => fs.good n)",
            "q = r |: (v => \"s\")",
            matched,
        ],
        1,
    );
    assert_equal(&[
        "use fs",
        "g: Result<Integer, Integer -> Integer> -> Result<String, Integer -> Integer> = r => {\nOk x = r\n\"s\"\n}",
        "q = g (Ok 1)",
        matched,
    ], 0);
}

#[test]
#[allow(
    clippy::too_many_lines,
    reason = "paired input and session regression matrix"
)]
fn input_callable_outcomes_keep_legacy_results_through_copies() {
    let ty = "Result<Integer, Integer -> Integer>";
    let matched = " | {\n    [:v] => 0,\n    [!e] => e 1,\n}";
    let lift = format!("g: {ty} -> Result<String, Integer -> Integer> = r => {{\nOk x = r\n\"s\"\n}}");
    let host = format!("r: {ty} = Err (n => fs.good n)\nr");
    let pure = format!("r: {ty} = Err (n => n + 1)\nr");
    let cases = [
        (host.clone(), format!("{lift}\nf: {ty} -> Integer = r => (g r){matched}\nf")),
        (pure, format!("{lift}\nf: {ty} -> Integer = r => (g r){matched}\nf")),
        ("r: Result<Integer, String> = Err \"e\"\nr".into(), "g: Result<Integer, String> -> Result<String, String> = r => {\nOk x = r\n\"s\"\n}\nf: Result<Integer, String> -> Integer = r => (g r) | {\n    [:v] => 0,\n    [!e] => 1,\n}\nf".into()),
        (host.clone(), format!("{lift}\nf: {ty} -> Integer = r => (g r) | {{\n    [:v] => 0,\n    [!e] => 1,\n}}\nf")),
        (host.clone(), format!("g: {ty} -> Result<String, Integer -> Integer> = r => r |: (v => \"s\")\nf: {ty} -> Integer = r => (g r){matched}\nf")),
        (format!("r: {ty} = Ok 1\nr"), format!("{lift}\nf: {ty} -> Integer = r => (g r){matched}\nf")),
        (host.clone(), format!("f: {ty} -> Integer = r => (r |: (v => \"s\")){matched}\nf")),
        (host.clone(), format!("f: {ty} -> Result<String, Integer -> Integer> = r => {{\nOk x = r\n\"s\"\n}}\nf")),
        (host.clone(), format!("g2: {ty} -> {ty} = r => {{\nOk x = r\nx + 1\n}}\nf: {ty} -> Integer = r => (g2 r){matched}\nf")),
        (host, format!("f: {ty} -> Integer = r => r{matched}\nf")),
    ];
    for (make, consume) in cases {
        let limits = RunLimits::default();
        let mut producer = CheckedSession::new(
            header(),
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .unwrap();
        let mut ordinary = Session::new(header());
        let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
        let mut old = Machine::new(Some(1_000_000));
        let mut actual_calls = Vec::new();
        let mut expected_calls = Vec::new();
        let mut input = None;
        let mut old_input = None;
        for (index, text) in ["use fs", make.as_str(), consume.as_str()]
            .into_iter()
            .enumerate()
        {
            let Outcome::Done(report) = producer.line(text) else {
                panic!("no files")
            };
            let report = report.unwrap();
            assert!(
                report.diagnostics().is_empty(),
                "{text}: {:?}",
                report.diagnostics()
            );
            let code = report.into_executable().unwrap();
            let Outcome::Done(report) = ordinary.line(text) else {
                panic!("no files")
            };
            assert!(
                report.diagnostics.is_empty(),
                "{text}: {:?}",
                report.diagnostics
            );
            let program = fipe::compile::compile(&report.unit.unwrap());
            let mut actual = if index == 2 {
                machine
                    .run_with_input(&code, input.take().unwrap(), limits)
                    .unwrap()
            } else {
                machine.run(&code, limits).unwrap()
            };
            while let Outcome::Request(_) = actual {
                let (call, reply) = machine
                    .dispatch(&mut actual_calls, limits)
                    .unwrap()
                    .into_parts();
                actual = machine.reply(&call, reply, limits).unwrap();
            }
            let mut expected = if index == 2 {
                old.run_with_input(&program, old_input.take().unwrap())
                    .unwrap()
            } else {
                old.run(&program)
            };
            while let Outcome::Request(Request::Call {
                declaration,
                arguments,
                ..
            }) = expected
            {
                let name = program.tables.borrow().declarations[declaration]
                    .label
                    .clone();
                assert_eq!(name, "good");
                expected_calls.push(name);
                expected =
                    old.reply(&program, Reply::Value(Ok(arguments[0].clone())));
            }
            assert_eq!(actual, expected, "{text}");
            assert_eq!(actual_calls, expected_calls, "{text}");
            if index == 1 {
                let Outcome::Done(Ok(value)) = actual else {
                    panic!("input value")
                };
                let Outcome::Done(Ok(old_value)) = expected else {
                    panic!("legacy input value")
                };
                input = Some(value);
                old_input = Some(old_value);
            }
        }
    }
}

#[test]
fn declared_capture_and_record_field_types_do_not_select_a_constructor() {
    assert_refusal(&[
        "use fs",
        "mk: Result<Integer, String> -> () -> Result<Integer, String> = r => { () => {\ns = r\nOk x = s\nfs.echo (x + 1)\n} }\nk: Result<Integer, String> = Ok 1\n(mk k) ()",
    ], true);
    assert_refusal(&[
        "use fs",
        "type P { r: Result<Integer, String> }\np = P (Ok 1)\nOk x = p.r\nfs.echo (x + 1)",
    ], true);
}

#[test]
fn callbacks_keep_a_later_global_constructor_uncertain() {
    assert_refusal(&[
        "use fs",
        "r: Result<Integer, String> = Err \"e\"\nys = [1, 2] | map (n => n + 1)\nOk x = r\nfs.echo (x + 1)",
    ], true);
}

#[test]
fn impossible_returned_closures_keep_their_edges_and_returns_filtered() {
    assert_equal(&[
        "use fs",
        "r: Result<Integer, String> = Err \"e\"\nOk x = r\n(n => fs.echo (n + x))",
    ], 0);
    assert_equal(&[
        "use fs",
        "g = () => {\nr: Result<Integer, String> = Err \"e\"\nOk x = r\n(n => fs.echo (n + x))\n}\nh = g ()\nh | {\n    [:k] => 0,\n    [!e] => 1,\n}",
    ], 0);
}
