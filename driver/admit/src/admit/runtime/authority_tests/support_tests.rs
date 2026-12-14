use super::super::*;
use crate::admit::producer::{CheckedReport, CheckedSession};
use crate::admit::{Limits, ProducerLimits, RunLimits};
use crate::embed::Outcome;

pub(super) fn source() -> CheckedSession {
    CheckedSession::new(
        crate::decl::Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
pub(super) fn checked(
    source: &mut CheckedSession,
    text: &str,
) -> CheckedReport {
    let Outcome::Done(report) = source.line(text) else {
        panic!("original source publication");
    };
    let report = report.unwrap();
    assert!(
        report.diagnostics().is_empty(),
        "{:?}",
        report.diagnostics()
    );
    report
}
pub(super) fn meter() -> Rc<RunMeter> {
    Rc::new(RunMeter::new(RunLimits::default()))
}
