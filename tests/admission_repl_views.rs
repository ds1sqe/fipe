//! The REPL's read-only producer views on `CheckedSession` and
//! `CheckedReport`, each against the legacy `Session` over the same lines.

use fipe::admission::{
    CheckedReport, CheckedSession, Limits, PrepareError, ProducerLimits,
    RunBound,
};
use fipe::{
    ast::{Entry, ExprId},
    check,
    decl::Declarations,
    embed::{Outcome, Reply, Request},
    session::{Report, Session},
};

const HELPER: &str = "##\n\n## Doubles a number.\npub double = n => n * 2\n";

fn file(stem: &str) -> Option<String> {
    (stem == "helper").then(|| String::from(HELPER))
}

fn checked(options: check::Options) -> CheckedSession {
    CheckedSession::new(
        Declarations::new(),
        options,
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}

fn legacy(options: check::Options) -> Session {
    let mut session = Session::new(Declarations::new());
    session.strict(options.strict);
    session.compile_budget(options.compile_budget);
    session
}

fn old(session: &mut Session, text: &str, accept: bool) -> Report {
    let mut outcome = if accept {
        session.line(text)
    } else {
        session.query(text)
    };
    loop {
        match outcome {
            Outcome::Done(report) => return report,
            Outcome::Request(Request::File { stem }) => {
                outcome = session.reply(Reply::File(file(&stem)));
            }
            Outcome::Request(Request::Call { .. }) => unreachable!(),
        }
    }
}

fn new(
    session: &mut CheckedSession,
    text: &str,
    accept: bool,
) -> CheckedReport {
    let mut outcome = if accept {
        session.line(text)
    } else {
        session.query(text)
    };
    loop {
        match outcome {
            Outcome::Done(report) => return report.unwrap(),
            Outcome::Request(Request::File { stem }) => {
                outcome = session.reply(Reply::File(file(&stem))).unwrap();
            }
            Outcome::Request(Request::Call { .. }) => unreachable!(),
        }
    }
}

/// A legacy session and a checked one, fed the same lines.
struct Pair {
    old: Session,
    new: CheckedSession,
}

impl Pair {
    fn new() -> Self {
        Self {
            old: legacy(check::Options::default()),
            new: checked(check::Options::default()),
        }
    }

    /// Feed both, compare every report view, and return both reports.
    fn feed(&mut self, text: &str, accept: bool) -> (Report, CheckedReport) {
        let before = old(&mut self.old, text, accept);
        let after = new(&mut self.new, text, accept);
        assert_eq!(before.offset, after.offset(), "{text}");
        assert_eq!(before.warnings, after.warnings(), "{text}");
        assert_eq!(before.diagnostics, after.diagnostics(), "{text}");
        assert_eq!(before.module.as_ref(), after.module(), "{text}");
        assert_eq!(before.entries(), after.entries(), "{text}");
        assert_eq!(before.resolved.as_ref(), after.resolved(), "{text}");
        assert_eq!(before.typed.as_ref(), after.typed(), "{text}");
        assert_eq!(
            before.accepted.is_some(),
            after.accepted().is_some(),
            "{text}"
        );
        for id in ids(&before) {
            // `LogicalBlock` has no `PartialEq`; its Debug form is total.
            assert_eq!(
                format!("{:?}", self.old.documentation_view(&before, id)),
                format!("{:?}", self.new.documentation_view(&after, id)),
                "{text}"
            );
        }
        self.same_session();
        (before, after)
    }

    fn same_session(&self) {
        assert_eq!(self.old.source(), self.new.source());
        assert!(self.old.lines().eq(self.new.lines()));
        for name in [None, Some("p"), Some("sum2"), Some("x"), Some("nope")] {
            assert_eq!(
                self.old.checks(name),
                self.new.checks(name),
                "{name:?}"
            );
            assert_eq!(
                self.old.settled(name),
                self.new.settled(name),
                "{name:?}"
            );
        }
    }
}

/// Every expression of the report's own top-level lines.
fn ids(report: &Report) -> Vec<ExprId> {
    report
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Line(id) => Some(*id),
            Entry::Item(_) => None,
        })
        .collect()
}

const PRIME: [&str; 3] = [
    "trial = n d => if d * d > n { True } else { if n % d == 0 { False } else { trial n (d + 1) } }",
    "is_prime = n => n > 1 && trial n 2",
    "type Prime: Integer where is_prime self",
];

#[test]
fn query_views_equal_the_legacy_session() {
    let mut pair = Pair::new();
    pair.feed("x = 1", true);
    pair.feed("f = a => a + x", true);
    // A defined name, an expression, and an error.
    let (_, name) = pair.feed("f", false);
    assert!(name.diagnostics().is_empty());
    assert!(name.typed().is_some());
    let (_, expr) = pair.feed("f 2", false);
    assert!(expr.diagnostics().is_empty());
    let (_, error) = pair.feed("y + 1", false);
    assert!(!error.diagnostics().is_empty());
    assert!(error.executable().is_none() && error.accepted().is_none());
}

#[test]
fn lines_and_withdrawn_follow_accepts_refusals_and_withdraws() {
    let mut pair = Pair::new();
    pair.feed("x = 1", true);
    let (_, refused) = pair.feed("y = nope", true);
    assert!(refused.accepted().is_none());
    let (before, after) = pair.feed("z = 2", true);
    assert!(pair.old.withdraw(before.accepted.unwrap()).is_some());
    assert!(pair
        .new
        .withdraw(after.accepted().unwrap())
        .unwrap()
        .is_some());
    pair.same_session();
    assert_eq!(pair.new.lines().collect::<Vec<_>>(), ["x = 1"]);
    for name in ["z", "x", "y"] {
        assert_eq!(pair.old.withdrawn(name), pair.new.withdrawn(name));
    }
    assert!(pair.new.withdrawn("z"));
    assert!(!pair.new.withdrawn("x"));
}

#[test]
fn checks_and_settled_with_and_without_a_name() {
    let mut pair = Pair::new();
    for line in PRIME {
        pair.feed(line, true);
    }
    pair.feed("p: Prime = 7", true);
    pair.feed("sum2: U8 -> U8 -> U8 = x y => x + y", true);
    assert_eq!(pair.new.settled(Some("p")).len(), 1);
    assert_eq!(pair.new.checks(Some("sum2")).len(), 1);
    assert!(!pair.new.settled(None).is_empty());
    assert!(!pair.new.checks(None).is_empty());
}

#[test]
fn documentation_views_equal_the_legacy_session() {
    let mut pair = Pair::new();
    pair.feed("f = x ## Header only.\n=> x", true);
    let (_, report) = pair.feed("f", false);
    let Entry::Line(id) = report.entries()[0] else {
        panic!()
    };
    let blocks = pair.new.documentation_view(&report, id);
    assert_eq!(blocks.len(), 1);
    assert_eq!(&**blocks[0].text, "Header only.");
    // A query that loads a file reads the doc from the file it loaded.
    let (_, report) = pair.feed("use helper\nhelper.double", false);
    let docs: Vec<_> = report
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            Entry::Line(id) => Some(pair.new.documentation_view(&report, *id)),
            Entry::Item(_) => None,
        })
        .flatten()
        .map(|block| block.text.text.clone())
        .collect();
    assert_eq!(docs, ["Doubles a number."]);
}

#[test]
fn module_resolved_and_typed_after_a_multi_line_session() {
    let mut pair = Pair::new();
    pair.feed("x = 1", true);
    pair.feed("g = a b => a * b + x", true);
    pair.feed("use helper", true);
    let (_, report) = pair.feed("h = helper.double (g 2 3)", true);
    assert!(report.module().is_some());
    assert!(report.resolved().is_some());
    assert!(report.typed().is_some());
    assert!(report.executable().is_some());
}

/// A query accepts nothing and changes nothing a later line reads: the
/// next line, its report and its charges equal a twin's that never queried.
#[test]
fn a_query_leaves_the_session_unchanged() {
    let mut queried = checked(check::Options::default());
    let mut twin = checked(check::Options::default());
    for session in [&mut queried, &mut twin] {
        new(session, "x = 1", true);
        new(session, "f = a => a + x", true);
    }
    for query in ["f 2", "y = f 3", "use helper\nhelper.double x", "q + 1"] {
        let report = new(&mut queried, query, false);
        assert!(report.accepted().is_none() && report.executable().is_none());
    }
    // A query left waiting for a file is abandoned by the next line.
    assert!(matches!(
        queried.query("use helper"),
        Outcome::Request(Request::File { .. })
    ));
    assert_eq!(queried.source(), twin.source());
    assert_eq!(queried.withdrawn("y"), twin.withdrawn("y"));
    // The query's file is not the session's: the next line asks again.
    let one = new(&mut queried, "use helper\nz = helper.double (f 4)", true);
    let two = new(&mut twin, "use helper\nz = helper.double (f 4)", true);
    assert_eq!(one.diagnostics(), two.diagnostics());
    assert_eq!(one.typed(), two.typed());
    assert_eq!(
        one.executable().unwrap().preparation_charges(),
        two.executable().unwrap().preparation_charges()
    );
    assert_eq!(queried.source(), twin.source());
    assert!(queried.lines().eq(twin.lines()));
    // No file request is owed after the line finished.
    assert!(matches!(
        queried.reply(Reply::File(None)),
        Err(PrepareError::InvalidState)
    ));
}

/// A query waiting for a file is abandoned by a later query and by a
/// withdrawal: no reply is owed after either.
#[test]
fn a_waiting_query_is_abandoned_by_a_query_and_by_a_withdrawal() {
    let mut session = checked(check::Options::default());
    new(&mut session, "x = 1", true);
    let waiting = |session: &mut CheckedSession| {
        assert!(matches!(
            session.query("use helper\nhelper.double x"),
            Outcome::Request(Request::File { .. })
        ));
    };
    waiting(&mut session);
    let Outcome::Done(Ok(report)) = session.query("x + 1") else {
        panic!("the second query did not finish");
    };
    assert!(report.diagnostics().is_empty());
    assert!(matches!(
        session.reply(Reply::File(file("helper"))),
        Err(PrepareError::InvalidState)
    ));
    let line = new(&mut session, "z = 2", true);
    waiting(&mut session);
    assert!(session
        .withdraw(line.accepted().unwrap())
        .unwrap()
        .is_some());
    assert!(matches!(
        session.reply(Reply::File(file("helper"))),
        Err(PrepareError::InvalidState)
    ));
    assert_eq!(session.source(), "x = 1\n\n");
}

/// A query pays a fresh meter at the producer limits and is refused, with
/// nothing changed, when it exceeds them.
#[test]
fn a_query_is_metered_and_refused_at_the_producer_limits() {
    // The least work that builds the producer, which has its own meter.
    let (work, mut session) = (0..)
        .map(|power| 1u64 << power)
        .find_map(|work| {
            let limits = ProducerLimits {
                work,
                ..ProducerLimits::default()
            };
            CheckedSession::new(
                Declarations::new(),
                check::Options::default(),
                Limits::default(),
                limits,
            )
            .ok()
            .map(|session| (work, session))
        })
        .unwrap();
    // The text alone costs four units a byte, as a line's does.
    let long = "1 + ".repeat(usize::try_from(work / 16 + 1).unwrap()) + "1";
    assert!(matches!(
        session.query(&long),
        Outcome::Done(Err(PrepareError::LimitExceeded {
            bound: RunBound::Work
        }))
    ));
    assert_eq!(session.source(), "");
}

/// Change a setting between lines: the next line equals that of a fresh
/// session built with the new setting over the same earlier lines, its
/// charges included, so the interface cache reads neither setting.
fn twin_after_setting(
    first: check::Options,
    second: check::Options,
    prefix: &[&str],
    text: &str,
) -> (CheckedReport, CheckedReport) {
    let mut changed = checked(first);
    let mut fresh = checked(second);
    for line in prefix {
        assert!(new(&mut changed, line, true).accepted().is_some(), "{line}");
        assert!(new(&mut fresh, line, true).accepted().is_some(), "{line}");
    }
    changed.strict(second.strict);
    changed.compile_budget(second.compile_budget);
    let one = new(&mut changed, text, true);
    let two = new(&mut fresh, text, true);
    assert_eq!(one.diagnostics(), two.diagnostics(), "{text}");
    assert_eq!(one.typed(), two.typed(), "{text}");
    assert_eq!(one.accepted().is_some(), two.accepted().is_some());
    assert_eq!(
        one.executable()
            .map(fipe::admission::Executable::preparation_charges),
        two.executable()
            .map(fipe::admission::Executable::preparation_charges),
        "{text}"
    );
    assert_eq!(changed.source(), fresh.source());
    assert_eq!(changed.checks(None), fresh.checks(None));
    assert_eq!(changed.settled(None), fresh.settled(None));
    (one, two)
}

#[test]
fn strict_set_mid_session_equals_a_fresh_strict_session() {
    let lax = check::Options::default();
    let strict = check::Options {
        strict: true,
        ..lax
    };
    let prefix = ["x = 1", "n: U8 = 200"];
    let sum = "sum3: U8 -> U8 -> U8 = x y => x + y";
    let (refused, _) = twin_after_setting(lax, strict, &prefix, sum);
    assert!(!refused.diagnostics().is_empty());
    let (open, _) = twin_after_setting(strict, lax, &prefix, sum);
    assert!(open.executable().is_some());
    // A strict query is refused the same way.
    let mut session = checked(lax);
    session.strict(true);
    assert!(!new(&mut session, sum, false).diagnostics().is_empty());
}

#[test]
fn compile_budget_set_mid_session_equals_a_fresh_session() {
    let full = check::Options::default();
    let none = check::Options {
        compile_budget: 0,
        ..full
    };
    let prefix = ["x = 1", "y = x + 1"];
    let text = "z = Compile (1 + 2)";
    let (starved, _) = twin_after_setting(full, none, &prefix, text);
    assert!(starved.diagnostics().iter().any(|error| matches!(
        error,
        check::Error::Compile {
            reason: fipe::value::Reason::Budget,
            ..
        }
    )));
    let (fed, _) = twin_after_setting(none, full, &prefix, text);
    assert!(fed.executable().is_some(), "{:?}", fed.diagnostics());
}

/// After 400 short lines a query is still admitted at the default
/// producer limits. Each line costs time in the session's length, so a
/// longer session is left to the linearity test of the copy charge.
#[test]
fn a_query_after_a_long_session_is_admitted_at_default_limits() {
    let mut session = checked(check::Options::default());
    for k in 0..400 {
        let line = format!("a{k} = {k}");
        assert!(new(&mut session, &line, true).accepted().is_some());
    }
    let report = new(&mut session, "1", false);
    assert!(report.diagnostics().is_empty() && report.accepted().is_none());
    assert!(new(&mut session, "b = 1", true).accepted().is_some());
}
