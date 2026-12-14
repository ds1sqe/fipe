//! Known admission limits in 0.2.2. A call into the JSON codec, a
//! recursive chain of composed callables and a fold over stored relays
//! exhaust the default node limit while the graph proves the run, so the
//! checked script and the checked session refuse them before any effect:
//! the host call in the refused entry never runs. As a script, the fold
//! is refused earlier, with `ValueProof`. The ordinary Machine runs each
//! program to its value. A fix is expected to turn these refusals into
//! admitted runs; update this file when it does.

mod common;

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedSession, Entry, Executable,
    Invocation, Limits, ProducerLimits, Profile, ProfileLimits, RunBound,
    RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::{self, Prepared},
    value::{structural, Value},
    vm::Machine,
};
use std::rc::Rc;

const HOST: &str =
    "pub good: Integer -> Integer\npub sentinel: Integer -> Integer";

const FUEL: u64 = 100_000_000;

/// Enough for the JSON bundle.
const SOURCE_LIMITS: library::Limits = library::Limits {
    modules: 16,
    source_bytes: 1_000_000,
};

/// The effect each refused entry starts with.
const EFFECT: &str = "effect = host.good 1\n";

/// Host calls answered, on any path.
#[derive(Default)]
struct Host {
    calls: usize,
}

fn header() -> Declarations {
    common::host::header(HOST)
}

/// The JSON-only `std` bundle over the host declarations.
fn prepared() -> Prepared {
    library::prepare_bound(
        library::json::SOURCES,
        &["std"],
        &header(),
        SOURCE_LIMITS,
        &[],
    )
    .unwrap()
}

fn profile() -> Rc<Profile<'static, Host, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let entries = (0..checked_declarations.members().len())
        .map(|selector| {
            Entry::new(
                checked_declarations.declaration(selector).unwrap(),
                Transport::Value,
                |host: &mut Host, call: Invocation<'_>| {
                    host.calls += 1;
                    Reply::Value(Ok(call.arguments()[0].clone()))
                },
            )
        })
        .collect();
    Rc::new(
        Profile::new(checked_declarations, entries, ProfileLimits::default())
            .unwrap(),
    )
}

/// The ordinary script's value, shown, and its host calls.
fn ordinary(text: &str) -> (String, usize) {
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let files = library::prepare(
        library::json::SOURCES,
        &["std"],
        &header(),
        SOURCE_LIMITS,
    )
    .unwrap();
    let unit = check::check(&ast, &header(), &files, check::Options::default())
        .unwrap();
    let program = fipe::check::program(&unit);
    let mut machine = Machine::new(Some(FUEL));
    let mut calls = 0;
    let mut outcome = machine.run(&program);
    while let Outcome::Request(Request::Call { arguments, .. }) = outcome {
        calls += 1;
        outcome =
            machine.reply(&program, Reply::Value(Ok(arguments[0].clone())));
    }
    let Outcome::Done(Ok(value)) = outcome else {
        panic!("{text}: {outcome:?}")
    };
    let shown = structural::show(&value, &program.tables.borrow());
    (shown, calls)
}

/// Runs `code` to its end, answering every call.
fn drive(
    machine: &mut CheckedMachine<'static, Host, Reply>,
    host: &mut Host,
    code: &Executable,
) -> Result<Outcome<Result<Value, fipe::vm::Fault>>, RunError> {
    let limits = RunLimits::default();
    let mut outcome = machine.run(code, limits)?;
    while let Outcome::Request(_) = outcome {
        let (call, reply) = machine.dispatch(host, limits)?.into_parts();
        outcome = machine.reply(&call, reply, limits)?;
    }
    Ok(outcome)
}

/// How a checked path refuses the run.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// `LimitExceeded { bound: Nodes }`.
    Nodes,
    /// The graph cannot prove a value it reads.
    ValueProof,
}

#[track_caller]
fn assert_refused<T: std::fmt::Debug>(
    path: &str,
    text: &str,
    ran: &Result<T, RunError>,
    refusal: Refusal,
) {
    let matched = match refusal {
        Refusal::Nodes => matches!(
            ran,
            Err(RunError::LimitExceeded {
                bound: RunBound::Nodes,
                ..
            })
        ),
        Refusal::ValueProof => matches!(ran, Err(RunError::ValueProof { .. })),
    };
    assert!(matched, "{path}: {refusal:?} expected: {text}: {ran:?}");
}

/// `definitions` then `EFFECT` and `last`: the ordinary script shows
/// `value` after its host calls. The checked script refuses it with
/// `script`, and a checked session given `definitions` then the rest as
/// its two entries refuses the second at the node limit, each with no
/// host call.
#[track_caller]
fn assert_known_limit(
    definitions: &str,
    last: &str,
    value: &str,
    script: Refusal,
) {
    let refused = format!("{EFFECT}{last}");
    let text = format!("{definitions}\n{refused}");

    let (shown, calls) = ordinary(&text);
    assert_eq!(shown, value, "{text}");
    assert!(calls > 0, "the ordinary run makes the effect: {text}");

    let report = Executable::check_prepared_script(
        &text,
        "main",
        Vec::new(),
        &prepared(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    let mut machine = CheckedMachine::new(profile(), Some(FUEL));
    let mut host = Host::default();
    let ran =
        drive(&mut machine, &mut host, &report.into_executable().unwrap());
    assert_refused("checked script", &text, &ran, script);
    assert_eq!(host.calls, 0, "checked script: {text}");

    let mut session = CheckedSession::with_prepared(
        prepared(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let mut machine = CheckedMachine::new(profile(), Some(FUEL));
    let mut host = Host::default();
    let mut entry = |text: &str| {
        let Outcome::Done(report) = session.line(text) else {
            panic!("no file modules are requested")
        };
        let report = report.unwrap();
        assert!(
            report.diagnostics().is_empty(),
            "{:?}",
            report.diagnostics()
        );
        drive(&mut machine, &mut host, &report.into_executable().unwrap())
    };
    assert!(
        matches!(entry(definitions), Ok(Outcome::Done(Ok(_)))),
        "{definitions}"
    );
    let ran = entry(&refused);
    assert_refused("checked session", &refused, &ran, Refusal::Nodes);
    assert_eq!(host.calls, 0, "checked session: {text}");
}

const JSON: &str = "use host\nuse std.codec.json";

#[test]
fn json_parse_is_refused_before_any_effect() {
    assert_known_limit(
        &format!("{JSON}\nlimits = json.ParseLimits 4096 32 1024 1000000"),
        "json.parse limits \"{\\\"count\\\":2}\"",
        "Ok (Object [(\"count\", Number \"2\")])",
        Refusal::Nodes,
    );
}

#[test]
fn json_stringify_is_refused_before_any_effect() {
    assert_known_limit(
        &format!("{JSON}\nlimits = json.EncodeLimits 4096 32 1024 1000000"),
        "json.stringify limits (json.Number \"2\")",
        "Ok \"2\"",
        Refusal::Nodes,
    );
}

/// A pure recursive chain of composed callables.
#[test]
fn recursive_compose_chain_is_refused_before_any_effect() {
    assert_known_limit(
        "use host\n\
         compose = f g => { x => f (g x) }\n\
         c0: Integer -> Integer = n => n + 1\n\
         chain: Integer -> (Integer -> Integer) = k => if k == 0 { c0 } else { compose c0 (chain (k - 1)) }",
        "effect + (chain 2 5)",
        "9",
        Refusal::Nodes,
    );
}

/// A fold over stored relays, one of which returns a fresh capturing
/// closure, reached with both flags. The fold's own host calls are
/// effects too.
#[test]
fn fold_over_capturing_relays_is_refused_before_any_effect() {
    assert_known_limit(
        "use host\n\
         initial: Integer -> Integer = n => host.good n\n\
         provide_other = _ => { callback: Integer -> Integer = n => host.sentinel n\ncallback }\n\
         choose = flag => if flag { initial } else { provide_other () }\n\
         relay = callback => callback\n\
         invoke = callback => callback 7\n\
         relay2 = callback => (n => callback n)\n\
         choices = [relay, relay2]\n\
         wrapper = flag => invoke (choices.fold (flag | choose) (acc pick => pick acc))",
        "(True | wrapper) + (False | wrapper)",
        "14",
        Refusal::ValueProof,
    );
}
