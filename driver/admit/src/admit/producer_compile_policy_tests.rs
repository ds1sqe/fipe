use super::checked_session::{CheckedReport, CheckedSession};
use crate::admit::{Limits, ProducerLimits};
use crate::check;
use crate::embed::Outcome;

fn session(prelude: &str) -> CheckedSession {
    let mut declarations = crate::decl::Declarations::new();
    declarations.prelude =
        crate::decl::Namespace::parse("prelude", prelude).unwrap();
    CheckedSession::new(
        declarations,
        check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap()
}
fn report(
    session: &mut CheckedSession,
    source: &str,
) -> Result<CheckedReport, super::super::PrepareError> {
    let Outcome::Done(report) = session.line(source) else {
        panic!("unexpected source request")
    };
    report
}
#[test]
fn compile_demand_uses_checked_native_cache_with_unused_extras() {
    let prelude = alloc::format!(
        "{}\npub mystery: Integer -> Integer\n",
        crate::decl::prelude_source()
    );
    let mut checked = session(&prelude);
    let valid = report(&mut checked, "Compile (1 + 2)").unwrap();
    assert!(valid.diagnostics().is_empty(), "{:?}", valid.diagnostics());
    assert!(valid.executable().is_some());
    let old = valid.accepted().unwrap().clone();
    let missing = report(&mut checked, "Compile (mystery 2)").unwrap();
    assert_eq!(missing.diagnostics()[0].entry().id, "CHK008");
    assert!(missing.executable().is_none());
    assert!(checked.withdraw(&old).unwrap().is_some());
}
#[test]
fn reached_changed_intrinsic_is_refused_without_publication() {
    let prelude = crate::decl::prelude_source().replacen(
        "pub show: Show a => a -> String",
        "pub show: Show a => a -> Integer",
        1,
    );
    let mut checked = session(&prelude);
    let result = report(&mut checked, "Compile (show 1)");
    assert!(result.map_or(true, |report| report.executable().is_none()
        && !report.diagnostics().is_empty()));
    assert!(checked.owner.published.borrow().latest.is_none());
}
