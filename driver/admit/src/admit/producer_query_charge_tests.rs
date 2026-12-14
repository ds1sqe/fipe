use super::checked_session::{CheckedReport, CheckedSession};
use super::*;
use crate::admit::{Limits, PrepareError, ProducerLimits};
use crate::check;
use crate::embed::{Outcome, Reply};
use alloc::format;

const HELPER: &str = "pub double = n => n * 2\n";

pub(super) fn session() -> CheckedSession {
    CheckedSession::new(
        crate::decl::Declarations::new(),
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn done(
    outcome: Outcome<Result<CheckedReport, PrepareError>>,
) -> Result<CheckedReport, PrepareError> {
    match outcome {
        Outcome::Done(report) => report,
        Outcome::Request(_) => panic!("unexpected request"),
    }
}
/// A session that loaded one file of about `bytes` bytes: one
/// definition under a long doc block, so the file grows in bytes only.
fn with_file(bytes: usize) -> (CheckedSession, usize) {
    let mut file = String::from("##\n\n## ");
    file.push_str(&"word ".repeat(bytes / 5));
    file.push('\n');
    file.push_str(HELPER);
    let mut s = session();
    assert!(matches!(s.line("use big"), Outcome::Request(_)));
    let report =
        done(s.reply(Reply::File(Some(file.clone()))).unwrap()).unwrap();
    assert!(report.accepted().is_some(), "{:?}", report.diagnostics());
    (s, file.len())
}
/// The least work limit at which the query `)` is admitted. A syntax
/// error does no metered work after the copy, so this is the text and
/// copy charge.
fn cut(s: &mut CheckedSession) -> u64 {
    let admitted = |s: &mut CheckedSession, work| {
        s.limits = ProducerLimits {
            work,
            ..ProducerLimits::default()
        };
        let result = done(s.query(")"));
        s.limits = ProducerLimits::default();
        match result {
            Ok(_) => true,
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Work,
            }) => false,
            Err(error) => panic!("{error:?}"),
        }
    };
    let (mut low, mut high) = (0, ProducerLimits::default().work);
    assert!(admitted(s, high));
    while low < high {
        let mid = low + (high - low) / 2;
        if admitted(s, mid) {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    low
}

/// The copy is paid, before it is made, in proportion to the files the
/// session holds: refused one unit below the charge with nothing
/// changed, admitted at it, and a larger file costs its extra bytes.
#[test]
fn a_query_pays_its_copy_by_the_files_the_session_holds() {
    let (mut small, small_bytes) = with_file(1_000);
    let (mut large, large_bytes) = with_file(200_000);
    let mut charges = Vec::new();
    for s in [&mut small, &mut large] {
        let charge = cut(s);
        let (bytes, entries) = s.source.admission_copy_size();
        assert_eq!(
            charge,
            4 + u64::try_from(bytes + entries).unwrap(),
            "text, copy bytes and entries"
        );
        s.limits.work = charge - 1;
        assert!(matches!(
            done(s.query(")")),
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Work
            })
        ));
        s.limits.work = charge;
        let report = done(s.query(")")).unwrap();
        assert!(!report.diagnostics().is_empty());
        s.limits = ProducerLimits::default();
        assert_eq!(s.source(), "use big\n\n");
        charges.push(charge);
    }
    let grown = charges[1] - charges[0];
    let file = u64::try_from(large_bytes - small_bytes).unwrap();
    assert!(grown >= file, "{}", format!("{grown} < {file}"));
}

/// A line or query refused at its first charge keeps a waiting query;
/// one that passes it abandons the waiting query even when it is
/// refused later.
#[test]
fn a_waiting_query_survives_a_call_refused_at_its_first_charge() {
    let mut s = session();
    assert!(done(s.line("x = 1")).unwrap().accepted().is_some());
    let waiting = "use helper\nhelper.double x";
    assert!(matches!(s.query(waiting), Outcome::Request(_)));
    s.limits.work = 1_000;
    let long = "1".repeat(300);
    for refused in [s.line(&long), s.query(&long)] {
        assert!(matches!(
            done(refused),
            Err(PrepareError::LimitExceeded {
                bound: RunBound::Work
            })
        ));
    }
    s.limits = ProducerLimits::default();
    let report =
        done(s.reply(Reply::File(Some(HELPER.into()))).unwrap()).unwrap();
    assert!(report.diagnostics().is_empty() && report.accepted().is_none());
    assert!(report.source().contains("double x"));
    // A query that pays its copy and is refused while checking has
    // abandoned the waiting one.
    assert!(matches!(s.query(waiting), Outcome::Request(_)));
    let compile = "Compile (1 + 2)";
    s.limits.work = cut_of(&s, compile) + 50;
    assert!(matches!(
        done(s.query(compile)),
        Err(PrepareError::LimitExceeded { .. })
    ));
    s.limits = ProducerLimits::default();
    assert!(s.query.is_none());
    assert!(matches!(
        s.reply(Reply::File(None)),
        Err(PrepareError::InvalidState)
    ));
    assert_eq!(s.source(), "x = 1\n\n");
}
/// The text and copy charge of `text`, from the same size the query
/// reads.
fn cut_of(s: &CheckedSession, text: &str) -> u64 {
    let (bytes, entries) = s.source.admission_copy_size();
    u64::try_from(4 * text.len() + bytes + entries).unwrap()
}

/// A session of `n` accepted lines of one width.
fn with_lines(n: usize) -> CheckedSession {
    let mut s = session();
    for k in 0..n {
        let line = format!("v{k:04} = {k:04}");
        assert!(done(s.line(&line)).unwrap().accepted().is_some());
    }
    s
}

/// The copy charge grows linearly with the session's lines: the
/// second hundred lines cost what the first hundred did, within one
/// line's worth.
#[test]
fn a_query_copy_charge_is_linear_in_the_session_lines() {
    let n = 100;
    let charges: Vec<u64> =
        [0, n, 2 * n].map(|k| cut(&mut with_lines(k))).to_vec();
    let (first, second) = (charges[1] - charges[0], charges[2] - charges[1]);
    let line = first / u64::try_from(n).unwrap();
    assert!(line > 0);
    assert!(
        first.abs_diff(second) <= line,
        "{}",
        format!("first {first}, second {second}, a line {line}")
    );
}

/// A line waiting for a file holds its replied files' syntax errors;
/// a query copies them and pays one entry and the stem's bytes for
/// each, in work.
#[test]
fn a_query_pays_for_a_waiting_lines_file_errors() {
    let mut charges = Vec::new();
    let mut counts = Vec::new();
    for reps in [10, 10_000] {
        let junk = "\u{1} ".repeat(reps);
        counts.push(
            crate::parse::parse(crate::lex::lex(&junk))
                .unwrap_err()
                .len(),
        );
        let mut s = session();
        let line = "use bad\nuse other\nbad.x";
        assert!(matches!(s.line(line), Outcome::Request(_)));
        let waiting = s.reply(Reply::File(Some(junk))).unwrap();
        assert!(matches!(waiting, Outcome::Request(_)));
        charges.push(cut(&mut s));
    }
    let errors = u64::try_from(counts[1] - counts[0]).unwrap();
    assert!(errors >= 9_990);
    assert_eq!(charges[1] - charges[0], errors * (1 + "bad".len() as u64));
}

/// A withdrawal refused, by its ticket or by a limit, keeps a waiting
/// query; only one that succeeds abandons it.
#[test]
fn a_refused_withdrawal_keeps_a_waiting_query() {
    let mut s = session();
    assert!(done(s.line("x = 1")).unwrap().accepted().is_some());
    let first = done(s.line("y = 2")).unwrap();
    let line = done(s.line("z = 3")).unwrap();
    assert!(matches!(
        s.query("use helper\nhelper.double x"),
        Outcome::Request(_)
    ));
    assert!(matches!(
        s.withdraw(first.accepted().unwrap()),
        Err(PrepareError::InvalidTicket)
    ));
    s.limits.work = 1;
    assert!(matches!(
        s.withdraw(line.accepted().unwrap()),
        Err(PrepareError::LimitExceeded { .. })
    ));
    s.limits = ProducerLimits::default();
    assert!(s.query.is_some());
    let report =
        done(s.reply(Reply::File(Some(HELPER.into()))).unwrap()).unwrap();
    assert!(report.diagnostics().is_empty() && report.accepted().is_none());
    assert_eq!(s.source(), "x = 1\n\ny = 2\n\nz = 3\n\n");
}
