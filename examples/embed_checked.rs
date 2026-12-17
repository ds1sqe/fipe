//! Check and admit a pure pipeline that needs no host handlers.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Executable, Limits, OfferLimits,
        Offers, ProducerLimits, RunLimits,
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
    // There are no host declarations to serve, so the set of offers is empty.
    let checked_declarations =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    let offers = Rc::new(
        Offers::<(), Reply>::new(
            checked_declarations,
            vec![],
            OfferLimits::default(),
        )
        .unwrap(),
    );
    let mut machine = CheckedMachine::new(offers, Some(10_000));
    // Admission refuses unbound reachable calls before any handler can run.
    let outcome = match machine.run(&code, RunLimits::default()) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!("run refused: {}", error.diagnostic());
            return;
        }
    };
    let Outcome::Done(Ok(value)) = outcome else {
        panic!("the pure program should finish within its budget");
    };
    assert_eq!(value, Value::Int(12));
    println!("{value:?}");
}
