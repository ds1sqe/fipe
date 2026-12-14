//! Walks the graph models from static information instead of refusing
//! them: a native or derived `show`, `==` or `cmp` walk that meets a written
//! row at a data-only value, a free `read` into a type with a written `read`
//! row, a local checked by a non-function entry (`n: I64 = ...`), and a
//! global main stores, read by code that runs after main returned (main's
//! result applied to the input). Each admitted run is driven through a
//! counting host and equals the ordinary Machine. The same shapes carrying
//! a callable, a generic instance, an early read of a stored callable or an
//! unbound member stay refused before the first effect.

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
    vm::{Fault, Machine},
};
use std::rc::Rc;

const FS: &str = "\
pub args: Vec<String>
pub good: Integer -> Integer
pub echo: Integer -> Integer
pub fns: Integer -> Vec<Integer -> Integer>
pub type resource Table
pub open: Integer -> Table";

/// Every member bound but `echo`. `fns` and `open` are bound so that only
/// the gate can refuse a run reaching them; their handlers never run.
const BOUND: [&str; 4] = ["args", "good", "fns", "open"];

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

fn answer(name: &str, arguments: &[Value]) -> Value {
    match name {
        "args" => Value::Seq(Rc::new(vec![Value::text("b"), Value::text("c")])),
        "good" => arguments[0].clone(),
        other => panic!("member {other} is never answered"),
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
                    Reply::Value(Ok(answer(name, call.arguments())))
                },
            )
        })
        .collect();
    Rc::new(
        Offers::new(checked_declarations, offer_rows, OfferLimits::default())
            .unwrap(),
    )
}

fn compile(text: &str) -> Executable {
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
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report.into_executable().expect("the line checks")
}

/// The ordinary Machine answering with the same host, and its calls.
fn ordinary(
    text: &str,
    input: Option<&str>,
) -> (Result<Value, Fault>, Vec<String>) {
    let ast = fipe::parse::parse(fipe::lex::lex(text)).unwrap();
    let unit =
        check::check(&ast, &header(), &[], check::Options::default()).unwrap();
    let program = fipe::check::program(&unit);
    let mut machine = Machine::new(Some(10_000_000));
    let mut calls = Vec::new();
    let mut outcome = match input {
        Some(input) => machine
            .run_with_input(&program, Value::text(input))
            .unwrap(),
        None => machine.run(&program),
    };
    while let Outcome::Request(Request::Call {
        declaration,
        arguments,
        ..
    }) = outcome
    {
        let name = program.tables.borrow().declarations[declaration]
            .label
            .clone();
        let value = answer(&name, &arguments);
        calls.push(name);
        outcome = machine.reply(&program, Reply::Value(Ok(value)));
    }
    let Outcome::Done(result) = outcome else {
        panic!("only host calls are requested")
    };
    (result, calls)
}

/// Admitted, driven to its end through the real handlers, and equal to the
/// ordinary Machine: result and calls. With `input`, main's result is
/// applied to it.
fn assert_admitted_with(text: &str, input: Option<&str>) {
    let (text, result) = assert_runs_equal(text, input);
    assert!(result.is_ok(), "{text}: {result:?}");
}

/// Admitted and equal to the ordinary Machine, a Fault included: the
/// line's text and the shared result.
fn assert_runs_equal(
    text: &str,
    input: Option<&str>,
) -> (String, Result<Value, Fault>) {
    let text = format!("use fs\n{text}");
    let code = compile(&text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(), Some(10_000_000));
    let mut host = Host::default();
    let mut outcome = match input {
        Some(input) => machine
            .run_with_input(&code, Value::text(input), limits)
            .expect(&text),
        None => machine.run(&code, limits).expect(&text),
    };
    while let Outcome::Request(_) = outcome {
        let (call, reply) =
            machine.dispatch(&mut host, limits).unwrap().into_parts();
        outcome = machine.reply(&call, reply, limits).unwrap();
    }
    let (result, calls) = ordinary(&text, input);
    assert_eq!(outcome, Outcome::Done(result.clone()), "{text}");
    assert_eq!(host.calls, calls, "{text}");
    (text, result)
}

fn assert_admitted(text: &str) {
    assert_admitted_with(text, None);
}

/// How a negative is refused.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// The graph cannot prove the run.
    Incomplete,
    /// The run reaches the unbound `echo`.
    MissingMember,
}

/// Refused with `kind` before any handler ran, so the earlier `good` of
/// each negative never runs.
fn assert_refused_with(text: &str, input: Option<&str>, kind: Refusal) {
    let text = format!("use fs\n{text}");
    let code = compile(&text);
    let limits = RunLimits::default();
    let mut machine = CheckedMachine::new(offers(), Some(10_000_000));
    let ran = match input {
        Some(input) => machine
            .run_with_input(&code, Value::text(input), limits)
            .map(|_| ()),
        None => machine.run(&code, limits).map(|_| ()),
    };
    let matched = match kind {
        Refusal::Incomplete => matches!(ran, Err(RunError::Incomplete { .. })),
        Refusal::MissingMember => {
            matches!(ran, Err(RunError::MissingMember { .. }))
        }
    };
    assert!(matched, "{text}: {kind:?} expected, {ran:?}");
    let mut host = Host::default();
    assert!(machine.dispatch(&mut host, limits).is_err());
    assert!(host.calls.is_empty(), "{text}");
}

fn assert_refused(text: &str, kind: Refusal) {
    assert_refused_with(text, None, kind);
}

const POINT: &str = "\
type P: Eq & Ord & Show & Read { x: Integer, y: Integer }
impl P: Show { show = self => join \",\" [show self.x, show (fs.good self.y)] }
impl P: Eq { eq = other self => (fs.good self.x) == other.x }
impl P: Ord { cmp = other self => (fs.good self.x).cmp other.x }
impl P: Read { read = s => Ok (P (len (fs.good 1 | show)) (len s)) }
";

// The written rows a walk meets at data-only values (03-types).

#[test]
fn native_walks_enter_written_rows_of_data_only_values() {
    // The root, below a tuple, a vector and another record: each row's
    // Host call is traced and counted.
    for tail in [
        "show (P 1 2)",
        "show (P 1 2, 3)",
        "show [P 1 2, P 3 4]",
        "(P 1 2) == (P 1 3)",
        "[P 1 2] == [P 1 2]",
        "(P 1 2).cmp (P 2 2)",
    ] {
        assert_admitted(&format!("{POINT}{tail}"));
    }
}

#[test]
fn derived_walks_enter_written_rows_below_their_root() {
    let derived = "type W: Eq & Ord & Show { p: P, n: Integer }\n";
    for tail in ["show (W (P 1 2) 3)", "(W (P 1 2) 3) == (W (P 1 2) 3)"] {
        assert_admitted(&format!("{POINT}{derived}{tail}"));
    }
}

#[test]
fn free_reads_enter_a_written_read_row() {
    assert_admitted(&format!("{POINT}\"abc\" | read<P> |: show || \"no\""));
}

// A local checked by an entry keeps its value (04-text).

#[test]
fn entry_checked_locals_keep_their_source() {
    assert_admitted("n: I64 = round 2.5\nshow n");
    assert_admitted("port: U16 = \"8080\"\nport + 1");
    assert_admitted("xs: Vec<String> = fs.args\nxs | map len | sum");
}

#[test]
fn members_of_entry_checked_arrays_are_admitted() {
    // The array enters the member's `self`; the access itself enters
    // nothing, so no entry stands at the closure it lowers to.
    for tail in [
        "a.map (x => x * 3)",
        "a.fold 0 (n x => n + (fs.good x))",
        "a.len",
    ] {
        assert_admitted(&format!(
            "g = fs.good 1\na: [U16; 2] = [1, 2]\n{tail}"
        ));
    }
}

#[test]
fn entries_at_callable_locals_stay_refused() {
    // `p` holds a callable beside its entry-checked part: the gate does
    // not read a callable through the entry of the local holding it.
    let run = |part: &str| {
        format!(
            "g = fs.good 1\nmk = n => (n, (x => fs.good x))\nrun = k => {{\n    p: {part} * (Integer -> Integer) = mk k\n    p | {{ (_, f) => f 2 }}\n}}\nrun g"
        )
    };
    assert_refused(&run("U8"), Refusal::Incomplete);
    // Without the entry the same run is admitted.
    assert_admitted(&run("Integer"));
}

// A method on a literal receiver (`(1).div 0`, `"ab".len`) keeps its
// checked Dispatch, so lowering creates the selected Declared row's receiver
// adapter as a closure and calls it at once. The adapter holds the caller's
// full callable where its result belongs; entering it peels that callable,
// as the VM does.

#[test]
fn methods_on_literal_receivers_enter_their_adapter() {
    for tail in [
        "(1).div 1",
        "(7).rem 2",
        "(1.5).floor",
        "(\"ab\").len",
        "\"ab\".len",
        "('a').show",
        "(()).show",
        "((1, 2)).show",
        "(1).show.len",
        "((1).div 1).rem 2",
        "f = (7).rem\nf 2",
        "h = n => (\"abc\".len) + n\nh 1",
        "fs.good ((8).div 2)",
        "(\"ab\".len) + (fs.good 1)",
        "type P: Show { x: Integer }\nimpl P: Show { show = self => (self.x).show }\nshow (P 1)",
    ] {
        assert_admitted(tail);
    }
    // The ordinary Machine's fault, equal.
    for tail in ["(1).div 0", "(fs.good 1).div 0", "(7).rem 0"] {
        let (text, result) = assert_runs_equal(tail, None);
        assert!(result.is_err(), "{text}: {result:?}");
    }
}

#[test]
fn methods_on_literal_receivers_reach_their_members() {
    assert_refused(
        "g = fs.good 1\n(\"ab\".len) + (fs.echo 1)",
        Refusal::MissingMember,
    );
    assert_refused("g = fs.good 1\n(fs.echo 1).div 2", Refusal::MissingMember);
}

// Globals main stores, read after main returned (grep-log, csv-sum).

#[test]
fn input_code_reads_globals_main_stored() {
    // grep-log: a function of the input reads a global main stored.
    assert_admitted_with(
        "pat = first fs.args || \"\"\nhit = l => (len (split pat l)) > 1\nlog => log | lines | filter hit | len",
        Some("abc\nxbx\nb"),
    );
    // csv-sum: a fold step and its seed are globals main stored.
    assert_admitted_with(
        "empty = to<Vec<String>> []\nstep = at (k, acc) row => (k + 1, if k == at { acc } else { acc | concat (to<Vec<String>> [row]) })\ntext => {\n    (_, cells) = text | lines | fold (0, empty) (step 0)\n    cells | len\n}",
        Some("h\na\nb"),
    );
    // A stored callable reaching a Host call is traced.
    assert_admitted_with(
        "f = n => fs.good n\nt => f (t | lines | len)",
        Some("abc"),
    );
}

// Negatives: an earlier `good` must not run.

#[test]
fn written_rows_at_callable_values_stay_refused() {
    let callable = "type Q: Show { f: Integer -> Integer }\nimpl Q: Show { show = self => show (self.f 1) }\ng = fs.good 1\n";
    assert_refused(&format!("{callable}show (Q fs.good)"), Refusal::Incomplete);
    assert_refused(
        &format!("{callable}show [Q (x => x)]"),
        Refusal::Incomplete,
    );
}

#[test]
fn written_rows_at_resource_values_stay_refused() {
    let resource = "type R: Show { t: fs.Table }\nimpl R: Show { show = self => \"r\" }\ng = fs.good 1\n";
    assert_refused(
        &format!("{resource}show (R (fs.open 1))"),
        Refusal::Incomplete,
    );
}

#[test]
fn written_rows_at_generic_instances_stay_refused() {
    let generic = "type B<T>: Show { v: T }\nimpl B<a>: Show { show = self => \"b\" }\ng = fs.good 1\n";
    assert_refused(&format!("{generic}show (B 1)"), Refusal::Incomplete);
}

#[test]
fn written_rows_reach_their_members() {
    let echo = "type E: Eq & Show & Read { x: Integer }\nimpl E: Show { show = self => show (fs.echo self.x) }\nimpl E: Eq { eq = other self => (fs.echo self.x) == other.x }\nimpl E: Read { read = s => Ok (E (fs.echo 1)) }\ng = fs.good 1\n";
    for tail in [
        "show (E 1)",
        "show [(E 1, 2)]",
        "(E 1) == (E 2)",
        "\"1\" | read<E> |: show || \"no\"",
    ] {
        assert_refused(&format!("{echo}{tail}"), Refusal::MissingMember);
    }
}

#[test]
fn written_rows_in_code_the_run_never_enters_add_no_members() {
    // `f` is returned, not called: its walk's row, which calls the unbound
    // `echo`, is not part of this run.
    assert_admitted(
        "type E: Show { x: Integer }\nimpl E: Show { show = self => show (fs.echo self.x) }\ng = fs.good 1\nf: Integer -> String = k => show (E k)\nf",
    );
}

#[test]
fn data_only_stored_globals_are_read_by_code_main_calls() {
    // Main itself calls the reader. `pat` is data-only: it holds no code
    // whenever it is read.
    assert_admitted_with(
        "g = fs.good 1\npat = first fs.args || \"\"\nhit = l => len (split pat l)\nn = hit \"abc\"\nlog => n + (log | lines | map hit | sum)",
        Some("a"),
    );
    assert_admitted(
        "g = fs.good 1\npat = first fs.args || \"\"\nhit = l => len (split pat l)\nhit \"abc\"",
    );
}

#[test]
fn stored_callables_read_before_main_returned_stay_refused() {
    // Main itself calls the reader of the stored closure `f`, so the read
    // may precede the store.
    let stored = "g = fs.good 1\nmk = a => {\n    x => fs.good (a + x)\n}\nf: Integer -> Integer = mk 2\ncall = n => f n\n";
    assert_refused_with(
        &format!("{stored}n = call 1\nt => n + (call (t | lines | len))"),
        Some("a"),
        Refusal::Incomplete,
    );
    // Without an input, nothing runs after main.
    assert_refused(&format!("{stored}call 1"), Refusal::Incomplete);
}

#[test]
fn stored_containers_of_callables_read_before_main_returned_stay_refused() {
    for stored in [
        "type R { f: Integer -> Integer, n: Integer }\nr = R (x => fs.good x) 5\ncall = n => r.f n\ncall 1",
        "t = (6, (x => fs.good x))\nget = n => t | { (_, f) => f }\n(get 0) 1",
        "functions = [(x => fs.good x)]\ncall = n => functions | map (f => f n) | sum\ncall 1",
        "type Box<T> { v: T }\nk: Box<Integer -> Integer> = Box (x => fs.good x)\nget = n => k\n(get 0).v 1",
    ] {
        assert_refused(&format!("g = fs.good 1\n{stored}"), Refusal::Incomplete);
        let missing = stored.replace("fs.good", "fs.echo");
        assert_refused(&format!("g = fs.good 1\n{missing}"), Refusal::MissingMember);
    }
}

#[test]
fn stored_globals_holding_reply_callables_stay_refused() {
    assert_refused_with(
        "g = fs.good 1\nf = first (fs.fns 1) || (x => x)\nt => f (t | lines | len)",
        Some("abc"),
        Refusal::Incomplete,
    );
}

#[test]
fn stored_globals_reach_their_members() {
    assert_refused_with(
        "g = fs.good 1\nf = n => fs.echo n\nt => f (t | lines | len)",
        Some("abc"),
        Refusal::MissingMember,
    );
}
