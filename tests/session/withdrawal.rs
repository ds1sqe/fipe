//! Withdrawal of accepted or pending lines and reads after withdrawal.

use super::*;

#[test]
fn only_the_last_accepted_line_can_be_withdrawn() {
    let mut session = Session::new(host());
    let first = ok(&mut session, "a = 1").accepted.unwrap();
    let second = ok(&mut session, "b = 2").accepted.unwrap();
    assert_eq!(session.withdraw(first), None, "a later line was accepted");
    assert!(session.withdraw(second).is_some());
    assert_eq!(session.withdraw(second), None, "already withdrawn");
    assert_eq!(session.withdraw(first), None, "never the last again");
    assert_eq!(session.lines().collect::<Vec<_>>(), ["a = 1"]);
    // A new line takes the withdrawn line's place, not its token.
    let third = ok(&mut session, "c = 3").accepted.unwrap();
    assert_ne!(third, second);
    assert_eq!(session.withdraw(second), None);
}

#[test]
fn a_refused_line_or_a_query_keeps_the_last_line_withdrawable() {
    let mut session = Session::new(host());
    let line = ok(&mut session, "a = 1").accepted.unwrap();
    let refused = done(session.line("a + \"x\""));
    assert_ne!(refused.diagnostics, []);
    assert_eq!(refused.accepted, None);
    assert_eq!(query(&mut session, "z = a"), "Integer");
    assert!(session.withdraw(line).is_some());
    assert_eq!(session.source(), "");
    assert_eq!(unknown_name(&done(session.line("a"))), [span(0, 1)]);
}

#[test]
#[should_panic(expected = "no line awaits a reply")]
fn withdrawing_abandons_a_line_awaiting_a_reply() {
    let mut session = Session::new(host());
    let line = ok(&mut session, "a = 1").accepted.unwrap();
    assert!(matches!(
        session.line("use missing"),
        Outcome::Request(Request::File { .. })
    ));
    assert!(session.withdraw(line).is_some());
    let _ = session.reply(Reply::File(None));
}

#[test]
fn a_name_whose_storing_line_was_withdrawn_faults_when_read() {
    use fipe::library::{self, Binding, Limits, Source};
    // A successful shadow withdrawn, then a fork that replays the kept
    // runs, as a driver may do outside its faulted-run contract: the
    // read Faults, it does not crash.
    let prepared = library::prepare_bound(
        &[
            Source {
                name: "owner",
                text: "pub use leaf.value",
                dependencies: &["target"],
            },
            Source {
                name: "target",
                text: "pub value = 7",
                dependencies: &[],
            },
        ],
        &["owner"],
        &Declarations::new(),
        Limits {
            modules: 4,
            source_bytes: 2048,
        },
        &[Binding {
            owner: "owner",
            local: "leaf",
            target: "target",
        }],
    )
    .unwrap();
    let mut session = Session::with_prepared(prepared);
    let mut machine = Machine::new(Some(100_000));
    let mut history = Vec::new();
    let mut accepted = None;
    for text in ["use owner", "x = owner.value", "x = 99"] {
        let report = ok(&mut session, text);
        let program = check::program(report.unit.as_ref().unwrap());
        assert!(matches!(machine.run(&program), Outcome::Done(Ok(_))));
        accepted = report.accepted;
        history.push(program);
    }
    machine.withdraw(&session.withdraw(accepted.unwrap()).unwrap());
    history.pop();
    let mut fork = Machine::new(Some(100_000));
    for program in &history {
        assert!(matches!(fork.run(program), Outcome::Done(Ok(_))));
    }
    let mut forked = session.clone();
    // The session's own machine kept the first `x`.
    let report = ok(&mut session, "x");
    let program = check::program(report.unit.as_ref().unwrap());
    assert!(matches!(
        machine.run(&program),
        Outcome::Done(Ok(Value::Int(7)))
    ));
    // The fork replays the kept runs; the `x` its line reads is one no
    // replayed run stored.
    let report = ok(&mut forked, "x");
    let program = check::program(report.unit.as_ref().unwrap());
    let Outcome::Done(Err(fault)) = fork.run(&program) else {
        panic!("the read Faults")
    };
    assert_eq!(
        fault.reason,
        fipe::value::Reason::Message(String::from(
            "`x` has no value: the line that stores it did not run to its end"
        ))
    );
    assert_eq!(fault.span, span(report.offset, report.offset + 1));
}
