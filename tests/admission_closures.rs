//! Two host-free shapes the gate used to refuse `Incomplete`: a function
//! main calls that returns a data-only global main stored, and a closure
//! returned through a nested call, then admitted at a call site. Each
//! admitted script is checked as a script, driven through a counting host
//! and equals the ordinary Machine: result or fault, and calls. The same
//! shapes reaching the unbound `echo` are refused before the first effect,
//! and a stored callable returned by an arm stays refused.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, Entry, Executable, Invocation, Limits,
    ProducerLimits, Profile, ProfileLimits, RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::{Fault, Machine},
};
use std::rc::Rc;

const FS: &str = "\
pub args: Vec<String>
pub good: Integer -> Integer
pub fail: Integer -> Integer
pub echo: Integer -> Integer";

/// Every member bound but `echo`, the sentinel: a run that reaches it
/// unfollowed would fail at its request instead of at the gate.
const BOUND: [&str; 3] = ["args", "good", "fail"];

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("fs", FS).unwrap();
    declarations
}

fn answer(name: &str, arguments: &[Value]) -> Reply {
    Reply::Value(match name {
        "args" => Ok(Value::Seq(Rc::new(vec![
            Value::text("b"),
            Value::text("c"),
        ]))),
        "good" => Ok(arguments[0].clone()),
        "fail" => Err(String::from("no")),
        other => panic!("member {other} is never answered"),
    })
}

fn profile() -> Rc<Profile<'static, Vec<&'static str>, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let entries = BOUND
        .iter()
        .map(|&name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == name)
                .unwrap();
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                move |calls: &mut Vec<&'static str>, call: Invocation<'_>| {
                    calls.push(name);
                    answer(name, call.arguments())
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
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
    report.into_executable().expect("the script checks")
}

/// The ordinary Machine answering as the handlers do, and its calls.
fn ordinary(text: &str) -> (Result<Value, Fault>, Vec<String>) {
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let program = fipe::check::program(&unit);
    let mut machine = Machine::new(Some(10_000_000));
    let mut calls = Vec::new();
    let mut outcome = machine.run(&program);
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    {
        let name = program.tables.borrow().declarations[declaration]
            .label
            .clone();
        let reply = answer(&name, &arguments);
        calls.push(name);
        outcome = machine.reply(&program, reply);
    }
    let Outcome::Done(result) = outcome else {
        panic!("only host calls are requested")
    };
    (result, calls)
}

/// Admitted, driven to its end through the real handlers, and equal to the
/// ordinary Machine: the value or the fault, and the calls, which must be
/// exactly `calls`.
fn assert_admitted(text: &str, calls: &[&str]) {
    let text = format!("use fs\n{text}");
    let code = script(&text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(profile(), Some(10_000_000));
    let mut host = Vec::new();
    let mut outcome = machine.run(&code, limits).expect(&text);
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let Outcome::Done(result) = outcome else {
        panic!("only host calls are requested")
    };
    let (expected, ordinary_calls) = ordinary(&text);
    assert_eq!(result, expected, "{text}");
    assert_eq!(host, ordinary_calls, "{text}");
    assert_eq!(host, calls, "{text}");
}

/// Refused before any handler ran: `missing` names the unbound `echo`,
/// otherwise the graph cannot prove the run.
fn assert_refused(text: &str, missing: bool) {
    let text = format!("use fs\n{text}");
    let code = script(&text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(profile(), Some(10_000_000));
    let ran = machine.run(&code, limits).map(|_| ());
    let matched = if missing {
        matches!(ran, Err(RunError::MissingMember { .. }))
    } else {
        matches!(ran, Err(RunError::Incomplete { .. }))
    };
    assert!(matched, "{text}: missing {missing} expected, {ran:?}");
    let mut host = Vec::new();
    assert!(machine.dispatch(&mut host, limits).is_err());
    assert!(host.is_empty(), "{text}");
}

/// `pick` returning `first` for 0 and `other` for anything else.
fn pick(first: &str, other: &str) -> String {
    format!("pick = {{\n    0 => {first},\n    other => {other},\n}}\n")
}

/// `mk`, whose returned closure captures `a` and runs `body`.
fn mk(body: &str) -> String {
    format!("mk = a => {{\n    x => {body}\n}}\n")
}

// A function main calls returns a data-only global main stored.

#[test]
fn arms_return_data_only_globals_main_stored() {
    let k = "k = 6\n";
    assert_admitted(&format!("{k}{}pick 3", pick("k", "other")), &[]);
    assert_admitted(&format!("{k}{}pick 0", pick("k", "other")), &[]);
    assert_admitted(&format!("{k}{}pick 3", pick("1", "k")), &[]);
    assert_admitted(
        &format!("{k}m = k * 7\n{}(pick 0) + (pick 3)", pick("m", "k")),
        &[],
    );
    assert_admitted(
        &format!("{k}m = k * 7\n{}pick 3", pick("m", "other + k")),
        &[],
    );
    // Not a scalar: a tuple holding a vector.
    assert_admitted(
        &format!("p = (1, [2, 3])\n{}(n, _) = pick 3\nn", pick("p", "p")),
        &[],
    );
}

#[test]
fn arms_return_globals_stored_from_host_replies() {
    assert_admitted(
        &format!("k = fs.good 6\n{}(pick 0) + (pick 3)", pick("k", "k")),
        &["good"],
    );
    assert_admitted(
        &format!("k = fs.fail 6\n{}pick 0", pick("k", "other")),
        &["fail"],
    );
    assert_refused(
        &format!("g = fs.good 1\nk = fs.echo 6\n{}pick 0", pick("k", "other")),
        true,
    );
}

#[test]
fn arms_returning_stored_callables_stay_refused() {
    // Not data-only: the arm reads `h` after the pattern's comparison, a
    // call the graph cannot prove leaves `h` unchanged, in code main itself
    // calls. The stored closure's member is traced first.
    for (member, missing) in [("good", false), ("echo", true)] {
        assert_refused(
            &format!(
                "g = fs.good 1\n{}h: Integer -> Integer = mk 2\n{}(pick 3) 1",
                mk(&format!("fs.{member} (a + x)")),
                pick("h", "h"),
            ),
            missing,
        );
    }
}

// A closure returned through a nested call, admitted where it is called.

#[test]
fn returned_closures_stored_in_globals_are_called() {
    let add = mk("a + x");
    // An unannotated global is generic: its initializer calls `mk`.
    assert_admitted(&format!("{add}f = mk 2\nf 1"), &[]);
    assert_admitted(&format!("{add}f: Integer -> Integer = mk 2\nf 1"), &[]);
    assert_admitted(&format!("{add}f = mk 2\n(f 1) + (f 2)"), &[]);
    assert_admitted(
        &format!("{add}apply = g x => g x\nf = mk 2\napply f 1"),
        &[],
    );
    assert_admitted(
        &format!(
            "{add}twice = g => {{\n    x => g (g x)\n}}\nf = twice (mk 2)\nf 1"
        ),
        &[],
    );
}

#[test]
fn returned_closures_reach_the_members_they_capture() {
    let good = mk("fs.good (a + x)");
    assert_admitted(&format!("{good}f = mk 2\nf 1"), &["good"]);
    assert_admitted(
        &format!("{good}f: Integer -> Integer = mk 2\nf 1"),
        &["good"],
    );
    assert_admitted(
        &format!("{good}apply = g x => g x\nf = mk 2\napply f 1"),
        &["good"],
    );
    // The captured value is itself the member.
    assert_admitted(
        &format!("{}f = mk fs.good\n(f 1) + (f 2)", mk("a x")),
        &["good", "good"],
    );
    // A fault at the call is the ordinary Machine's fault.
    assert_admitted(
        &format!("{}f = mk 2\n(f 1) + 1", mk("fs.fail (a + x)")),
        &["fail"],
    );
}

#[test]
fn returned_closures_reaching_an_unbound_member_are_refused() {
    let echo = mk("fs.echo (a + x)");
    let g = "g = fs.good 1\n";
    for tail in [
        "f = mk 2\nf 1",
        "f: Integer -> Integer = mk 2\nf 1",
        "f = mk 2\n(f 1) + (f 2)",
        "apply = g x => g x\nf = mk 2\napply f 1",
    ] {
        assert_refused(&format!("{g}{echo}{tail}"), true);
    }
    assert_refused(&format!("{g}{}f = mk fs.echo\nf 1", mk("a x")), true);
}

#[test]
fn methods_returning_closures_through_a_caller_are_called() {
    let method = |member: &str| {
        format!(
            "type M {{ n: Integer }}\nimpl M {{\n    op = a b self => {{\n        seed = self.n + a * 10 + b\n        x => {member}(seed + x)\n    }},\n}}\ninvoke = value => value.op 3 4\nf: Integer -> Integer = invoke (M 2)\nf 1"
        )
    };
    assert_admitted(&method(""), &[]);
    assert_admitted(&method("fs.good "), &["good"]);
    assert_refused(&format!("g = fs.good 1\n{}", method("fs.echo ")), true);
}

#[test]
fn stored_closures_survive_plain_native_calls() {
    // Complete arithmetic enters no callback or member row.
    for (body, annotation) in [
        ("a + x", ": Integer -> Integer"),
        ("fs.good (a + x)", ": Integer -> Integer"),
        ("fs.good (a + x)", ""),
    ] {
        let text = format!(
            "g = fs.good 1\n{}f{annotation} = mk 2\n(f 1) + (f 2)",
            mk(body),
        );
        let calls: &[&str] = if body.starts_with("fs.") {
            &["good", "good", "good"]
        } else {
            &["good"]
        };
        assert_admitted(&text, calls);
    }
    assert_refused(
        &format!(
            "g = fs.good 1\n{}f: Integer -> Integer = mk 2\n(f 1) + (f 2)",
            mk("fs.echo (a + x)"),
        ),
        true,
    );
    for annotation in ["", ": Integer -> Integer"] {
        assert_admitted(
            &format!("{}f{annotation} = mk 2\n(f 1) + (f 2)", mk("a + x")),
            &[],
        );
    }
}
