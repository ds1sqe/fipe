//! Go back with checkpoints: undo what a script did to the host's own state,
//! and answer a call that waits for review in two ways.
//!
//! Fipe's state is in a session and a machine, and each has checkpoints. The
//! host's state is its own: here a text buffer, which the host copies.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, CheckedSession, Checkpoint,
        Executable, Limits, Offer, OfferLimits, Offers, ProducerLimits,
        RunLimits, SessionCheckpoint,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    value::Value,
};

/// The host's state. Fipe does not see it and does not save it.
#[derive(Clone)]
struct Buffer(Vec<String>);

type Machine = CheckedMachine<'static, Buffer, Reply>;

/// One moment of the editor: two parts of fipe and one of the host.
struct Kept {
    session: SessionCheckpoint,
    machine: Checkpoint<'static, Buffer, Reply>,
    buffer: Buffer,
}

const FUEL: Option<u64> = Some(10_000);

fn declarations() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "editor",
            "pub append: String -> ()\npub apply: String -> String",
        )
        .expect("valid declarations");
    declarations
}

fn start() -> (CheckedSession, Machine) {
    let session = CheckedSession::new(
        declarations(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .expect("valid declarations");
    let checked =
        CheckedDeclarations::check(&declarations(), &[], Limits::default())
            .expect("valid declarations");
    let member = |selector| checked.declaration(selector).expect("declared");
    let append =
        Offer::function(member(0), |buffer: &mut Buffer, line: String| {
            buffer.0.push(line);
            Ok(())
        });
    // An edit is made only after a review, so the handler makes none.
    let apply = Offer::function(member(1), |_: &mut Buffer, _: String| {
        Err::<String, _>("an edit needs a review".to_string())
    });
    let rows = vec![append.expect("types"), apply.expect("types")];
    let offers = Offers::new(checked, rows, OfferLimits::default())
        .expect("one offer for each member");
    (session, CheckedMachine::new(Rc::new(offers), FUEL))
}

fn check_line(session: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(Ok(report)) = session.line(text) else {
        panic!("no file is asked for");
    };
    report.into_executable().expect("the line checks")
}

/// Check a line and run it, serving each host call with its handler.
fn run(
    session: &mut CheckedSession,
    machine: &mut Machine,
    buffer: &mut Buffer,
    text: &str,
) {
    let limits = RunLimits::default();
    let code = check_line(session, text);
    let mut outcome = machine.run(&code, limits).expect("admitted");
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine
            .dispatch(buffer, limits)
            .expect("a call")
            .into_parts();
        outcome = machine.reply(&call, reply, limits).expect("a reply");
    }
    assert!(matches!(outcome, Outcome::Done(Ok(_))), "{text}");
}

fn undo() {
    let (mut session, mut machine) = start();
    let mut buffer = Buffer(vec![]);
    let text = "use editor\neditor.append \"fn main\"";
    run(&mut session, &mut machine, &mut buffer, text);

    // Before the script runs, keep all three together.
    let kept = Kept {
        session: session.checkpoint(),
        machine: machine.checkpoint().expect("the host has control"),
        buffer: buffer.clone(),
    };
    let script = "end = \"TODO\"\neditor.append end";
    run(&mut session, &mut machine, &mut buffer, script);
    println!("after the script: {:?}", buffer.0);
    assert_eq!(buffer.0, ["fn main", "TODO"]);

    // Undo puts all three back.
    session.go_back(&kept.session).expect("the same session");
    let mut machine = kept.machine.start(FUEL);
    let mut buffer = kept.buffer;
    println!("after undo: {:?}", buffer.0);
    // The session is back at its one line, so `end` is gone.
    assert_eq!(session.lines().count(), 1);
    assert_eq!(buffer.0, ["fn main"]);

    // The next script runs from there.
    let script = "end = \"}\"\neditor.append end";
    run(&mut session, &mut machine, &mut buffer, script);
    println!("after the next script: {:?}", buffer.0);
    assert_eq!(buffer.0, ["fn main", "}"]);
}

fn review() {
    let limits = RunLimits::default();
    let (mut session, mut machine) = start();
    let buffer = Buffer(vec!["fn mian".into()]);

    // An agent's script stops where it asks for an edit.
    let code = check_line(
        &mut session,
        "use editor\nverdict = editor.apply \"fn main\"\n\
         join \" \" [\"the agent heard:\", verdict]",
    );
    let outcome = machine.run(&code, limits).expect("admitted");
    let Outcome::Request(Request::Call { arguments, .. }) = outcome else {
        panic!("the script asks for an edit");
    };
    let [Value::Text(edit)] = arguments.as_slice() else {
        panic!("`apply` takes a String");
    };
    println!("review: replace {:?} with {edit:?}", buffer.0[0]);
    // Kept with the request: each answer starts from here.
    let waiting = machine.checkpoint().expect("the host has control");

    for (accept, answer) in [
        (false, "refused, because main is being renamed"),
        (true, "accepted"),
    ] {
        let mut buffer = buffer.clone();
        let mut machine = waiting.start(FUEL);
        // The host answers the call itself, and no handler runs.
        let call = machine.take_call(limits).expect("the call waits");
        if accept {
            buffer.0[0] = edit.to_string();
        }
        let reply = Reply::Value(Ok(Value::text(answer)));
        let outcome = machine.reply(&call, reply, limits).expect("a String");
        let Outcome::Done(Ok(said)) = outcome else {
            panic!("the script ends");
        };
        println!("{said:?}, buffer: {:?}", buffer.0);
        assert_eq!(said, Value::text(&format!("the agent heard: {answer}")));
        assert_eq!(buffer.0, [if accept { "fn main" } else { "fn mian" }]);
    }
}

fn main() {
    undo();
    review();
}
