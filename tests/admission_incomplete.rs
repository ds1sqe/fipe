//! A run whose trace is incomplete is refused before any effect.
//!
//! Each refused program walks into code the admission graph does not model
//! (a host row, a written `cmp` row under a
//! sequence of sort keys, ...), so the graph cannot prove every call the run
//! reaches. A written row a modelled walk enters is traced instead: its Host
//! call is checked like any other, so an unbound one is `MissingMember`.
//! Each control is the same family without the gap: it is admitted and ends
//! as the ordinary Machine.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Executable, HostCall,
    Limits, Offer, OfferLimits, Offers, ProducerLimits, RunError, RunLimits,
    Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    value::Value,
    vm::{Fault, Machine, Stop},
};
use std::rc::Rc;

const ECHO: &str = "pub echo: Integer -> Integer\npub good: Integer -> Integer";

const K_EQ: &str = "type K: Eq { n: Integer }\nimpl K: Eq { eq = self other => (methods.echo self.n) == other.n }\n";
const K_ORD: &str = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if (methods.echo self.n) < other.n { Less } else { Greater } }\n";
const K_LT: &str = "type K: Ord { n: Integer }\nimpl K: Ord { cmp = self other => if self.n < other.n { Less } else { Greater } }\n";

/// Calls received by handlers, grouped by member name.
#[derive(Default)]
struct Host {
    calls: Vec<&'static str>,
}

fn header(module: &str) -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("methods", module).unwrap();
    declarations
}

fn offers(module: &str) -> Rc<Offers<'static, Host, Reply>> {
    offers_of(module, &["good"])
}

/// Offer each named member with a handler that returns its argument.
fn offers_of(
    module: &str,
    names: &[&'static str],
) -> Rc<Offers<'static, Host, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(module), &[], Limits::default())
            .unwrap();
    let offer_rows = names
        .iter()
        .map(|&name| {
            let selector = checked_declarations
                .members()
                .iter()
                .position(|source| source.member.name == name)
                .unwrap();
            Offer::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                move |host: &mut Host, call: HostCall<'_>| {
                    host.calls.push(name);
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

fn compile(module: &str, text: &str) -> Executable {
    let mut session = CheckedSession::new(
        header(module),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().expect("the line checks")
}

/// The ordinary Machine, replying each request's first argument as the
/// handlers do (`good 1` is 1).
fn ordinary(module: &str, text: &str) -> Result<Value, Fault> {
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(module), &[], check::Options::default())
            .unwrap();
    let program = fipe::check::program(&unit);
    let mut machine = Machine::new(Some(10_000_000));
    let mut outcome = machine.run(&program);
    while let Outcome::Request(request) = outcome {
        let reply = match request {
            Request::Call { arguments, .. } => arguments[0].clone(),
            Request::File { .. } => Value::Int(1),
        };
        outcome = machine.reply(&program, Reply::Value(Ok(reply)));
    }
    let Outcome::Done(result) = outcome else {
        unreachable!()
    };
    result
}

/// `begin` and `run` both refuse as incomplete; no handler ran.
fn assert_refused(module: &str, text: &str) {
    assert_refused_with(module, &["good"], text);
}

fn assert_refused_with(module: &str, names: &[&'static str], text: &str) {
    let text = format!("use methods\n{text}");
    let code = compile(module, &text);
    let limits = RunLimits::default();
    let mut machine =
        CheckedMachine::new(offers_of(module, names), Some(10_000_000));
    let begun = machine.begin(&code, limits);
    assert!(
        matches!(begun, Err(RunError::Incomplete { at }) if at.body.is_some()),
        "{text}: {begun:?}"
    );
    let ran = machine.run(&code, limits);
    assert!(
        matches!(ran, Err(RunError::Incomplete { .. })),
        "{text}: {ran:?}"
    );
    // Nothing was installed: no step, so no handler, can follow the refusal.
    assert!(matches!(
        machine.next_stop(limits),
        Err(RunError::InvalidCall)
    ));
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, limits).is_err());
    assert!(host.calls.is_empty(), "{text}");
}

/// Admitted, driven to its end, and equal to the ordinary Machine.
fn assert_admitted(module: &str, text: &str, calls: usize) {
    assert_admitted_with(module, &["good"], text, calls);
}

fn assert_admitted_with(
    module: &str,
    names: &[&'static str],
    text: &str,
    calls: usize,
) {
    let text = format!("use methods\n{text}");
    let code = compile(module, &text);
    let limits = RunLimits::default();
    let mut machine =
        CheckedMachine::new(offers_of(module, names), Some(10_000_000));
    let mut host = Host::default();
    let mut outcome = machine.run(&code, limits).expect(&text);
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    assert_eq!(host.calls.len(), calls, "{text}");
    assert_eq!(outcome, Outcome::Done(ordinary(module, &text)), "{text}");
}

// The function main's last line makes is applied to the input by the VM:
// admission traces that application, so a walk inside it is refused too.

fn session() -> CheckedSession {
    CheckedSession::new(
        header(ECHO),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn line(session: &mut CheckedSession, text: &str) -> Executable {
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    report.unwrap().into_executable().expect("the line checks")
}

/// The ordinary Session and Machine over `lines`, replying 1 to requests.
fn ordinary_lines(lines: &[&str]) -> Vec<Outcome<Result<Value, Fault>>> {
    let mut session = fipe::session::Session::new(header(ECHO));
    let mut machine = Machine::new(Some(10_000_000));
    lines
        .iter()
        .map(|text| {
            let Outcome::Done(report) = session.line(text) else {
                panic!("no file modules are used")
            };
            assert!(report.diagnostics.is_empty(), "{:?}", report.diagnostics);
            let program = fipe::check::program(report.unit.as_ref().unwrap());
            let mut outcome = machine.run(&program);
            while let Outcome::Request(_) = outcome {
                outcome =
                    machine.reply(&program, Reply::Value(Ok(Value::Int(1))));
            }
            outcome
        })
        .collect()
}

/// The `CheckedSession` and `CheckedMachine` over `lines`, each line driven to
/// its end; `Err` for a refusal before the run's first effect.
fn checked_lines(
    lines: &[&str],
) -> Vec<Result<Outcome<Result<Value, Fault>>, RunError>> {
    let mut session = session();
    let mut machine = CheckedMachine::new(offers(ECHO), Some(10_000_000));
    let limits = RunLimits::default();
    lines
        .iter()
        .map(|text| {
            let code = line(&mut session, text);
            let mut host = Host::default();
            let mut outcome = match machine.run(&code, limits) {
                Ok(outcome) => outcome,
                Err(error) => return Err(error),
            };
            while let Outcome::Request(_) = outcome {
                let (call, reply) =
                    machine.dispatch(&mut host, limits).unwrap().into_parts();
                outcome = machine.reply(&call, reply, limits).unwrap();
            }
            Ok(outcome)
        })
        .collect()
}

/// Every line is admitted and ends as the ordinary Session's.
fn assert_lines_equal(lines: &[&str]) {
    let checked = checked_lines(lines);
    let ordinary = ordinary_lines(lines)
        .into_iter()
        .map(Ok)
        .collect::<Vec<_>>();
    assert_eq!(checked, ordinary, "{lines:?}");
}

#[path = "admission_incomplete/inputs.rs"]
mod inputs;
#[path = "admission_incomplete/intrinsics.rs"]
mod intrinsics;
#[path = "admission_incomplete/prelude.rs"]
mod prelude;
#[path = "admission_incomplete/sorting.rs"]
mod sorting;
#[path = "admission_incomplete/walks.rs"]
mod walks;
#[path = "admission_incomplete/witnesses.rs"]
mod witnesses;
