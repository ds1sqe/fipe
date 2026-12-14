extern crate std;
use super::checked_session::CheckedSession;
use super::*;
use crate::admit::{Limits, ProducerLimits};
use crate::check;
use crate::embed::Outcome;
use crate::value::copy::Copier;

#[test]
fn genuine_checked_defaults_release_both_last_owner_orders() {
    const CHILD: &str = "FIPE_CHECKED_SOURCE_OWNER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "admit::producer::source_owner_tests::genuine_checked_defaults_release_both_last_owner_orders", "--nocapture"])
            .env(CHILD, "small").stderr(std::process::Stdio::inherit()).output().unwrap();
        let status = output.status;
        assert!(status.success(), "checked source owner child: {status}");
        // A selector that matches nothing runs zero tests and exits 0.
        let stdout = std::string::String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.lines().any(|line| line == "running 1 test")
                && stdout
                    .lines()
                    .any(|line| line.starts_with("test result: ok. 1 passed;")),
            "child did not run exactly one test; its stdout:\n{stdout}"
        );
        return;
    }
    std::thread::Builder::new().stack_size(512 * 1024).spawn(|| {
        for source_first in [true, false] {
            let mut declarations = crate::decl::Declarations::new();
            declarations.module("host", "pub type R<T> { pub items: Vec<T>, checked: Integer = (helper items) }\nhelper: Vec<a> -> Integer = xs => 0\nimpl R<T> { build: Vec<T> -> Self = xs => R { items: xs } }\npub read: R<a> -> Integer").unwrap();
            let mut session = CheckedSession::new(declarations, check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
            let Outcome::Done(Ok(report)) = session.line("use host\nmake = xs => host.R.build xs\n(host.read (make [1]), host.read (make [\"s\"]))") else { panic!("authentic supplied default") };
            assert!(report.diagnostics().is_empty(), "{:?}", report.diagnostics());
            let code = report.into_executable().unwrap();
            let mut limited = CheckedSession::new(session.source.admission_declarations().clone(), check::Options::default(), Limits::default(), ProducerLimits::default()).unwrap();
            limited.limits.nodes = code.preparation_charges().nodes - 1;
            assert!(matches!(limited.line(code.source()), Outcome::Done(Err(super::super::PrepareError::LimitExceeded { bound: RunBound::Nodes }))));
            assert!(limited.source.source().is_empty());
            assert!(limited.owner.published.borrow().latest.is_none());
            limited.limits = ProducerLimits::default();
            let Outcome::Done(Ok(healthy)) = limited.line(code.source()) else { panic!("healthy after partial preparation limit") };
            assert!(healthy.diagnostics().is_empty() && healthy.executable().is_some());
            let contracts = healthy.executable().unwrap().0.program.host_contracts.as_deref().unwrap();
            let requirements = (contracts as &dyn core::any::Any)
                .downcast_ref::<crate::capture::Requirements>().unwrap();
            let limited_typed = Rc::downgrade(&requirements.checked_expressions()[0].typed);
            drop(limited);
            assert!(limited_typed.upgrade().is_some());
            drop(healthy);
            assert!(limited_typed.upgrade().is_none());
            let contracts = code.0.program.host_contracts.as_deref().unwrap();
            let requirements = (contracts as &dyn core::any::Any)
                .downcast_ref::<crate::capture::Requirements>().unwrap();
            assert!(!requirements.checked_expressions().is_empty());
            let mut copied = Some(requirements.copied(&Copier {
                meter: Rc::new(RunMeter::new(super::super::RunLimits::default())),
            }).unwrap());
            let captured = copied.as_ref().unwrap();
            assert_eq!(captured.checked_expressions().len(), requirements.checked_expressions().len());
            for (left, right) in captured.checked_expressions().iter().zip(requirements.checked_expressions()) {
                assert_eq!(left.origin, right.origin);
                assert_eq!(left.value, right.value);
                assert!(Rc::ptr_eq(&left.resolved, &right.resolved));
                assert!(Rc::ptr_eq(&left.typed, &right.typed));
            }
            assert_eq!(captured.sources().len(), requirements.sources().len());
            for (left, right) in captured.sources().iter().zip(requirements.sources()) {
                assert!(Rc::ptr_eq(left, right));
            }
            assert_eq!(captured.uses(), requirements.uses());
            assert_eq!(captured.rows(), requirements.rows());
            let checked = Rc::downgrade(&requirements.checked_expressions()[0].typed);
            let source = Rc::downgrade(requirements.sources().iter().find(|source| source.member.name == "build").expect("written helper contract"));
            let before = String::from(session.source.source());
            let Outcome::Done(Ok(refused)) = session.line("x = host.R.build [2]\nx + true") else { panic!("genuine type refusal") };
            assert!(!refused.diagnostics().is_empty());
            assert!(refused.executable().is_none());
            assert_eq!(session.source.source(), before);
            drop(refused);
            assert!(checked.upgrade().is_some() && source.upgrade().is_some());
            if !source_first { drop(copied.take()); }
            if source_first {
                drop(session);
                assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                assert!(!code.source().is_empty());
                drop(code);
            } else {
                drop(code);
                assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                let Outcome::Done(Ok(healthy)) = session.line("host.R.build [3]") else { panic!("surviving Session") };
                assert!(healthy.diagnostics().is_empty(), "{:?}", healthy.diagnostics());
                assert!(healthy.executable().is_some());
                drop(healthy);
                drop(session);
            }
            if source_first {
                assert!(checked.upgrade().is_some() && source.upgrade().is_some());
                drop(copied.take());
            }
            assert!(checked.upgrade().is_none() && source.upgrade().is_none());
        }
    }).unwrap().join().unwrap();
}
