//! One script under the three times of the check of its host calls: before
//! each run, once with the result kept, and at the call.
use std::rc::Rc;

use fipe::{
    admit::{
        CheckedDeclarations, CheckedMachine, Executable, HostCall, Limits,
        Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
        Transport,
    },
    check,
    decl::Declarations,
    embed::{Outcome, Reply},
    value::Value,
};

/// The host's state: the notes it saved.
type Notes = Vec<Value>;

fn main() {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "app.notes",
            "pub save: String -> ()\npub send: String -> String",
        )
        .expect("valid host declarations");
    let script = |text: &str| {
        Executable::check_script(
            text,
            "main",
            vec![],
            &declarations,
            check::Options::default(),
            Limits::default(),
            ProducerLimits::default(),
        )
        .expect("valid script")
        .into_executable()
        .expect("no diagnostics")
    };
    let checked =
        CheckedDeclarations::check(&declarations, &[], Limits::default())
            .unwrap();
    // The host declares two members and offers the first.
    let save = Offer::new(
        checked.declaration(0).expect("a host member"),
        Transport::Scalar,
        |notes: &mut Notes, call: HostCall<'_>| {
            notes.extend_from_slice(call.arguments());
            Reply::Value(Ok(Value::Unit))
        },
    );
    let offers = Rc::new(
        Offers::new(checked, vec![save], OfferLimits::default()).unwrap(),
    );
    let limits = RunLimits::default();
    let code =
        script("use app.notes\nnotes.save \"first\"\nnotes.send \"second\"");
    let mut notes = Notes::new();

    // Before each run, and once for many runs: refused, and nothing is saved.
    let mut proved = CheckedMachine::new(Rc::clone(&offers), None);
    let refused = proved.run(&code, limits).unwrap_err();
    println!("each run: {}, {} saved", name(&refused), notes.len());
    let Err(refused) = code.admit(&offers, limits) else {
        unreachable!("`send` has no offer")
    };
    println!("once, kept: {}, {} saved", name(&refused), notes.len());

    // At the call: the run starts, `save` is called and `send` is refused.
    let mut machine = CheckedMachine::new(offers, None).at_call();
    let refused = serve(&mut machine, &code, &mut notes, limits).unwrap_err();
    println!("at the call: {}, {} saved", name(&refused), notes.len());
    // The call waits until the host ends the run; the machine stays usable.
    assert!(machine.abandon());
    let next = script("use app.notes\nnotes.save \"third\"\n1 + 2");
    let value = serve(&mut machine, &next, &mut notes, limits)
        .expect("every call has an offer");
    println!("the next run: {value:?}, {} saved", notes.len());
}

fn name(refused: &RunError) -> &str {
    match refused {
        RunError::MissingMember { .. } => "MissingMember",
        other => panic!("another refusal: {}", other.diagnostic()),
    }
}

/// Run `code` to its value, or to the first refusal.
fn serve(
    machine: &mut CheckedMachine<'_, Notes, Reply>,
    code: &Executable,
    notes: &mut Notes,
    limits: RunLimits,
) -> Result<Value, RunError> {
    let mut outcome = machine.run(code, limits)?;
    loop {
        match outcome {
            Outcome::Request(_) => {
                let (call, reply) =
                    machine.dispatch(notes, limits)?.into_parts();
                outcome = machine.reply(&call, reply, limits)?;
            }
            Outcome::Done(result) => {
                return Ok(result.expect("no fault in these scripts"))
            }
        }
    }
}
