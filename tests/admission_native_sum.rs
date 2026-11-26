//! Native preservation and written sums equal the legacy machine in script
//! and incremental sessions; unbound rows refuse before a handler runs.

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
            "pub good: Integer -> Integer\npub echo: Integer -> Integer",
        )
        .unwrap();
    declarations
}

fn profile() -> Rc<Profile<'static, Vec<String>, Reply>> {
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
        |calls: &mut Vec<String>, call: Invocation<'_>| {
            calls.push("good".into());
            Reply::Value(Ok(call.arguments()[0].clone()))
        },
    );
    Rc::new(
        Profile::new(interface, vec![entry], ProfileLimits::default()).unwrap(),
    )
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
    let outcome = checked(
        &mut CheckedMachine::new(profile(), Some(1_000_000)),
        &code,
        &mut actual_calls,
    )
    .unwrap();
    assert_eq!(
        outcome,
        legacy(&mut Machine::new(Some(1_000_000)), &program, &mut expected),
        "{source}"
    );
    assert_eq!(actual_calls, expected, "{source}");
    assert_eq!(actual_calls.len(), expected_calls, "{source}");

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
    }
    assert_eq!(actual_calls.len(), expected_calls, "{source}");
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
    let begun = machine.begin(&code, RunLimits::default());
    assert!(begun.as_ref().is_err_and(matches), "{source}: {begun:?}");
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
fn plain_native_calls_preserve_a_stored_closure_in_both_modes() {
    for (body, calls) in [("a + x", 1), ("fs.good (a + x)", 3)] {
        let maker = format!("mk = a => {{ x => {body} }}");
        for binding in ["f = mk 2", "f: Integer -> Integer = mk 2"] {
            assert_equal(
                &["use fs", "g = fs.good 1", &maker, binding, "(f 1) + (f 2)"],
                calls,
            );
        }
    }
    assert_refusal(
        &[
            "use fs",
            "g = fs.good 1",
            "mk = a => { x => fs.echo (a + x) }",
            "f: Integer -> Integer = mk 2",
            "(f 1) + (f 2)",
        ],
        true,
    );
}

const TYPE: &str = "type V: Add & Zero { n: Integer }";
const ADD: &str = "impl V: Add { add = other self => V (self.n + other.n) }";
const ZERO: &str = "impl V: Zero { zero = V 0 }";

#[test]
fn written_sums_follow_zero_and_add_in_both_modes() {
    for values in ["[]", "[V 2]", "[V 2, V 3, V 4]"] {
        let tail = format!("v: V = {values} | sum\nv.n");
        assert_equal(&["use fs", TYPE, ADD, ZERO, &tail], 0);
    }
    for (add, zero, calls) in [
        (ADD, "impl V: Zero { zero = V (fs.good (len (show 12))) }", 1),
        ("impl V: Add { add = other self => V (fs.good (len (show (self.n + other.n)))) }", ZERO, 2),
    ] {
        let tail = if calls == 1 { "v: V = [] | sum\nv.n" } else { "v: V = [V 2, V 3, V 4] | sum\nv.n" };
        assert_equal(&["use fs", TYPE, add, zero, tail], calls);
    }
}

#[test]
fn written_sum_rows_follow_captured_helpers_and_refuse_local_entries() {
    for tail in ["v: V = [] | sum\nv.n", "v: V = [V 2, V 3] | sum\nv.n"] {
        assert_equal(&[
            "use fs", TYPE,
            "mk = seed => { x => seed + x }",
            "adjust = mk 2",
            "impl V: Add { add = other self => V (fs.good (adjust (self.n + other.n))) }",
            "impl V: Zero { zero = V (fs.good (adjust 0)) }", tail,
        ], 1);
    }
    assert_refusal(
        &[
            "use fs",
            TYPE,
            ADD,
            "type Pos: Integer where self > 0",
            "impl V: Zero { zero = { n: Pos = fs.good 1\nV n } }",
            "g = fs.good 1",
            "v: V = [] | sum\nv.n",
        ],
        false,
    );
}

#[test]
fn written_sum_rows_reach_unbound_members_before_any_effect() {
    for (add, zero) in [
        (ADD, "impl V: Zero { zero = V (fs.echo 1) }"),
        ("impl V: Add { add = other self => V (fs.echo (self.n + other.n)) }", ZERO),
    ] {
        for tail in ["v: V = [] | sum\nv.n", "v: V = [V 2, V 3] | sum\nv.n"] {
            assert_refusal(&["use fs", TYPE, add, zero, "g = fs.good 1", tail], true);
        }
    }
}

#[test]
fn generic_and_code_bearing_sum_rows_stay_incomplete() {
    for tail in [
        "v: B<Integer> = [] | sum",
        "v: B<Integer> = [B 2, B 3] | sum",
    ] {
        assert_refusal(
            &[
                "use fs",
                "type B<T>: Add & Zero { n: Integer }",
                "impl B<a>: Add { add = other self => self }",
                "impl B<a>: Zero { zero = B 0 }",
                "g = fs.good 1",
                tail,
            ],
            false,
        );
    }
    for tail in ["v: C = [] | sum", "v: C = [C (x => x), C (x => x)] | sum"] {
        assert_refusal(
            &[
                "use fs",
                "type C: Add & Zero { f: Integer -> Integer }",
                "impl C: Add { add = other self => self }",
                "impl C: Zero { zero = C (x => x) }",
                "g = fs.good 1",
                tail,
            ],
            false,
        );
    }
}

#[test]
fn missing_rows_and_quota_refusals_preserve_an_owed_call() {
    let limits = RunLimits::default();
    for text in [
        "use fs\nmk = a => { x => fs.echo (a + x) }\nf: Integer -> Integer = mk 2\n(f 1) + (f 2)".to_string(),
        format!("use fs\n{TYPE}\n{ADD}\nimpl V: Zero {{ zero = V (fs.echo 1) }}\nv: V = [] | sum\nv.n"),
    ] {
        let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
        let Outcome::Request(request) = machine.run(&script("use fs\nfs.good 7"), limits).unwrap() else { panic!("owed good") };
        let code = script(&text);
        for limits in [RunLimits { work: 0, ..limits }, limits] {
            let refused = machine.begin(&code, limits);
            assert!(matches!(refused, Err(RunError::MissingMember { .. } | RunError::LimitExceeded { .. })), "{text}: {refused:?}");
        }
        assert!(matches!(machine.next_stop(limits), Ok(fipe::vm::Stop::Request(again)) if again == request));
        let mut calls = Vec::new();
        let (call, reply) = machine.dispatch(&mut calls, limits).unwrap().into_parts();
        assert_eq!(calls, ["good"]);
        assert_eq!(machine.reply(&call, reply, limits).unwrap(), Outcome::Done(Ok(Value::Int(7))));
    }
}

#[test]
fn a_written_sort_key_preserves_a_global_read_after_it() {
    // The sort entered K's written `cmp` row, which writes no global.
    assert_equal(&["use fs", "type K: Ord { n: Integer }\nimpl K: Ord { cmp = other self => if self.n < other.n { Less } else { Greater } }\ntype W: Ord { inner: K }\nstep: (Integer -> Integer) -> Integer -> (Integer -> Integer) = acc item => acc\nxs: Vec<Integer> = [3, 1, 2]\nf: Integer -> Integer = xs | fold (x => x + 10) step\nsorted: Vec<Integer> = xs | sort --by (x => W (K x))\n(sorted | len) + (f 2)"], 0);
}

#[test]
fn sum_over_a_written_items_collection_is_refused_before_any_effect() {
    // Prelude `sum` does not walk a written `Items` claim: a located check
    // error, so neither the script nor the session line has code to run.
    fn refused(diagnostics: &[impl std::fmt::Debug]) -> bool {
        format!("{diagnostics:?}").contains("not walked by `sum`")
    }
    let lines = [
        "use fs",
        TYPE,
        ADD,
        ZERO,
        "type Bag: Items<V> { value: V }",
        "impl Bag: Items<V> { fold = seed f self => f seed (V (fs.echo self.value.n)) }",
        "g = fs.good 1",
        "b = Bag (V 2)",
        "v: V = b | sum",
    ];
    let report = Executable::check_script(
        &lines.join("\n"),
        "program",
        Vec::new(),
        &header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(refused(report.diagnostics()), "{:?}", report.diagnostics());
    assert!(report.into_executable().is_none());
    let mut producer = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(), Some(1_000_000));
    let mut calls = Vec::new();
    let (last, before) = lines.split_last().unwrap();
    for line in before {
        let Outcome::Done(report) = producer.line(line) else {
            panic!("no files")
        };
        let code = report.unwrap().into_executable().unwrap();
        let outcome = checked(&mut machine, &code, &mut calls).unwrap();
        assert!(
            matches!(outcome, Outcome::Done(Ok(_))),
            "{line}: {outcome:?}"
        );
    }
    assert_eq!(calls, ["good"]);
    let Outcome::Done(report) = producer.line(last) else {
        panic!("no files")
    };
    let report = report.unwrap();
    assert!(refused(report.diagnostics()), "{:?}", report.diagnostics());
    assert!(report.into_executable().is_none());
}
