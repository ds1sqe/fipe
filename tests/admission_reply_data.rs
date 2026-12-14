//! Code that reads Host reply data is admitted when the reply's declared
//! type is data-only: no callable, packed witness or resource anywhere in
//! it. Such data selects no code, so walks over it (field reads, `first`,
//! `map`, `filter`, `sort`, `fold`, `show`, ...) are modelled from the
//! type, and a native that walks it still enters its callback. An opaque
//! Host value is data no code can open, so it is carried; a row selected
//! by its tag stays refused (`four_paths` `vec_opaque`). A reply holding a
//! callable or a resource stays refused before the first effect.

use fipe::admit::{
    CheckedDeclarations, CheckedMachine, CheckedReport, CheckedSession,
    Executable, HostCall, Limits, Offer, OfferLimits, Offers, ProducerLimits,
    RunError, RunLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    hir,
    value::{Record, Value},
    vm::{Fault, Machine},
};
use std::rc::Rc;

const FS: &str = "\
pub type Entry: Eq & Ord & Show { pub name: String, pub size: Integer }
pub type Src
pub type resource Table
pub args: Vec<String>
pub ls: String -> Vec<Entry>
pub cat: String -> String
pub env: String -> Integer
pub good: Integer -> Integer
pub echo: Integer -> Integer
pub fns: Integer -> Vec<Integer -> Integer>
pub srcs: Integer -> Vec<Src>
pub open: Integer -> Vec<Table>
pub pick: a -> a";

/// Every member bound but `echo`. The members whose replies hold a
/// callable or a resource are bound too, so only the gate can refuse a
/// run that reaches them; their handlers never run.
const BOUND: [&str; 9] = [
    "args", "ls", "cat", "env", "good", "pick", "fns", "srcs", "open",
];

/// Calls received by handlers, grouped by member name.
#[derive(Default)]
struct Host {
    calls: Vec<&'static str>,
}

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations.module("fs", FS).unwrap();
    declarations
}

/// The reply of member `name`; `entry` is the `Entry` meaning's index.
fn answer(name: &str, arguments: &[Value], entry: Option<usize>) -> Value {
    let text = |text: &str| Value::Text(Rc::new(text.to_owned()));
    let record = |name: &str, size: i64| {
        Value::Record(Rc::new(Record {
            meaning: entry.expect("an Entry reply"),
            constructor: 0,
            fields: vec![text(name), Value::Int(size)],
        }))
    };
    match name {
        "args" => Value::Seq(Rc::new(vec![text("units"), text("b")])),
        "ls" => Value::Seq(Rc::new(vec![
            record("big.log", 2_000_000),
            record("empty", 0),
            record("mid.txt", 50),
        ])),
        "cat" => text("one two three\nfour five\n\nsix"),
        "env" => match &arguments[0] {
            Value::Text(key) => Value::Int(i64::try_from(key.len()).unwrap()),
            other => panic!("env {other:?}"),
        },
        "good" | "pick" => arguments[0].clone(),
        // Opaque `Src` values, tagged as the Host built them.
        "srcs" => Value::Seq(Rc::new(vec![Value::Int(7), text("s")])),
        other => panic!("member {other} is never answered"),
    }
}

/// The `Entry` meaning inside a reply type such as `Vec<Entry>`.
fn entry_in(ty: &hir::Type) -> Option<usize> {
    match ty {
        hir::Type::Meaning { index, arguments } => {
            arguments.first().map_or(Some(*index), entry_in)
        }
        _ => None,
    }
}

fn offers() -> Rc<Offers<'static, Host, Reply>> {
    let checked_declarations =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let offer_rows = BOUND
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
                    let entry = (name == "ls")
                        .then(|| entry_in(call.result()))
                        .flatten();
                    Reply::Value(Ok(answer(name, call.arguments(), entry)))
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

/// `text` checked as one line of a fresh checked session.
fn produce(text: &str) -> CheckedReport {
    let mut session = CheckedSession::new(
        header(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let Outcome::Done(report) = session.line(text) else {
        panic!("no file modules are used")
    };
    report.unwrap()
}

fn compile(text: &str) -> Executable {
    let report = produce(text);
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().expect("the line checks")
}

/// The ordinary Machine answering with the same host, and its calls.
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
        let (name, entry) = {
            let tables = program.tables.borrow();
            let entry = tables
                .meanings
                .iter()
                .position(|meaning| meaning.label == "Entry");
            (tables.declarations[declaration].label.clone(), entry)
        };
        let value = answer(&name, &arguments, entry);
        calls.push(name);
        outcome = machine.reply(&program, Reply::Value(Ok(value)));
    }
    let Outcome::Done(result) = outcome else {
        panic!("only host calls are requested")
    };
    (result, calls)
}

/// Admitted by `begin` and `run`, driven to its end through the real
/// handlers, and equal to the ordinary Machine: result and calls.
fn assert_admitted(text: &str) {
    let text = format!("use fs\n{text}");
    let code = compile(&text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(), Some(10_000_000));
    machine.begin(&code, limits).expect(&text);
    let mut machine = CheckedMachine::new(offers(), Some(10_000_000));
    let mut host = Host::default();
    let mut outcome = machine.run(&code, limits).expect(&text);
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let (result, calls) = ordinary(&text);
    assert!(result.is_ok(), "{text}: {result:?}");
    assert_eq!(outcome, Outcome::Done(result), "{text}");
    assert_eq!(host.calls, calls, "{text}");
}

/// How a negative is refused.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// The graph cannot prove the run.
    Incomplete,
    /// The run reaches the unbound `echo`.
    MissingMember,
}

/// Refused by `begin` and `run` with `kind` before any handler ran: no
/// `good`.
fn assert_refused(text: &str, kind: Refusal) {
    let text = format!("use fs\n{text}");
    let code = compile(&text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(), Some(10_000_000));
    let begun = machine.begin(&code, limits);
    let matched = match kind {
        Refusal::Incomplete => {
            matches!(begun, Err(RunError::Incomplete { .. }))
        }
        Refusal::MissingMember => {
            matches!(begun, Err(RunError::MissingMember { .. }))
        }
    };
    assert!(matched, "{text}: {kind:?} expected, {begun:?}");
    let ran = machine.run(&code, limits);
    assert_eq!(ran.err(), begun.err(), "{text}");
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, limits).is_err());
    assert!(host.calls.is_empty(), "{text}");
}

// The Standard script shapes that read reply data (dogfood and examples).

#[test]
fn reply_vectors_feed_natives() {
    // csv-sum, du, grep-log, rename-plan, rm-old, todos: `first cli.args`.
    assert_admitted("col = first fs.args || \"\"\ncol");
    assert_admitted("g = fs.good 1\ndir = first fs.args || \".\"\nlen dir");
    // 05-modules: `first` and `map .name` over a reply.
    assert_admitted("fs.ls \"x\" | map .name | first");
}

#[test]
fn reply_records_are_read_by_field() {
    // 01-files: `filter (e => e.size > ...)`, `sort -by .size`, `map .name`.
    assert_admitted(
        "fs.ls \"x\" | filter (e => e.size > 10) | sort -by .size -desc | take 1 | map .name",
    );
    // 02-outcomes: `e.size == 0`.
    assert_admitted("fs.ls \"x\" | map (e => e.size == 0)");
    // 01-files: a curried global as the filter.
    assert_admitted(
        "older = n e => e.size > n * 10\nfs.ls \"x\" | filter (older 2) | map .name",
    );
    // du: a global over sorted entries, `show` of a field, `sum`.
    assert_admitted(
        "entries = fs.ls \"x\" | sort -by .size -desc\nrow = e => join \"\\t\" [show e.size, e.name]\ntotal = show (entries | map .size | sum)\njoin \"\\n\" [entries | map row | join \"\\n\", total]",
    );
}

#[test]
fn reply_text_feeds_text_natives() {
    // 04-text: `lines | map words` over a reply string.
    assert_admitted(
        "fs.cat \"f\" | lines | map words | flatten | filter (w => (len w) > 3) | len",
    );
    // csv-sum: a fold whose accumulator collects reply-derived cells.
    assert_admitted(
        "empty = to<Vec<String>> []\nstep = (k, acc) row => (k + 1, if k == 0 { acc } else { acc | concat (to<Vec<String>> [row]) })\n(_, cells) = fs.cat \"f\" | lines | fold (0, empty) step\ncells | len",
    );
}

#[test]
fn callbacks_over_reply_data_are_traced() {
    // Each element reaches a Host call inside the callback: counted the
    // same as the ordinary Machine.
    assert_admitted("fs.args | map (a => fs.env a) | sum");
    assert_admitted("fs.ls \"x\" | filter (e => (fs.env e.name) > 5) | len");
    assert_admitted("fs.args | fold 0 (n a => n + (fs.env a))");
    // A concrete instance of a generic member is data-only.
    assert_admitted("fs.pick [1, 2, 3] | map (n => n + 1) | sum");
}

// Negatives: an earlier `good` must not run.

#[test]
fn callbacks_over_reply_data_reach_their_members() {
    // `echo` is not bound: the callback over reply elements is entered.
    for text in [
        "g = fs.good 1\nfs.args | map (a => fs.echo (len a)) | sum",
        "g = fs.good 1\nfs.ls \"x\" | filter (e => (fs.echo e.size) > 1) | len",
        "g = fs.good 1\nfs.ls \"x\" | sort -by (e => fs.echo e.size) | len",
    ] {
        assert_refused(text, Refusal::MissingMember);
    }
}

#[test]
fn callbacks_over_reply_data_are_proved_inside() {
    // Every member is bound; the callback body calls a callable out of a
    // reply, which the gate refuses only once it enters the callback.
    for text in [
        "g = fs.good 1\nfs.args | map (a => (first (fs.fns 1) || (x => x)) (len a)) | sum",
        "g = fs.good 1\nfs.ls \"x\" | filter (e => ((first (fs.fns 1) || (x => x)) e.size) > 1) | len",
        "g = fs.good 1\nfs.ls \"x\" | sort -by (e => (first (fs.fns 1) || (x => x)) e.size) | len",
        "g = fs.good 1\nfs.args | fold 0 (n a => n + ((first (fs.fns 1) || (x => x)) (len a)))",
    ] {
        assert_refused(text, Refusal::Incomplete);
    }
}

#[test]
fn callables_inside_reply_data_stay_refused() {
    assert_refused(
        "g = fs.good 1\nf = first (fs.fns 1) || (x => x)\nf 2",
        Refusal::Incomplete,
    );
    assert_refused(
        "g = fs.good 1\nfs.fns 1 | map (f => f 2) | sum",
        Refusal::Incomplete,
    );
}

#[test]
fn resources_inside_reply_data_stay_refused() {
    assert_refused("g = fs.good 1\nfs.open 1 | len", Refusal::Incomplete);
}

#[test]
fn opaque_values_inside_reply_data_are_carried() {
    // No code can open a `Src`, and the callback ignores it.
    assert_admitted("g = fs.good 1\nfs.srcs 1 | map (s => 1) | sum");
}

#[test]
fn generic_replies_holding_callables_stay_refused() {
    assert_refused(
        "g = fs.good 1\nfs.pick [(x => fs.echo x)] | map (f => f 2) | sum",
        Refusal::Incomplete,
    );
}

#[test]
fn natives_over_written_items_stay_refused() {
    // A Prelude list word does not walk a written `Items` claim (whose row
    // would call the unbound `echo`): a located check error at the word,
    // so there is no executable and no handler runs.
    let bag = "type Bag: Items<Integer> { value: Integer }\nimpl Bag: Items<Integer> { fold = seed f self => f seed (fs.echo self.value) }\nb = Bag 2\ng = fs.good 1\n";
    for word in ["take 1", "reverse", "drop 0"] {
        let text = format!("use fs\n{bag}b | {word} | len");
        let report = produce(&text);
        let name = word.split(' ').next().unwrap();
        assert!(
            format!("{:?}", report.diagnostics())
                .contains(&format!("not walked by `{name}`")),
            "{text}: {:?}",
            report.diagnostics()
        );
        assert!(report.into_executable().is_none(), "{text}");
    }
}
