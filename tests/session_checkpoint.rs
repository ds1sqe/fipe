//! A checked session that goes back, together with the machine that runs its
//! lines and without it.

use fipe::admit::{
    CheckedAccepted, CheckedDeclarations, CheckedMachine, CheckedSession,
    Checkpoint, Executable, Limits, OfferLimits, Offers, PrepareError,
    ProducerLimits, RunError, RunLimits, SessionCheckpoint,
};
use fipe::{
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    library::{self, Source},
    value::{Reason, Value},
    vm::Stop,
};
use std::rc::Rc;

type Machine = CheckedMachine<'static, (), ()>;

const SHOWN: &str = "type P: Show { n: Integer }\nshow [P 1]";
/// Changes what [`SHOWN`] gives.
const WRITTEN: &str = "impl P: Show { show = self => \"written\" }";

fn session() -> CheckedSession {
    CheckedSession::new(
        Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

/// A session with a host module and a prepared module, `std.one`.
fn session_with_modules() -> CheckedSession {
    let mut declarations = Declarations::new();
    declarations
        .module("net", "pub tcp: Integer -> Integer")
        .unwrap();
    let sources = [
        Source {
            name: "std",
            text: "pub use self.one",
            dependencies: &["std.one"],
        },
        Source {
            name: "std.one",
            text: "pub v = 5",
            dependencies: &[],
        },
    ];
    let limits = library::Limits {
        modules: 2,
        source_bytes: 64,
    };
    let prepared =
        library::prepare_bound(&sources, &["std"], &declarations, limits, &[]);
    CheckedSession::with_prepared(
        prepared.unwrap(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn machine() -> Machine {
    let checked = CheckedDeclarations::check(
        &Declarations::new(),
        &[],
        Limits::default(),
    )
    .unwrap();
    let offers = Offers::new(checked, vec![], OfferLimits::default());
    CheckedMachine::new(Rc::new(offers.unwrap()), None)
}

/// A session and the machine that runs its lines.
struct Pair {
    source: CheckedSession,
    machine: Machine,
}
type Kept = (SessionCheckpoint, Checkpoint<'static, (), ()>);

/// The value of a line, or why it ended or was refused.
#[derive(Debug, PartialEq)]
enum Ended {
    Value(Value),
    Fault(String),
    Refused(RunError),
}
use Ended::{Fault, Refused};

const fn int(n: i64) -> Ended {
    Ended::Value(Value::Int(n))
}

fn text(text: &str) -> Ended {
    Ended::Value(Value::text(text))
}

const fn stale(ended: &Ended) -> bool {
    matches!(ended, Refused(RunError::StaleContext { .. }))
}

impl Pair {
    fn new(at_call: bool) -> Self {
        let machine = if at_call {
            machine().at_call()
        } else {
            machine()
        };
        Self {
            source: session(),
            machine,
        }
    }

    fn check(&mut self, line: &str) -> (Executable, CheckedAccepted) {
        let mut outcome = self.source.line(line);
        // The one file module of these tests.
        if let Outcome::Request(Request::File { stem }) = &outcome {
            let text = if stem == "empty" { "" } else { "pub v = 5" };
            let file = Reply::File(Some(text.into()));
            outcome = self.source.reply(file).unwrap();
        }
        let Outcome::Done(Ok(report)) = outcome else {
            panic!("{line}: not checked")
        };
        let diagnostics = report.diagnostics();
        assert!(diagnostics.is_empty(), "{line}: {diagnostics:?}");
        let accepted = report.accepted().unwrap().clone();
        (report.into_executable().unwrap(), accepted)
    }

    fn run(&mut self, code: &Executable) -> Ended {
        let limits = RunLimits::default();
        if let Err(error) = self.machine.begin(code, limits) {
            return Refused(error);
        }
        loop {
            if let Stop::Done(end) = self.machine.next_stop(limits).unwrap() {
                return match end {
                    Ok(value) => Ended::Value(value),
                    Err(fault) => match fault.reason {
                        Reason::Message(text) => Fault(text),
                        other => Fault(format!("{other:?}")),
                    },
                };
            }
        }
    }

    fn line(&mut self, line: &str) -> Ended {
        let (code, _) = self.check(line);
        self.run(&code)
    }

    /// Lines that end well and whose values are of no interest.
    fn lines(&mut self, lines: &[&str]) {
        for line in lines {
            let ended = self.line(line);
            assert!(matches!(ended, Ended::Value(_)), "{line}: {ended:?}");
        }
    }

    fn keep(&self) -> Kept {
        (self.source.checkpoint(), self.machine.checkpoint().unwrap())
    }

    fn go_back(&mut self, to: &Kept) {
        self.source.go_back(&to.0).unwrap();
        self.machine = to.1.start(None);
    }
}

#[test]
fn several_lines_are_undone_and_others_take_their_place() {
    for at_call in [false, true] {
        let mut pair = Pair::new(at_call);
        let empty = pair.keep();
        pair.lines(&["a = 1\nf = x => x + a"]);
        let first = pair.keep();
        pair.lines(&["c = f 1", "type P { n: Integer }", "p = P c", "a = 100"]);
        assert_eq!(pair.line("a + c + (f 0) + p.n"), int(105));
        let later = pair.keep();

        pair.go_back(&first);
        assert_eq!(pair.source.lines().count(), 1);
        assert_eq!(pair.line("a + (f 0)"), int(2));
        // The names have other meanings now, at the places of the first ones.
        pair.lines(&["c = \"x\"", "type P { n: String }", "p = P c"]);
        assert_eq!(pair.line("join \"\" [c, p.n]"), text("xx"));
        let other = pair.keep();

        // The same checkpoint again, then forward to each of the two ends.
        pair.go_back(&first);
        assert!(!pair.source.source().contains('P'));
        pair.lines(&["c = [a]"]);
        for _ in 0..2 {
            pair.go_back(&later);
            assert_eq!(pair.line("a + c + (f 0) + p.n"), int(105));
            pair.go_back(&other);
            assert_eq!(pair.line("join \"\" [c, p.n]"), text("xx"));
            assert_eq!(pair.line("a + (f 0)"), int(2));
        }
        pair.go_back(&empty);
        pair.lines(&["f = \"none\""]);
        assert_eq!(pair.line("f"), text("none"));
    }
}

#[test]
fn a_withdrawn_line_is_there_again() {
    let mut pair = Pair::new(false);
    pair.lines(&["a = 1"]);
    let (code, accepted) = pair.check("b = a + 1\ng = x => x * b");
    pair.run(&code);
    let kept = pair.keep();

    let withdraw = |pair: &mut Pair| {
        let ticket = pair.source.withdraw(&accepted).unwrap().unwrap();
        pair.machine.withdraw(&ticket).unwrap();
        ticket
    };
    let ticket = withdraw(&mut pair);
    let without = pair.keep();
    pair.lines(&["b = \"other\""]);
    assert_eq!(pair.line("b"), text("other"));

    pair.go_back(&kept);
    assert_eq!(pair.line("g a"), int(2));
    pair.go_back(&without);
    assert!(pair.source.withdrawn("b"));
    pair.lines(&["b = 7"]);
    assert_eq!(pair.line("a + b"), int(8));
    // The first withdrawal is not of a line that this machine has.
    assert_eq!(
        pair.machine.withdraw(&ticket),
        Err(RunError::InvalidWithdrawal)
    );
    // The line can be withdrawn once more where it is the last one again.
    pair.go_back(&kept);
    withdraw(&mut pair);
    pair.lines(&["b = 3"]);
    assert_eq!(pair.line("a + b"), int(4));
}

/// A host takes a line out of the session and the machine, then goes forward
/// again with the session and runs the line on the same machine.
#[test]
fn a_line_taken_out_of_both_and_there_again_in_the_session_runs() {
    for line in ["b = a + 1\nb", "2", "use helper\nhelper.v"] {
        let mut pair = Pair::new(false);
        pair.lines(&["a = 1"]);
        let (code, accepted) = pair.check(line);
        let first = pair.run(&code);
        let kept = pair.source.checkpoint();
        let ticket = pair.source.withdraw(&accepted).unwrap().unwrap();
        pair.machine.withdraw(&ticket).unwrap();
        pair.source.go_back(&kept).unwrap();
        let (next, _) = pair.check("3 + 3");
        assert_eq!(pair.run(&code), first, "{line}");
        assert_eq!(pair.run(&next), int(6), "{line}");
    }
}

/// The session alone goes another way, that line runs, and the session goes
/// back to the lines it had checked before. The machine and the session each
/// have a line that the other has not.
#[test]
fn a_line_of_another_way_gives_an_earlier_line_no_place() {
    let mut pair = Pair::new(false);
    pair.lines(&["a = 1"]);
    let start = pair.source.checkpoint();
    let (two, _) = pair.check("2 + 2");
    let (three, _) = pair.check("3 + 3");
    let later = pair.source.checkpoint();
    pair.source.go_back(&start).unwrap();
    let (other, _) = pair.check("1 + 1");
    assert_eq!(pair.run(&other), int(2));
    pair.source.go_back(&later).unwrap();
    assert!(stale(&pair.run(&two)));
    assert!(stale(&pair.run(&three)));
}

/// The code of a line runs only while the session has the line, also when it
/// has nothing to run.
#[test]
fn a_line_taken_back_gives_an_earlier_line_nothing_that_waits() {
    for line in ["use net", "type Q { n: Integer }", "# words"] {
        let mut pair = Pair {
            source: session_with_modules(),
            machine: machine(),
        };
        let (code, _) = pair.check(SHOWN);
        pair.run(&code);
        let (nothing, accepted) = pair.check(line);
        assert_eq!(pair.run(&nothing), Ended::Value(Value::Unit), "{line}");
        let ticket = pair.source.withdraw(&accepted).unwrap().unwrap();
        pair.machine.withdraw(&ticket).unwrap();
        pair.check(WRITTEN);
        assert!(stale(&pair.run(&nothing)), "{line}");
        assert_eq!(pair.run(&code), text("[P 1]"), "{line}");
    }
}

/// Two sessions number their lines from the same start.
#[test]
fn a_line_of_a_second_session_gets_nothing_of_the_first() {
    let mut pair = Pair::new(false);
    pair.lines(&[SHOWN, WRITTEN]);
    let mut second = Pair::new(false);
    let (code, _) = second.check(SHOWN);
    second.check(WRITTEN);
    assert_eq!(pair.run(&code), text("[P 1]"));
}

/// A line is withdrawn from the session and the machine is not told. A line
/// before it, run again, gets what both have. While a new line waits it is
/// refused.
#[test]
fn an_earlier_line_after_an_untold_withdrawal_gets_nothing_that_waits() {
    let untold = |pair: &mut Pair| {
        let (sum, accepted) = pair.check("1 + 1");
        assert_eq!(pair.run(&sum), int(2));
        pair.source.withdraw(&accepted).unwrap().unwrap()
    };
    let mut pair = Pair::new(false);
    let (code, _) = pair.check(SHOWN);
    assert_eq!(pair.run(&code), text("[P 1]"));
    let ticket = untold(&mut pair);
    let (waits, _) = pair.check(WRITTEN);
    assert!(stale(&pair.run(&code)));
    // Told, the machine runs it again.
    let mut told = pair.machine.checkpoint().unwrap().start(None);
    told.withdraw(&ticket).unwrap();
    let not_told = std::mem::replace(&mut pair.machine, told);
    assert_eq!(pair.run(&code), text("[P 1]"));
    // So it does after the run of the new line.
    pair.machine = not_told;
    pair.run(&waits);
    assert_eq!(pair.run(&code), text("[written]"));
    untold(&mut pair);
    assert_eq!(pair.run(&code), text("[written]"));

    // The machine has a member that the session took back.
    let mut pair = Pair::new(false);
    let (code, _) = pair.check(SHOWN);
    pair.run(&code);
    let (member, accepted) = pair.check(WRITTEN);
    pair.run(&member);
    pair.source.withdraw(&accepted).unwrap().unwrap();
    assert!(stale(&pair.run(&code)));
}

#[test]
fn a_ticket_of_an_undone_line_withdraws_nothing() {
    let mut pair = Pair::new(false);
    let (code, first) = pair.check("a = 1");
    pair.run(&code);
    let kept = pair.keep();
    let (code, undone) = pair.check("b = 2");
    pair.run(&code);

    pair.go_back(&kept);
    let refused = |pair: &mut Pair| {
        let lines = pair.source.source().to_string();
        let error = pair.source.withdraw(&undone).err();
        assert_eq!(error, Some(PrepareError::InvalidTicket));
        assert_eq!(pair.source.source(), lines);
    };
    refused(&mut pair);
    // The new line has the place, the name and the text of the undone one.
    let (other, accepted) = pair.check("b = 2");
    refused(&mut pair);
    assert!(stale(&pair.run(&code)), "the undone line's own code");
    assert!(matches!(pair.run(&other), Ended::Value(_)));
    let ticket = pair.source.withdraw(&accepted).unwrap().unwrap();
    pair.machine.withdraw(&ticket).unwrap();

    // The last line of the checkpoint is the last line again.
    pair.go_back(&kept);
    assert!(pair.source.withdraw(&first).unwrap().is_some());
    assert_eq!(pair.source.lines().count(), 0);
}

#[test]
fn code_of_an_undone_line_is_refused() {
    let mut pair = Pair::new(true);
    pair.lines(&["a = 1"]);
    let kept = pair.keep();
    let codes = ["1 + 1", "a", "f = x => x + a", "f a", "a = 5"]
        .map(|line| (line, pair.check(line).0));
    for (line, code) in &codes {
        let ended = pair.run(code);
        assert!(matches!(ended, Ended::Value(_)), "{line}: {ended:?}");
    }
    pair.go_back(&kept);
    for (line, code) in &codes {
        assert!(stale(&pair.run(code)), "{line}");
    }
    for line in ["2 + 2", "a", "f = x => x - a", "f a", "a = 6"] {
        let ended = pair.line(line);
        assert!(matches!(ended, Ended::Value(_)), "{line}: {ended:?}");
    }
    for (line, code) in &codes {
        assert!(stale(&pair.run(code)), "{line}");
    }
}

const NO_VALUE: &str =
    "`c` has no value: the line that stores it did not run to its end";

#[test]
fn a_machine_that_goes_back_alone_has_no_value_for_the_later_names() {
    for at_call in [false, true] {
        let mut pair = Pair::new(at_call);
        pair.lines(&["a = 1\nf = x => x + a"]);
        let kept = pair.keep();
        pair.lines(&["c = f 1\ng = x => x + 50"]);
        pair.machine = kept.1.start(None);
        assert_eq!(pair.line("c"), Fault(NO_VALUE.into()));
        let sum = pair.line("a + c");
        if at_call {
            assert_eq!(sum, Fault(NO_VALUE.into()));
        } else {
            let refused = matches!(sum, Refused(RunError::Incomplete { .. }));
            assert!(refused, "{sum:?}");
        }
        // The session still has the function, and it needs no value.
        assert_eq!(pair.line("g 1"), int(51));
        assert_eq!(pair.line("a + (f 1)"), int(3));
    }
}

#[test]
fn a_session_that_goes_back_alone_gives_lines_the_machine_refuses() {
    for at_call in [false, true] {
        let mut pair = Pair::new(at_call);
        pair.lines(&["a = 1"]);
        let kept = pair.keep();
        pair.lines(&["c = 5"]);
        let ahead = pair.machine.checkpoint().unwrap();
        for line in ["d = 9\nh = x => x * 7", "c = 6", "1 + 1", "a"] {
            pair.source.go_back(&kept.0).unwrap();
            pair.machine = ahead.start(None);
            assert!(stale(&pair.line(line)), "{line}");
            // Nor does a line after it reach what the machine kept.
            assert!(stale(&pair.line("2 + 2")), "{line}");
        }
        pair.go_back(&kept);
        assert_eq!(pair.line("a"), int(1));
    }
}

/// Two lines of two ways from one checkpoint have the same place in their
/// tables. The value of one is never read as that of the other.
#[test]
fn a_machine_of_one_way_refuses_the_lines_of_the_other() {
    for at_call in [false, true] {
        for one in ["c = 7", "c = \"x\"", "type T { s: String }\nc = T \"x\""] {
            let mut pair = Pair::new(at_call);
            pair.lines(&["a = 1"]);
            let kept = pair.keep();
            pair.lines(&["c = 5"]);
            let (code, last) = pair.check("d = 6");
            pair.run(&code);
            let first_way = pair.keep();

            pair.go_back(&kept);
            pair.lines(&[one]);
            let second_way = pair.machine.checkpoint().unwrap();
            pair.source.go_back(&first_way.0).unwrap();
            for line in ["1 + 1", "c + 1", "e = 1"] {
                assert!(stale(&pair.line(line)), "{one}: {line}");
            }

            // Nor does it take the withdrawal of a line it never had, also
            // when that line came before its own.
            pair.source.go_back(&first_way.0).unwrap();
            pair.machine = second_way.start(None);
            let ticket = pair.source.withdraw(&last).unwrap().unwrap();
            let refused = pair.machine.withdraw(&ticket);
            assert_eq!(refused, Err(RunError::InvalidWithdrawal), "{one}");
            pair.machine = first_way.1.start(None);
            pair.machine.withdraw(&ticket).unwrap();
            assert_eq!(pair.line("c + 1"), int(6));
        }
    }
}

/// The same place can be another line's without a checkpoint, when a host
/// withdraws a line from the session and does not tell the machine.
#[test]
fn a_withdrawal_the_machine_was_not_given_stops_the_next_line() {
    for at_call in [false, true] {
        for other in ["c = 7", "c = \"x\""] {
            let mut pair = Pair::new(at_call);
            pair.lines(&["a = 1"]);
            let (code, accepted) = pair.check("c = 5");
            pair.run(&code);
            let ticket = pair.source.withdraw(&accepted).unwrap().unwrap();
            let kept = pair.machine.checkpoint().unwrap();
            pair.check(other);
            assert!(stale(&pair.line("1 + 1")), "{other}");
            assert!(stale(&pair.line("c")), "{other}");
            // Given late, it still sets the machine right.
            pair.machine = kept.start(None);
            pair.machine.withdraw(&ticket).unwrap();
            assert_eq!(pair.line("1 + 1"), int(2));
            assert_eq!(pair.line("c"), Fault(NO_VALUE.into()));
        }
    }
}

/// What a line leaves in a machine decides what a host sees when it takes the
/// line out of the session only.
#[test]
fn which_lines_taken_out_of_the_session_alone_stop_the_machine() {
    // (lines before, the line taken out)
    let refused = [
        ("", "c = 5"),
        ("", "f = x => x"),
        ("", "(c, d) = (1, 2)"),
        ("", "a = 5"),
        ("", "x: U8 = 5"),
        ("", "use helper"),
        // It defines no name, so the module is all it leaves.
        ("", "use empty"),
        ("", "use std.[one]"),
        ("", "type P: Show { n: Integer }\nimpl P: Show { show = self => \"p\" }"),
        ("type P: Show { n: Integer }", "impl P: Show { show = self => \"p\" }"),
        ("type P { n: Integer }", "impl P { twice = self => self.n * 2 }"),
        ("", "type Few: Integer where self < 5"),
        ("", "type R { lo: Integer, hi: Integer } where self.lo <= self.hi"),
        ("ok: Integer -> Bool = n => n > 1", "type Few: Integer where ok self"),
        // It adds a definition without a name in its text.
        ("type D: Default { lo: Integer = 5 }", "D.default.lo"),
        // Each is the first line of its session to use a limited type.
        ("", "len \"abc\""),
        ("xs = [1, 2, 3]", "take 2 xs"),
        ("", "enumerate [3, 1]"),
        ("type P { n: U8 }", "P 3"),
        ("", "type D { lo: U8 = 5 }"),
    ];
    let run = [
        ("", ""),
        ("", "# words"),
        ("", "1 + 1"),
        // An earlier line used the limited type.
        ("len \"x\"", "len \"abc\""),
        ("", "x => x + 1"),
        ("", "_ = 5"),
        ("", "use net"),
        ("", "type P { n: Integer }"),
        ("", "type S { A, B }"),
        ("", "type Pair<A, B> { first: A, second: B }"),
        ("", "type D { lo: Integer = 5 }"),
        ("", "type Shape where self.area: F64"),
    ];
    let rows = refused
        .iter()
        .map(|row| (row, true))
        .chain(run.iter().map(|row| (row, false)));
    for (&(before, line), stops) in rows {
        // Withdrawn, and then undone by going back.
        for go_back in [false, true] {
            let mut pair = Pair {
                source: session_with_modules(),
                machine: machine(),
            };
            pair.lines(&[&format!("{before}\na = 1")]);
            let kept = pair.source.checkpoint();
            let (code, accepted) = pair.check(line);
            pair.run(&code);
            let ticket = if go_back {
                pair.source.go_back(&kept).unwrap();
                None
            } else {
                pair.source.withdraw(&accepted).unwrap()
            };
            // Told before another line runs, a machine takes any of them.
            if let Some(ticket) = &ticket {
                let mut early = pair.machine.checkpoint().unwrap().start(None);
                assert_eq!(early.withdraw(ticket), Ok(()), "{line}");
            }
            let next = pair.line("a + 1");
            if stops {
                assert!(stale(&next), "{line}: {next:?}");
            } else {
                assert_eq!(next, int(2), "{line}");
            }
            // The machine can still be told only if it refused.
            if let Some(ticket) = ticket {
                let told = pair.machine.withdraw(&ticket);
                let expected = if stops {
                    Ok(())
                } else {
                    Err(RunError::InvalidWithdrawal)
                };
                assert_eq!(told, expected, "{line}");
            }
        }
    }
}

/// A line or a query that waits for a file waits again after going back,
/// and the line before it can still be withdrawn.
#[test]
fn a_line_that_waits_for_a_file_is_kept() {
    let mut pair = Pair::new(false);
    let (code, first) = pair.check("a = 1");
    pair.run(&code);
    let accepted = pair.keep();
    let asks = |outcome: &Outcome<_>| {
        matches!(
            outcome,
            Outcome::Request(Request::File { stem }) if stem == "helper"
        )
    };
    assert!(asks(&pair.source.line("use helper\nb = helper.double a")));
    let line = pair.keep();
    pair.go_back(&accepted);
    assert!(asks(&pair.source.query("use helper\nhelper.double 4")));
    let query = pair.keep();

    let answer = |pair: &mut Pair, file: &str| {
        let reply = pair.source.reply(Reply::File(Some(file.into())));
        let Outcome::Done(Ok(report)) = reply.unwrap() else {
            panic!("one file is asked for")
        };
        assert!(report.diagnostics().is_empty());
        report
    };
    for (file, value) in [
        ("pub double: Integer -> Integer = n => n * 2", 2),
        ("pub double: Integer -> Integer = n => n * 20", 20),
    ] {
        pair.go_back(&line);
        let report = answer(&mut pair, file);
        pair.run(report.executable().unwrap());
        assert_eq!(pair.line("b"), int(value));
        pair.go_back(&query);
        assert!(answer(&mut pair, file).accepted().is_none());
        assert_eq!(pair.line("a"), int(1));
    }
    // Nothing waits in the session before the line and the query.
    pair.go_back(&accepted);
    let refused = pair.source.reply(Reply::File(None)).err();
    assert_eq!(refused, Some(PrepareError::InvalidState));

    pair.go_back(&line);
    let ticket = pair.source.withdraw(&first).unwrap().unwrap();
    pair.machine.withdraw(&ticket).unwrap();
    assert_eq!(pair.source.lines().count(), 0);
    pair.lines(&["a = \"x\""]);
    assert_eq!(pair.line("a"), text("x"));
}

#[test]
fn the_settings_go_back_too() {
    let mut source = session();
    let line = "sum3: U8 -> U8 -> U8 = x y => x + y";
    let errors = |source: &mut CheckedSession| {
        let Outcome::Done(Ok(report)) = source.line(line) else {
            panic!("no file is asked for")
        };
        !report.diagnostics().is_empty()
    };
    let kept = source.checkpoint();
    let before = errors(&mut source);
    source.go_back(&kept).unwrap();
    source.strict(true);
    let strict = errors(&mut source);
    assert_ne!(before, strict);
    source.go_back(&kept).unwrap();
    assert_eq!(errors(&mut source), before);
}

#[test]
fn a_checkpoint_of_another_session_changes_nothing() {
    let (mut one, mut other) = (Pair::new(false), Pair::new(false));
    let kept = one.keep();
    one.lines(&["a = 1"]);
    other.lines(&["a = 1"]);
    let error = other.source.go_back(&kept.0);
    assert_eq!(error, Err(PrepareError::InvalidTicket));
    assert_eq!(other.line("a"), int(1));
    // It outlives its own session, and is of no use to a new one.
    drop(one);
    assert_eq!(session().go_back(&kept.0), Err(PrepareError::InvalidTicket));
}
