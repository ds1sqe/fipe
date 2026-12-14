//! Check and admit a pure pipeline without binding any host capabilities.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Executable, Limits,
        ProducerLimits, Profile, ProfileLimits, RunLimits,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};

fn main() {
    let declarations = Declarations::new();
    let code = Executable::check_script(
        "[1, 2, 3] | map (n => n * 2) | fold 0 (a b => a + b)",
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
    // These declarations have no host members, so the complete profile is empty.
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let profile = Rc::new(
        Profile::<(), Reply>::new(
            checked_declarations,
            vec![],
            ProfileLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(profile, Some(10_000));
    // Admission refuses unbound reachable calls before any handler can run.
    let outcome = match machine.run(&code, RunLimits::default()) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("run refused: {error:?}");
            return;
        }
    };
    let Outcome::Done(Ok(value)) = outcome else {
        panic!("the pure program should finish within its budget");
    };
    assert_eq!(value, Value::Int(12));
    println!("{value:?}");
}
