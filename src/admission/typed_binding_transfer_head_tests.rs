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
fn checked_head_copy_pays_its_exact_node_bound() {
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
    let head = report
        .typed()
        .unwrap()
        .frozen
        .iter()
        .find_map(|(_, local)| {
            local.heads.as_ref().and_then(|heads| heads.first())
        })
        .expect("original checked function head");
    let limits = TransferLimits {
        run: crate::meter::RunLimits {
            nodes: 1,
            ..crate::meter::RunLimits::default()
        },
        ..TransferLimits::default()
    };
    let mut exact = transfer::new(limits).unwrap();
    assert_eq!(head.transfer_copy(&mut exact).unwrap(), *head);
    let mut short = transfer::new(TransferLimits {
        run: crate::meter::RunLimits {
            nodes: 0,
            ..limits.run
        },
        ..limits
    })
    .unwrap();
    assert!(matches!(
        head.transfer_copy(&mut short),
        Err(TransferError::Run(RunError::LimitExceeded {
            bound: RunBound::Nodes,
            ..
        }))
    ));
}
