//! Values another module stores: a read of `helper.n` sees what the init of
//! `helper` stored in this run or an earlier one, and nothing that an init
//! which did not end had stored.

use fipe::admit::{
    CheckedAccepted, CheckedDeclarations, CheckedMachine, CheckedSession,
    Executable, HostCall, Limits, Offer, OfferLimits, Offers, ProducerLimits,
    RunError, RunLimits, TransferLimits, Transport,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    value::{Reason, Value},
    vm::Fault,
};
use std::rc::Rc;

/// The arguments of each Host call.
type Calls = Vec<i64>;
/// Stands for a call of `turn` among the arguments.
const TURN: i64 = -1;
/// Stands for a call of `keep`.
const KEEP: i64 = -2;
type Machine = CheckedMachine<'static, Calls, Reply>;

fn header() -> Declarations {
    let mut declarations = Declarations::new();
    declarations
        .module(
            "net",
            "pub tcp: Integer -> Integer\npub turn: () -> Integer\npub keep: Result<Integer, Integer -> Integer> -> Result<Integer, Integer -> Integer>",
        )
        .unwrap();
    declarations
}

/// `tcp` adds 1000, when it is offered; `turn` counts its own calls from 0;
/// `keep` gives its argument back.
fn offers(offered: bool) -> Rc<Offers<'static, Calls, Reply>> {
    let checked =
        CheckedDeclarations::check(&header(), &[], Limits::default()).unwrap();
    let rows = checked
        .members()
        .iter()
        .enumerate()
        .filter(|(_, source)| offered || source.member.name != "tcp")
        .map(|(index, _)| {
            Offer::new(
                checked.declaration(index).unwrap(),
                Transport::Value,
                |calls: &mut Calls, call: HostCall<'_>| {
                    if let [kept @ Value::Record(_)] = call.arguments() {
                        calls.push(KEEP);
                        return Reply::Value(Ok(kept.clone()));
                    }
                    let [Value::Int(n)] = call.arguments() else {
                        let turns = calls.iter().filter(|n| **n == TURN);
                        let turn = i64::try_from(turns.count()).unwrap();
                        calls.push(TURN);
                        return Reply::Value(Ok(Value::Int(turn)));
                    };
                    calls.push(*n);
                    Reply::Value(Ok(Value::Int(n + 1000)))
                },
            )
        })
        .collect();
    Rc::new(Offers::new(checked, rows, OfferLimits::default()).unwrap())
}

struct Run {
    source: CheckedSession,
    files: Vec<(&'static str, String)>,
    machine: Machine,
    calls: Calls,
}

impl Run {
    fn new(offered: bool, files: &[(&'static str, &str)]) -> Self {
        Self {
            source: CheckedSession::new(
                header(),
                check::Options::default(),
                Limits::default(),
                ProducerLimits::default(),
            )
            .unwrap(),
            files: files.iter().map(|(n, t)| (*n, (*t).into())).collect(),
            machine: CheckedMachine::new(offers(offered), None),
            calls: Vec::new(),
        }
    }

    fn line(
        &mut self,
        text: &str,
        input: Option<Value>,
    ) -> Result<Value, RunError> {
        self.end(text, input).map(Result::unwrap)
    }

    fn end(
        &mut self,
        text: &str,
        input: Option<Value>,
    ) -> Result<Result<Value, Fault>, RunError> {
        let code = self.code(text);
        let Some(input) = input else {
            return self.again(&code);
        };
        let limits = RunLimits::default();
        let outcome = self.machine.run_with_input(&code, input, limits)?;
        finish(&mut self.machine, &mut self.calls, outcome)
    }

    /// Run the code of a line that was checked before.
    fn again(
        &mut self,
        code: &Executable,
    ) -> Result<Result<Value, Fault>, RunError> {
        let outcome = self.machine.run(code, RunLimits::default())?;
        finish(&mut self.machine, &mut self.calls, outcome)
    }

    fn code(&mut self, text: &str) -> Executable {
        self.accepted(text).1
    }

    /// The code of a line, and what withdraws the line.
    fn accepted(&mut self, text: &str) -> (CheckedAccepted, Executable) {
        let mut outcome = self.source.line(text);
        let report = loop {
            outcome = match outcome {
                Outcome::Request(Request::File { stem }) => {
                    let file = self
                        .files
                        .iter()
                        .find(|(name, _)| *name == stem)
                        .map(|(_, text)| text.clone());
                    self.source.reply(Reply::File(file)).unwrap()
                }
                Outcome::Request(other) => panic!("{text}: {other:?}"),
                Outcome::Done(report) => break report.unwrap(),
            };
        };
        assert!(
            report.diagnostics().is_empty(),
            "{text}: {:?}",
            report.diagnostics()
        );
        let accepted = report.accepted().unwrap().clone();
        (accepted, report.into_executable().unwrap())
    }

    /// Run `text` up to its Host call number `calls` and leave that call
    /// without a reply.
    fn stop_at(&mut self, text: &str, calls: usize) {
        let code = self.code(text);
        let limits = RunLimits::default();
        let mut outcome = self.machine.run(&code, limits).unwrap();
        for _ in 1..calls {
            assert!(matches!(outcome, Outcome::Request(_)));
            let dispatched =
                self.machine.dispatch(&mut self.calls, limits).unwrap();
            let (call, reply) = dispatched.into_parts();
            outcome = self.machine.reply(&call, reply, limits).unwrap();
        }
        assert!(matches!(outcome, Outcome::Request(_)));
    }
}

const fn missing<T>(result: &Result<T, RunError>) -> bool {
    matches!(result, Err(RunError::MissingMember { .. }))
}

/// Drive a started run to its end.
fn finish(
    machine: &mut Machine,
    calls: &mut Calls,
    mut outcome: Outcome<Result<Value, Fault>>,
) -> Result<Result<Value, Fault>, RunError> {
    let limits = RunLimits::default();
    loop {
        match outcome {
            Outcome::Done(result) => return Ok(result),
            Outcome::Request(_) => {
                let (call, reply) =
                    machine.dispatch(calls, limits)?.into_parts();
                outcome = machine.reply(&call, reply, limits)?;
            }
        }
    }
}

const PLUS: &str = "plus = a b => a + b\n";

#[test]
fn a_value_another_module_stored_is_followed() {
    for (helper, main, value) in [
        ("pub n: Integer = 3", "helper.n + 1", 4),
        ("pub n = len \"abc\"", "helper.n + 1", 4),
        ("k = 4\npub f: Integer -> Integer = x => x + k", "helper.f 3", 7),
        ("pub xs: Vec<Integer> = [1, 2]", "helper.xs | map (x => x + 1) | sum", 5),
        ("pub xs = [1, 2] | map (x => x + 1)", "len helper.xs", 2),
        (
            "pub xs: Vec<Integer> = [1, 2]\npub go: () -> Integer = () => xs | sum",
            "helper.go ()",
            3,
        ),
        ("pub s: Show = 4", "len helper.s.show", 1),
        // A stored function, made by a call and by a choice.
        (&format!("{PLUS}pub k: Integer -> Integer = plus 1"), "helper.k 2", 3),
        (
            &format!("{PLUS}pub k: Integer -> Integer = if (len \"abc\") > 3 {{ plus 1 }} else {{ plus 2 }}"),
            "helper.k 2",
            4,
        ),
        ("pub type R { pub f: Integer -> Integer }\npub r = R (x => x + 1)", "helper.r.f 2", 3),
    ] {
        let mut run = Run::new(false, &[("helper", helper)]);
        assert_eq!(
            run.line(&format!("use helper\n{main}"), None),
            Ok(Value::Int(value)),
            "{helper}: {main}"
        );
    }
}

#[test]
fn a_stored_function_lists_its_host_call() {
    let helper = "use net\nask = a b => a + (net.tcp b)\npub k: Integer -> Integer = ask 1";
    let main = "use helper\nhelper.k 2";
    let mut run = Run::new(true, &[("helper", helper)]);
    assert_eq!(run.line(main, None), Ok(Value::Int(1003)));
    assert_eq!(run.calls, [2]);
    // A function that main only gives back may be called later.
    for main in [main, "use helper\nhelper.k", "use helper\n[helper.k]"] {
        let mut run = Run::new(false, &[("helper", helper)]);
        let refused = run.line(main, None);
        assert!(missing(&refused), "{main}: {refused:?}");
    }
}

#[test]
fn a_packed_value_another_module_stored_lists_the_calls_of_its_row() {
    let helper = "use net\npub type T: Show { n: Integer }\nimpl T: Show { show = self => show (net.tcp self.n) }\npub s: Show = T 1";
    let main = "use helper\nshow helper.s";
    let mut run = Run::new(true, &[("helper", helper)]);
    assert_eq!(run.line(main, None), Ok(Value::text("1001")));
    assert_eq!(run.calls, [1]);
    let mut run = Run::new(false, &[("helper", helper)]);
    let refused = run.line(main, None);
    assert!(missing(&refused), "{refused:?}");
}

#[test]
fn a_module_reads_another_in_either_order_of_use() {
    let one = format!("use two\n{PLUS}pub k: Integer -> Integer = plus two.b\npub a = two.j 1");
    let two = format!(
        "{PLUS}pub b = len \"abc\"\npub j: Integer -> Integer = plus b"
    );
    for uses in ["use one\nuse two", "use two\nuse one"] {
        let mut run = Run::new(false, &[("one", &one), ("two", &two)]);
        let text = format!("{uses}\n(one.k 1) + one.a + (two.j 1)");
        assert_eq!(run.line(&text, None), Ok(Value::Int(12)), "{uses}");
    }
}

/// Nothing but the init of the module stores the value, so what runs before
/// the read does not change it.
#[test]
fn a_call_or_a_test_before_the_read_keeps_the_value() {
    let helper = format!("{PLUS}pub k: Integer -> Integer = plus 1\npub zero: () -> Integer = () => (k 0) - (k 0)");
    for (read, value) in [
        ("x = helper.zero ()\nx + (helper.k 2)", 3),
        ("5 | { P p => helper.k 2, _ => 0 }", 3),
        ("0 | { P p => 0, _ => helper.k 2 }", 3),
    ] {
        let read = format!("type P: Integer where self > 0\n{read}");
        let mut run = Run::new(false, &[("helper", &helper)]);
        let text = format!("use helper\n{read}");
        assert_eq!(run.line(&text, None), Ok(Value::Int(value)), "{read}");
        // The init ran with an earlier line.
        let mut run = Run::new(false, &[("helper", &helper)]);
        run.line("use helper\n1", None).unwrap();
        assert_eq!(run.line(&read, None), Ok(Value::Int(value)), "{read}");
    }
}

/// The Fault of a read of `k` before the init stored it.
fn unset(end: &Result<Value, Fault>) -> bool {
    end.as_ref().is_err_and(|fault| {
        fault.reason
            == Reason::Message(
                "`k` has no value: the line that stores it did not run to its end".into(),
            )
    })
}

/// An `impl` block is collected before the lines run, so its row may be
/// walked before the line that stores the global it reads. The trace still
/// names what the stored function calls.
#[test]
fn a_read_before_the_value_is_stored_ends_the_run() {
    let helper = |line: &str, k: &str, body: &str| {
        format!("use net\nask = a b => a + (net.tcp b)\nplus = a b => a + b\npub type T: Show {{ pub n: Integer }}\nsent = net.turn ()\n{line}\n{k}\nimpl T: Show {{ show = self => show ({body}) }}\npub w = 1")
    };
    for (k, body, calls) in [
        ("k: Integer -> Integer = ask 1", "k self.n", true),
        ("k: Integer -> Integer = plus 1", "k self.n", false),
        ("k = len \"abc\"", "k + self.n", false),
    ] {
        let early = helper("pub v = show (T 1)", k, body);
        for main in ["helper.v", "helper.w + 1", "show (helper.T 1)"] {
            let text = format!("use helper\n{main}");
            let mut run = Run::new(true, &[("helper", &early)]);
            let end = run.end(&text, None).unwrap();
            assert!(unset(&end), "{k}: {main}: {end:?}");
            assert_eq!(run.calls, [TURN], "{k}: {main}");
            let mut run = Run::new(false, &[("helper", &early)]);
            let end = run.end(&text, None);
            assert_eq!(missing(&end), calls, "{k}: {main}: {end:?}");
        }
        // The same row, first walked once the value is stored.
        let late = helper("pub v = 1", k, body);
        let mut run = Run::new(true, &[("helper", &late)]);
        let value = run.line("use helper\nlen (show (helper.T 1))", None);
        assert_eq!(value, Ok(Value::Int(if calls { 4 } else { 1 })), "{k}");
    }
}

/// The first attempt passes the read by, stores `k` and ends with a fault.
/// The next one comes to the read before the store.
#[test]
fn a_read_before_the_store_sees_no_value_of_the_attempt_before() {
    let helper = "use net\npub type T: Show { pub n: Integer }\nn = net.turn ()\nask = a b => a + (net.tcp b)\nv = show (T n)\nk: Integer -> Integer = ask 1\nimpl T: Show { show = self => if self.n == 0 { \"\" } else { show (k 1) } }\nz = 1 / n";
    let mut run = Run::new(true, &[("helper", helper)]);
    assert!(!unset(&run.end("use helper\n1", None).unwrap()));
    let end = run.end("2", None).unwrap();
    assert!(unset(&end), "{end:?}");
    assert_eq!(run.calls, [TURN, TURN]);
    let mut run = Run::new(false, &[("helper", helper)]);
    assert!(missing(&run.end("use helper\n1", None)));
}

/// The first attempt stores `plain` in `k`, the next one `ask`, which calls
/// `tcp`. `n` is 0 in the first attempt only.
const TWICE: &str = "use net\nplain: Integer -> Integer = x => x\nask: Integer -> Integer = x => net.tcp x\npub n = net.turn ()\npub k: Integer -> Integer = if n == 0 { plain } else { ask }\npub zero: () -> Integer = () => 0\n";

#[test]
fn an_init_that_runs_again_is_read_anew() {
    let helper = format!("{TWICE}z = 1 / n");
    for read in [
        "helper.k 2",
        "x = helper.zero ()\nx + (helper.k 2)",
        "f = u => { x = helper.zero ()\nx + (helper.k 2) }\nf ()",
    ] {
        let mut run = Run::new(true, &[("helper", &helper)]);
        assert!(run.end("use helper\n1", None).unwrap().is_err());
        assert_eq!(run.line(read, None), Ok(Value::Int(1002)), "{read}");
        assert_eq!(run.calls, [TURN, TURN, 2], "{read}");
        // The init has ended now, and its value holds for later lines.
        assert_eq!(run.line(read, None), Ok(Value::Int(1002)), "{read}");
        // Without `tcp` the first attempt runs, as nothing calls `k`.
        let mut run = Run::new(false, &[("helper", &helper)]);
        assert!(run.end("use helper\n1", None).unwrap().is_err());
        assert!(missing(&run.end(read, None)), "{read}");
        assert_eq!(run.calls, [TURN], "{read}");
    }
}

/// One way to end the run that waits.
type Stop = fn(&mut Run);

/// Every way an init can stop before its end: a fault, a Host call that
/// fails, the end of the fuel, `abandon`, and another run begun in its place,
/// of a line, of a line with input, of a kept function or of kept data.
#[test]
fn an_init_that_does_not_end_leaves_no_value_to_the_next_run() {
    let limits = RunLimits::default();
    let helper = format!("{TWICE}w = net.turn ()\nz = 1 / n");
    let files: [(&str, &str); 1] = [("helper", &helper)];
    let stopped = |offered| {
        let mut run = Run::new(offered, &files);
        run.stop_at("use helper\n1", 2);
        // `plain`, `ask` and `zero` are functions and have no slot.
        assert_eq!(run.machine.globals().count(), 2);
        run
    };
    let ways: [(&str, Stop); 4] = [
        ("fault", |run| {
            let (call, reply) = run
                .machine
                .dispatch(&mut run.calls, RunLimits::default())
                .unwrap()
                .into_parts();
            let end = run.machine.reply(&call, reply, RunLimits::default());
            assert!(matches!(end, Ok(Outcome::Done(Err(_)))));
        }),
        ("failed call", |run| {
            let (call, _) = run
                .machine
                .dispatch(&mut run.calls, RunLimits::default())
                .unwrap()
                .into_parts();
            let failed = Reply::Value(Err("no".into()));
            let end = run.machine.reply(&call, failed, RunLimits::default());
            assert!(matches!(end, Ok(Outcome::Done(Err(_)))));
        }),
        ("fuel", |run| {
            run.machine.set_budget(Some(run.machine.charged()));
            let (call, reply) = run
                .machine
                .dispatch(&mut run.calls, RunLimits::default())
                .unwrap()
                .into_parts();
            let end = run.machine.reply(&call, reply, RunLimits::default());
            assert!(matches!(end, Ok(Outcome::Done(Err(_)))));
            run.machine.set_budget(None);
        }),
        ("abandon", |run| assert!(run.machine.abandon())),
    ];
    for (way, stop) in ways {
        let mut run = stopped(true);
        stop(&mut run);
        // The values can be inspected until the next run starts.
        assert!(run.machine.globals().count() >= 2, "{way}");
        run.calls.push(TURN);
        assert_eq!(run.line("helper.k 2", None), Ok(Value::Int(1002)), "{way}");
        let mut run = stopped(false);
        stop(&mut run);
        assert!(missing(&run.end("helper.k 2", None)), "{way}");
    }
    // A new run in its place. The refused one leaves the stopped run as it
    // was, with its values.
    let mut run = stopped(true);
    assert_eq!(run.line("helper.k 2", None), Ok(Value::Int(1002)));
    let mut run = stopped(true);
    let input = Some(Value::Int(1));
    let go = "go: Integer -> Integer = x => helper.k (x + 1)\ngo";
    assert_eq!(run.line(go, input.clone()), Ok(Value::Int(1002)));
    let mut run = stopped(false);
    assert!(missing(&run.end("helper.k 2", None)));
    assert!(missing(&run.end(go, input.clone())));
    assert_eq!(run.machine.globals().count(), 2);
    // The code of an earlier line, which does not hold the module.
    let mut run = Run::new(true, &files);
    let first = run.code("1");
    assert!(run.machine.run(&first, limits).is_ok());
    run.stop_at("use helper\n1", 2);
    assert!(run.machine.run(&first, limits).is_ok());
    assert_eq!(run.machine.globals().count(), 0);
    // A kept function starts the init again; kept data runs nothing.
    for (kept, input) in [("f = x => x + 1\nf", input), ("[1]", None)] {
        let mut run = Run::new(true, &files);
        run.line(kept, None).unwrap();
        let root = run.machine.retain_result().unwrap();
        run.stop_at("use helper\n1", 2);
        assert_eq!(run.machine.globals().count(), 2, "{kept}");
        let runs = input.is_some();
        let outcome = run.machine.run_root(&root, input, limits).unwrap();
        let left = if runs { 0 } else { 2 };
        assert_eq!(run.machine.globals().count(), left, "{kept}");
        assert_eq!(matches!(outcome, Outcome::Request(_)), runs, "{kept}");
        run.calls.push(TURN);
        assert_eq!(run.line("helper.k 2", None), Ok(Value::Int(1002)));
    }
}

/// A run stopped before its first step leaves the values of the modules that
/// have ended.
#[test]
fn a_run_that_did_not_start_an_init_keeps_every_value() {
    let limits = RunLimits::default();
    let mut run = Run::new(true, &[("helper", TWICE)]);
    let code = run.code("use helper\nhelper.k 2");
    assert!(run.machine.run(&code, limits).is_ok());
    let _ = run.machine.abandon();
    assert_eq!(run.line("helper.k 2", None), Ok(Value::Int(2)));
    assert_eq!(run.calls, [TURN]);
    let stored = run.machine.globals().count();
    let code = run.code("3");
    run.machine.begin(&code, limits).unwrap();
    assert!(run.machine.abandon());
    run.machine.begin(&code, limits).unwrap();
    assert_eq!(run.machine.globals().count(), stored);
    assert_eq!(run.line("helper.k 2", None), Ok(Value::Int(2)));
}

/// A kept function starts an init again, which now calls `tcp`: the values of
/// the attempt before are not what its proof reads.
#[test]
fn a_kept_function_is_proved_without_the_values_of_an_attempt() {
    let helper =
        format!("{TWICE}go: () -> Integer = () => k 2\nv = go ()\nz = 1 / n");
    let mut run = Run::new(true, &[("helper", &helper)]);
    run.line("f = x => x + 1\nf", None).unwrap();
    let root = run.machine.retain_result().unwrap();
    assert!(run.end("use helper\n1", None).unwrap().is_err());
    assert_eq!(run.calls, [TURN]);
    let limits = RunLimits::default();
    run.machine.replace_offers(offers(false), limits).unwrap();
    let refused = run.machine.run_root(&root, Some(Value::Int(1)), limits);
    assert!(missing(&refused), "{refused:?}");
}

/// An init that did not end takes no value from a module that has.
#[test]
fn a_module_that_ended_keeps_its_values_when_another_does_not() {
    let done = format!("{PLUS}pub k: Integer -> Integer = plus 1");
    let mut run = Run::new(
        false,
        &[
            ("done", &done),
            ("helper", "use net\nn = net.turn ()\nz = 1 / n"),
        ],
    );
    run.line("use done\n1", None).unwrap();
    assert!(run.end("use helper\n1", None).unwrap().is_err());
    assert_eq!(run.line("done.k 2", None), Ok(Value::Int(3)));
}

/// Only a module's value is read past a test. A line may run again and store
/// its own values anew, so its function has no known source there.
#[test]
fn a_test_before_a_read_of_a_lines_own_function_is_refused() {
    let mut run = Run::new(false, &[]);
    let line = format!(
        "{PLUS}type P: Integer where self > 0\nk: Integer -> Integer = plus 1"
    );
    run.line(&line, None).unwrap();
    assert_eq!(run.line("k 2", None), Ok(Value::Int(3)));
    let refused = run.end("5 | { P p => k 2, _ => 0 }", None);
    assert!(
        matches!(refused, Err(RunError::Incomplete { .. })),
        "{refused:?}"
    );
}

/// A row's value is computed at its first read, and not by a line. It goes
/// with the values its module stored.
#[test]
fn a_row_value_of_an_init_that_does_not_end_is_computed_again() {
    let helper = "use net\npub type T: Add & Zero { pub n: Integer }\nn = net.turn ()\nimpl T: Add { add = self other => self }\nimpl T: Zero { zero = T n }\nv: T = [] | sum\npub w: Integer = v.n\nz = 1 / n";
    let mut run = Run::new(true, &[("helper", helper)]);
    assert!(run.end("use helper\n1", None).unwrap().is_err());
    assert_eq!(run.line("helper.w", None), Ok(Value::Int(1)));
}

/// The proof leaves out the value of a row too: in the second attempt it
/// holds a function that calls `tcp`.
#[test]
fn a_row_value_of_an_init_that_does_not_end_is_not_proved() {
    let helper = "use net\npub type T: Zero { pub f: Integer -> Integer }\nn = net.turn ()\nk: Integer -> Integer = if n == 0 { x => x } else { x => net.tcp x }\nimpl T: Zero { zero = T k }\npub zz: T = T.zero\npub go: Integer -> Integer = x => T.zero.f x\nz = 1 / n";
    for read in ["helper.go 2", "helper.zz.f 2"] {
        let mut run = Run::new(true, &[("helper", helper)]);
        assert!(run.end("use helper\n1", None).unwrap().is_err());
        assert_eq!(run.line(read, None), Ok(Value::Int(1002)), "{read}");
        assert_eq!(run.calls, [TURN, TURN, 2], "{read}");
        let mut run = Run::new(true, &[("helper", helper)]);
        assert!(run.end("use helper\n1", None).unwrap().is_err());
        let limits = RunLimits::default();
        run.machine.replace_offers(offers(false), limits).unwrap();
        assert!(missing(&run.end(read, None)), "{read}");
        assert_eq!(run.calls, [TURN], "{read}");
    }
}

/// A Host call gives back a function that `tcp` is called from only in the
/// second attempt.
#[test]
fn a_function_of_the_host_from_the_attempt_before_is_not_read() {
    let helper = format!("{TWICE}pub q = net.keep (Err k)\nz = 1 / n");
    let read = "helper.q | { Ok n => n, Err g => g 2 }";
    let start = |offered| {
        let mut run = Run::new(offered, &[("helper", &helper)]);
        assert!(run.end("use helper\n1", None).unwrap().is_err());
        assert_eq!(run.calls, [TURN, KEEP]);
        run
    };
    // What the Host will give this time is not known before the run.
    let mut run = start(true);
    let end = run.end(read, None);
    assert!(matches!(end, Err(RunError::Incomplete { .. })), "{end:?}");
    assert_eq!(run.calls, [TURN, KEEP]);
    // Once an init has ended, its function is known.
    assert_eq!(run.line("2", None), Ok(Value::Int(2)));
    assert_eq!(run.line(read, None), Ok(Value::Int(1002)));
    // Without `tcp` the second function is refused as it arrives.
    let mut run = start(false);
    assert!(missing(&run.end("2", None)));
    assert_eq!(run.calls, [TURN, KEEP, TURN, KEEP]);
    let end = run.end(read, None);
    assert!(matches!(end, Err(RunError::Incomplete { .. })), "{end:?}");
}

/// An init may read its own values through a function or a row of its module.
#[test]
fn an_init_reads_its_own_values_through_its_own_functions() {
    for (helper, value) in [
        ("base = 2\nf: Integer -> Integer = x => x + base\npub v = f 1", 3),
        ("base = len \"abc\"\nf: Integer -> Vec<Integer> = x => [base, x]\npub v = f 1 | sum", 4),
        ("base: Vec<Integer> = [1, 2]\nf: Integer -> Integer = x => base | map (y => y + x) | sum\npub v = f 1", 5),
        (&format!("{PLUS}base: Integer -> Integer = plus 2\nf: Integer -> Integer = x => base x\npub v = f 1"), 3),
    ] {
        let mut run = Run::new(false, &[("helper", helper)]);
        let end = run.line("use helper\nhelper.v + 1", None);
        assert_eq!(end, Ok(Value::Int(value + 1)), "{helper}");
    }
}

/// A function in a reply is traced while the init waits. The values the init
/// has stored by then are the ones its later reads see.
#[test]
fn a_function_in_a_reply_keeps_the_values_stored_before_it() {
    for (k, body) in [
        ("k: Integer = net.turn ()", "x + k"),
        ("k: Integer = net.turn ()", "[x] | map (y => y + k) | sum"),
    ] {
        let helper = format!("use net\n{k}\nf: Integer -> Integer = x => {body}\nq = net.keep (Err f)\npub w: Integer = q | {{ Ok n => n, Err g => 5 }}");
        let mut run = Run::new(true, &[("helper", &helper)]);
        let end = run.line("use helper\nhelper.w", None);
        assert_eq!(end, Ok(Value::Int(5)), "{helper}");
        assert_eq!(run.calls, [TURN, KEEP]);
    }
}

/// The second reply carries a function that calls the first one, which the
/// init has stored by then.
#[test]
fn a_function_in_a_reply_reads_a_function_stored_before_it() {
    let helper = "use net\nf: Integer -> Integer = x => x + 1\nq = net.keep (Err f)\ngo: Integer -> Integer = x => q | { Ok n => n, Err h => h x }\nr = net.keep (Err go)\npub w = 1";
    let mut run = Run::new(true, &[("helper", helper)]);
    assert_eq!(run.line("use helper\nhelper.w", None), Ok(Value::Int(1)));
    assert_eq!(run.calls, [KEEP, KEEP]);
}

/// A read that an init makes through its own function costs about what the
/// same function without the read does: the run is traced once.
#[test]
fn a_read_of_a_module_value_does_not_repeat_the_trace() {
    let lines = (0..12).fold(String::new(), |lines, n| {
        lines
            + &format!(
                "y{n} = xs | map (x => x + 0) | filter (x => x > 0) | sum\n"
            )
    });
    let text = format!(
        "use helper\nxs: Vec<Integer> = [1, 2]\n{lines}helper.main_port"
    );
    let least = |other: &str| {
        let helper = format!("fallback = 80\npub port: Integer -> Integer = x => if x > 0 {{ x }} else {{ {other} }}\npub main_port = port 0");
        let mut run = Run::new(true, &[("helper", &helper)]);
        let code = run.code(&text);
        let (mut low, mut high) = (0, RunLimits::default().work);
        while low + 1 < high {
            let work = low.midpoint(high);
            let limits = RunLimits {
                work,
                ..RunLimits::default()
            };
            match run.machine.begin(&code, limits) {
                Ok(()) => high = work,
                Err(RunError::LimitExceeded { .. }) => low = work,
                Err(other) => panic!("{other:?}"),
            }
        }
        high
    };
    let (with, without) = (least("fallback"), least("80"));
    assert!(with < without + without / 10, "{with} and {without}");
}

/// A withdrawn line takes the init of its module with it: a kept function
/// ends as it did before that line.
#[test]
fn a_withdrawn_line_takes_its_module_with_it() {
    let limits = RunLimits::default();
    // Each body calls `once` or makes a test, then reads what its line stored.
    for (body, value) in [
        ("{ a = once ()\nflag | { Ok n => n, Err g => a } }", Some(1)),
        (
            "x | { P p => (flag | { Ok n => n, Err g => 1 }), _ => 0 }",
            Some(1),
        ),
        ("{ a = once ()\nk 1 }", None),
        ("x | { P p => k 1, _ => 0 }", None),
        ("{ a = once ()\nlen [k] }", None),
        ("{ a = once ()\nfs | map (g => g 1) | sum }", None),
    ] {
        let mut run =
            Run::new(true, &[("helper", "use net\npub n = net.turn ()")]);
        let line = format!("{PLUS}once: () -> Integer = () => [1] | map (x => x) | sum\ntype P: Integer where self > 0\nk: Integer -> Integer = plus 1\nfs = [k]\nflag: Result<Integer, Integer -> Integer> = Err k\ngo: Integer -> Integer = x => {body}\ngo");
        run.line(&line, None).unwrap();
        let root = run.machine.retain_result().unwrap();
        let ends = |run: &mut Run| {
            let input = Some(Value::Int(7));
            let outcome = run.machine.run_root(&root, input, limits);
            let end = outcome.and_then(|outcome| {
                finish(&mut run.machine, &mut run.calls, outcome)
            });
            match value {
                Some(value) => {
                    assert_eq!(end, Ok(Ok(Value::Int(value))), "{body}");
                }
                None => assert!(
                    matches!(end, Err(RunError::Incomplete { .. })),
                    "{body}: {end:?}"
                ),
            }
        };
        ends(&mut run);
        let text = "use helper\nhelper.n";
        for turn in 0..2 {
            // Given again, the module runs its init again.
            let (accepted, code) = run.accepted(text);
            let outcome = run.machine.run(&code, limits).unwrap();
            let end = finish(&mut run.machine, &mut run.calls, outcome);
            assert_eq!(end, Ok(Ok(Value::Int(turn))), "{body}");
            ends(&mut run);
            let line = run.source.withdraw(&accepted).unwrap().unwrap();
            run.machine.withdraw(&line).unwrap();
            ends(&mut run);
        }
        assert_eq!(run.calls, [TURN, TURN], "{body}");
        assert_eq!(run.line(text, None), Ok(Value::Int(2)), "{body}");
        assert_eq!(run.line("helper.n + 1", None), Ok(Value::Int(3)), "{body}");
        assert_eq!(run.calls, [TURN; 3], "{body}");
    }
}

/// The modules of other lines keep their inits: one that ended is still known
/// as the only code that stores its values.
#[test]
fn a_withdrawn_line_leaves_the_modules_of_other_lines() {
    let limits = RunLimits::default();
    let helper = format!("{PLUS}pub k: Integer -> Integer = plus 1\npub zero: () -> Integer = () => [0] | map (x => x) | sum");
    let one = "pub n = 1";
    let files = [("extra", one), ("helper", &*helper), ("other", one)];
    // The withdrawn line brings a file, or none.
    for withdrawn in ["use other\nother.n", "5"] {
        let mut run = Run::new(true, &files);
        let line = "use extra\nuse helper\ngo: Integer -> Integer = x => { a = helper.zero ()\na + (helper.k x) }\ngo";
        run.line(line, None).unwrap();
        let root = run.machine.retain_result().unwrap();
        let (accepted, code) = run.accepted(withdrawn);
        assert!(run.machine.run(&code, limits).is_ok());
        let line = run.source.withdraw(&accepted).unwrap().unwrap();
        run.machine.withdraw(&line).unwrap();
        let input = Some(Value::Int(2));
        let outcome = run.machine.run_root(&root, input, limits).unwrap();
        let end = finish(&mut run.machine, &mut run.calls, outcome);
        assert_eq!(end, Ok(Ok(Value::Int(3))), "{withdrawn}");
    }
}

/// The function can be exported then, too.
#[test]
fn a_kept_function_is_exported_after_a_module_is_withdrawn() {
    let limits = RunLimits::default();
    let transfer = TransferLimits {
        allocations: 1 << 30,
        payload: 1 << 30,
        ..TransferLimits::default()
    };
    let mut run = Run::new(true, &[("helper", "pub n = 1")]);
    run.line("go: Integer -> Integer = x => x + 1\ngo", None)
        .unwrap();
    let root = run.machine.retain_result().unwrap();
    let (accepted, code) = run.accepted("use helper\nhelper.n");
    assert!(run.machine.run(&code, limits).is_ok());
    let line = run.source.withdraw(&accepted).unwrap().unwrap();
    run.machine.withdraw(&line).unwrap();
    let packet = run.machine.export(&root, transfer).unwrap();
    let (mut there, root) =
        CheckedMachine::import(packet, offers(true), None, transfer)
            .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1));
    let mut calls = Vec::new();
    let outcome = there.run_root(&root, Some(Value::Int(1)), limits).unwrap();
    let end = finish(&mut there, &mut calls, outcome);
    assert_eq!(end, Ok(Ok(Value::Int(2))));
}

#[test]
fn a_session_an_input_and_a_kept_function_read_the_value() {
    let limits = RunLimits::default();
    let helper = "use net\nask = a b => a + (net.tcp b)\npub n = len \"abc\"\npub k: Integer -> Integer = ask n\npub zero: () -> Integer = () => (k 0) - (k 0)";
    let mut run = Run::new(true, &[("helper", helper)]);
    assert_eq!(
        run.line("use helper\nhelper.n + 1", None),
        Ok(Value::Int(4))
    );
    assert_eq!(run.line("helper.k 1", None), Ok(Value::Int(1004)));
    let go = "go: Integer -> Integer = x => (helper.zero ()) + (helper.k (x + helper.n))\ngo";
    assert_eq!(run.line(go, Some(Value::Int(1))), Ok(Value::Int(1007)));
    // In one line with the module's init.
    let mut run = Run::new(true, &[("helper", helper)]);
    let text = format!("use helper\n{go}");
    assert_eq!(run.line(&text, Some(Value::Int(1))), Ok(Value::Int(1007)));
    assert_eq!(run.calls, [0, 0, 4]);

    let mut run = Run::new(true, &[("helper", helper)]);
    run.line(&text, None).unwrap();
    let root = run.machine.retain_result().unwrap();
    let outcome = run
        .machine
        .run_root(&root, Some(Value::Int(1)), limits)
        .unwrap();
    assert_eq!(
        finish(&mut run.machine, &mut run.calls, outcome),
        Ok(Ok(Value::Int(1007)))
    );
    let transfer = TransferLimits {
        allocations: 1 << 30,
        ..TransferLimits::default()
    };
    let packet = run.machine.export(&root, transfer).unwrap();
    let (mut there, root) =
        CheckedMachine::import(packet, offers(true), None, transfer)
            .unwrap_or_else(|failure| panic!("{:?}", failure.into_parts().1));
    let mut calls = Vec::new();
    let outcome = there.run_root(&root, Some(Value::Int(1)), limits).unwrap();
    assert_eq!(
        finish(&mut there, &mut calls, outcome),
        Ok(Ok(Value::Int(1007)))
    );
    assert_eq!(calls, [0, 0, 4]);
}

/// How `run` ends each of `lines`, with the Host calls made up to then: each
/// line checked when the one before it has ended, or all of them first.
#[expect(clippy::type_complexity, reason = "what a run gives")]
fn ends(
    mut run: Run,
    lines: &[&str],
    ahead: bool,
) -> Vec<(Result<Result<Value, Fault>, RunError>, Calls)> {
    let mut codes: Vec<_> = if ahead {
        lines.iter().map(|text| run.code(text)).collect()
    } else {
        Vec::new()
    };
    let mut ends = Vec::new();
    for (index, text) in lines.iter().enumerate() {
        if !ahead {
            codes.push(run.code(text));
        }
        let end = run.again(&codes[index]);
        ends.push((end, run.calls.clone()));
    }
    ends
}

#[test]
fn a_line_runs_nothing_of_a_line_checked_after_it() {
    let files = [
        ("helper", "use net\npub v = net.turn ()"),
        ("outer", "use helper\nuse net\npub v = 10 + (net.turn ())"),
        ("lost", "use net\npub v = net.tcp 1"),
    ];
    let turn = "use net\nnet.turn ()";
    let written = "impl P: Show { show = self => \"written\" }";
    for (lines, missing_at) in [
        // The init of a file, alone and with a file that it loads.
        (&[turn, "use helper\nhelper.v"][..], None),
        (&[turn, "use outer\nouter.v", "use helper\nhelper.v"], None),
        (&["use helper\n1", turn, "use outer\nouter.v", turn], None),
        // A call that the host does not offer.
        (&["1 + 1", "use lost\nlost.v"], Some(1)),
        // A member of a type of the line.
        (
            &[
                "type P: Show { n: Integer }\nshow [P 1]",
                written,
                "show [P 1]",
            ],
            None,
        ),
    ] {
        let one_by_one = ends(Run::new(false, &files), lines, false);
        assert_eq!(
            one_by_one.iter().position(|(end, _)| missing(end)),
            missing_at,
            "{lines:?}"
        );
        let ahead = ends(Run::new(false, &files), lines, true);
        assert_eq!(ahead, one_by_one, "{lines:?}");
    }
}

/// A line run again uses what the lines after it gave the machine, and
/// nothing of a line that the machine has not run.
#[test]
fn a_line_run_again_takes_only_the_lines_that_ran() {
    let mut run =
        Run::new(false, &[("helper", "use net\npub v = net.turn ()")]);
    run.line("type P: Show { n: Integer }", None).unwrap();
    let shown = run.code("use net\n(show [P 1], net.turn ())");
    let written = run.code("impl P: Show { show = self => \"written\" }");
    let loads = run.code("use helper\nhelper.v");
    let pair = |text, turn| {
        let pair = vec![Value::text(text), Value::Int(turn)];
        Ok(Ok(Value::Tuple(Rc::new(pair))))
    };
    assert_eq!(run.again(&shown), pair("[P 1]", 0));
    run.again(&written).unwrap().unwrap();
    assert_eq!(run.again(&shown), pair("[written]", 1));
    assert_eq!(run.again(&loads), Ok(Ok(Value::Int(2))));
}

/// The file's init did not end, so it runs again in the run of any line, also
/// in that of a line compiled anew for a machine that ran a later one.
#[test]
fn an_earlier_line_run_again_runs_its_file_that_did_not_end() {
    let twice = "use net\npub v = (6).div ((net.turn ()).div 2)";
    let mut run = Run::new(false, &[("twice", twice)]);
    let code = run.code("use twice\ntwice.v");
    // The host answers 0, 1 and 2.
    let by_zero = |end: Result<Result<Value, Fault>, RunError>| {
        end.unwrap().unwrap_err().reason == Reason::DivideByZero
    };
    assert!(by_zero(run.again(&code)));
    assert!(by_zero(run.end("1 + 1", None)));
    assert_eq!(run.again(&code), Ok(Ok(Value::Int(6))));
    assert_eq!(run.calls, [TURN; 3]);
}

#[test]
fn the_native_way_emits_nothing_of_a_later_line() {
    let mut run = Run::new(true, &[("helper", "use net\npub v = net.tcp 1")]);
    let first = run.code("1 + 1");
    let emit = || {
        first
            .for_native(&[], |program| {
                format!("{:?}{:?}", program.bodies, program.inits)
            })
            .unwrap()
    };
    let before = emit();
    run.code("use helper\nhelper.v");
    assert_eq!(emit(), before);
}
