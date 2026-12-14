//! Bind a host handler to its checked member, then admit and drive a script.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Entry, Executable, Limits,
        ProducerLimits, Profile, ProfileLimits, RunError, RunLimits, Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};

fn main() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "app.greetings",
            "## Greet a name.\npub greet: String -> String",
        )
        .expect("valid host declaration");
    let code = Executable::check_script(
        "use app.greetings\ngreetings.greet \"Fipe\"",
        "main",
        vec![],
        &declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .expect("valid script")
    .into_executable()
    .expect("no diagnostics");
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let limits = RunLimits::default();
    let mut calls = 0;

    // A declaration alone grants nothing: refuse before the host is called.
    let absent = Rc::new(
        Profile::<usize, Reply>::new(
            checked_declarations.clone(),
            vec![],
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    match CheckedMachine::new(absent, Some(10_000)).run(&code, limits) {
        Err(RunError::MissingMember { .. }) => {
            eprintln!("run refused: greet is not bound");
        }
        other => panic!("expected a missing-member refusal, got {other:?}"),
    }
    assert_eq!(calls, 0);

    let greet = checked_declarations
        .members()
        .iter()
        .position(|source| source.member.name == "greet")
        .and_then(|selector| checked_declarations.declaration(selector))
        .expect("declared host member");
    // This closure serves exactly `greet`; dispatch needs no name switch.
    let entries = vec![Entry::new(
        greet,
        Transport::Scalar,
        |calls: &mut usize, call| {
            *calls += 1;
            let [Value::Text(name)] = call.arguments() else {
                return Reply::Value(Err(String::from("expected a name")));
            };
            Reply::Value(Ok(Value::text(&format!("Hello, {name}!"))))
        },
    )];
    let profile = Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    );
    let mut machine = CheckedMachine::new(profile, Some(10_000));
    let mut outcome = match machine.run(&code, limits) {
        Ok(outcome) => outcome,
        Err(error) => {
            assert_eq!(calls, 0);
            eprintln!("run refused: {error:?}; host calls: {calls}");
            return;
        }
    };
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine
            .dispatch(&mut calls, limits)
            .expect("current bound call")
            .into_parts();
        outcome = machine.reply(&call, reply, limits).expect("valid reply");
    }
    let Outcome::Done(result) = outcome else {
        unreachable!("all requests were answered");
    };
    let value = result.expect("successful host call");
    assert_eq!(calls, 1);
    assert_eq!(value, Value::text("Hello, Fipe!"));
    println!("{value:?}");
}
