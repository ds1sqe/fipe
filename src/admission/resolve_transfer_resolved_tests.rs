use crate::decl::Declarations;
use crate::{
    admission::{producer::CheckedSession, transfer},
    meter::{
        error::RunError,
        interface::Limits,
        transfer::{TransferError, TransferLimits},
        ProducerLimits, RunBound,
    },
};

#[test]
fn checked_resolution_copy_pays_exact_and_one_less() {
    let mut session = CheckedSession::new(
        Declarations::new(),
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(report) =
        session.line("identity: Integer -> Integer = value => value\nidentity")
    else {
        panic!("no files")
    };
    let report = report.unwrap();
    let source = report.resolved().expect("original checked resolution");
    let mut measured = transfer::new(TransferLimits::default()).unwrap();
    assert_eq!(source.transfer_copy(&mut measured).unwrap(), *source);
    let required = measured.finish().run.nodes;
    assert!(required > 0);
    for nodes in [required, required - 1] {
        let mut limits = TransferLimits::default();
        limits.run.nodes = nodes;
        let mut meter = transfer::new(limits).unwrap();
        let result = source.transfer_copy(&mut meter);
        if nodes == required {
            assert_eq!(result.unwrap(), *source);
        } else {
            assert!(matches!(
                result,
                Err(TransferError::Run(RunError::LimitExceeded {
                    bound: RunBound::Nodes,
                    ..
                }))
            ));
        }
    }
}
