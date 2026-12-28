//! A function that uses its own result is admitted: a call in it waits for
//! a result that is the result of the same call. What the function reaches
//! is still checked before the run.

mod common;

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, HostCall, Limits,
    Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};
use std::rc::Rc;

const MEMBERS: [&str; 2] = ["first", "ask"];

const TREE: &str = "\
type T { Leaf, Node(l: T, v: Integer, r: T) }
build: Integer -> T = n => if n == 0 { Leaf } else { Node (build (n - 1)) n (build (n - 1)) }
";

fn header() -> Declarations {
    common::host::header(
        "pub first: Integer -> Integer\npub ask: Integer -> Integer",
    )
}

/// The host keeps the names of the calls it answers with their argument.
type Host = Vec<String>;

fn offers(names: &[&str]) -> Rc<Offers<'static, Host, Reply>> {
    let checked =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let rows = checked
        .members()
        .iter()
        .enumerate()
        .filter(|(_, source)| names.contains(&source.member.name.as_str()))
        .map(|(index, source)| {
            let name = source.member.name.clone();
            Offer::new(
                checked.declaration(index).unwrap(),
                Transport::Value,
                move |host: &mut Host, call: HostCall<'_>| {
                    host.push(name.clone());
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

/// The value of the last of `lines`, and the calls of the whole session. An
/// error is one the start of a line gave: a line that started must end.
fn session(
    lines: &[&str],
    names: &[&str],
    at_call: bool,
) -> (Result<Value, RunError>, Host) {
    let limits = RunLimits::default();
    let mut source = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(offers(names), None);
    if at_call {
        machine = machine.at_call();
    }
    let mut host = Host::new();
    let mut last = Value::Unit;
    for line in lines {
        let Outcome::Done(Ok(report)) = source.line(line) else {
            panic!("{line}: no file modules are used")
        };
        assert!(
            report.diagnostics().is_empty(),
            "{line}: {:?}",
            report.diagnostics()
        );
        let code = report.into_executable().unwrap();
        let mut outcome = match machine.run(&code, limits) {
            Ok(outcome) => outcome,
            Err(error) => return (Err(error), host),
        };
        while let Outcome::Request(_) = outcome {
            let (call, reply) =
                machine.dispatch(&mut host, limits).unwrap().into_parts();
            outcome = machine.reply(&call, reply, limits).unwrap();
        }
        let Outcome::Done(Ok(value)) = outcome else {
            panic!("{line}: {outcome:?}")
        };
        last = value;
    }
    (Ok(last), host)
}

/// As one script and line by line, `definitions` and then `last` start, make
/// `calls` and show `value`. Without `ask`, if it is called,
/// neither starts.
#[track_caller]
fn assert_runs(definitions: &str, last: &str, value: &str, calls: &[&str]) {
    let last = &format!("show ({last})");
    let script = format!("use host\n{definitions}{last}");
    let ways: [&[&str]; 2] = [&[&script], &["use host", definitions, last]];
    for lines in ways {
        for at_call in [true, false] {
            let (ended, called) = session(lines, &MEMBERS, at_call);
            assert_eq!(ended, Ok(Value::text(value)), "{last} {at_call}");
            assert_eq!(called, calls, "{last} {at_call}");
        }
        if calls.contains(&"ask") {
            let (ended, called) = session(lines, &["first"], false);
            assert!(
                matches!(ended, Err(RunError::MissingMember { .. })),
                "{last}: {ended:?}"
            );
            assert!(called.is_empty(), "{last}: {called:?}");
        }
    }
}

#[test]
fn a_recursion_that_uses_its_result_runs() {
    let fact = "fact: Integer -> Integer = n => if n == 0 { 1 } else { n * (fact (n - 1)) }\n";
    assert_runs(fact, "fact 5", "120", &[]);
    let fib = "fib: Integer -> Integer = n => if n < 2 { n } else { (fib (n - 1)) + (fib (n - 2)) }\n";
    assert_runs(fib, "fib 10", "55", &[]);
    let text = "line: Integer -> String = n => if n == 0 { \"\" } else { (line (n - 1)) ++ \"x\" }\n";
    assert_runs(text, "line 3", "\"xxx\"", &[]);
    let record = "type P { v: Integer }\nb: Integer -> P = n => if n == 0 { P 0 } else { P ((b (n - 1)).v + 1) }\n";
    assert_runs(record, "(b 3).v", "3", &[]);
    let two = "type M {}\nimpl M {\n    even: Integer -> Integer = n => if n == 0 { 0 } else { (Self.odd (n - 1)) + 1 },\n    odd: Integer -> Integer = n => if n == 0 { 0 } else { (Self.even (n - 1)) + 2 },\n}\n";
    assert_runs(two, "M.even 3", "4", &[]);
}

#[test]
fn a_tree_is_built_and_walked() {
    let sum = format!("{TREE}total: T -> Integer = t => t | {{ Leaf => 0, Node {{ l, v, r }} => (total l) + v + (total r) }}\n");
    assert_runs(&sum, "total (build 3)", "11", &[]);
    // The walk gives data back and takes a type of the program.
    let list = format!("{TREE}none: Vec<Integer> = []\nlist: T -> Vec<Integer> = t => t | {{ Leaf => none, Node {{ l, v, r }} => (list l) ++ [v] ++ (list r) }}\n");
    assert_runs(&list, "list (build 2)", "[1, 2, 1]", &[]);
}

/// Each line calls `first` before the recursion, so a start that is refused
/// too late would show that call.
#[test]
fn a_host_call_in_a_recursion_is_checked_before_the_run() {
    let fact = "fact: Integer -> Integer = n => if n == 0 { host.ask 1 } else { n * (fact (n - 1)) }\n";
    assert_runs(fact, "(host.first 1) + (fact 3)", "7", &["first", "ask"]);
    let walk = format!("{TREE}total: T -> Integer = t => t | {{ Leaf => 0, Node {{ l, v, r }} => (total l) + (host.ask v) + (total r) }}\n");
    let calls = &["first", "ask", "ask", "ask"];
    assert_runs(&walk, "(host.first 0) + (total (build 2))", "4", calls);
    // The result holds a function beside the data that waits.
    let held = "type H { f: Integer -> Integer, v: Integer }\nb: Integer -> H = n => if n == 0 { H host.first 1 } else { H host.ask ((b (n - 1)).v + 1) }\n";
    let last = "(b (host.first 1)).f (b 1).v";
    assert_runs(held, last, "2", &["first", "ask"]);
}

/// The trace does not model the elements of a list of functions made by
/// `++`. A recursion around it does not hide that.
#[test]
fn a_call_the_trace_does_not_model_stays_refused_in_a_recursion() {
    let lines = [
        "use host",
        "b: Integer -> Integer = n => if n == 0 { 0 } else { ([host.ask] ++ [host.ask] | map (f => f n) | sum) + (b (n - 1)) }",
        "(host.first 1) + (b 2)",
    ];
    let (ended, called) = session(&lines, &MEMBERS, false);
    assert!(
        matches!(ended, Err(RunError::Incomplete { .. })),
        "{ended:?}"
    );
    assert!(called.is_empty(), "{called:?}");
    assert_eq!(session(&lines, &MEMBERS, true).0, Ok(Value::Int(7)));
}
