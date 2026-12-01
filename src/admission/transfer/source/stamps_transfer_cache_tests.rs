use super::*;
use crate::admission::{
    CheckedSession, Limits, ProducerLimits, RunBound, RunError, TransferError,
    TransferLimits,
};
use crate::meter::transfer::TransferMeter;

#[test]
fn checked_cache_copy_and_reconstruction_have_exact_bounds() {
    let mut declarations = crate::decl::Declarations::new();
    declarations
        .module("io", "pub type resource File\npub open: () -> File")
        .unwrap();
    let mut session = CheckedSession::new(
        declarations,
        crate::check::Options::default(),
        Limits::default(),
        ProducerLimits::default(),
    )
    .unwrap();
    let crate::embed::Outcome::Done(first) = session.line("use io\nio.open")
    else {
        panic!("no files")
    };
    assert!(first.unwrap().executable().is_some());
    let crate::embed::Outcome::Done(report) = session.line("()") else {
        panic!("no files")
    };
    let report = report.unwrap();
    let code = report.executable().expect("genuine checked catalog");
    let tables = code.0.catalog.tables.borrow();
    let source = &tables.resource_cache;
    let mut measured = TransferMeter::new(TransferLimits::default()).unwrap();
    let entries = source
        .transfer_snapshot(tables.meanings.len(), &mut measured)
        .unwrap();
    assert!(!entries.is_empty());
    let required = measured.finish().run.nodes;
    for nodes in [required, required - 1] {
        let mut limits = TransferLimits::default();
        limits.run.nodes = nodes;
        let mut meter = TransferMeter::new(limits).unwrap();
        let copied =
            source.transfer_snapshot(tables.meanings.len(), &mut meter);
        if nodes == required {
            assert_eq!(copied.unwrap().len(), entries.len());
        } else {
            assert!(matches!(
                copied,
                Err(TransferError::Run(RunError::LimitExceeded {
                    bound: RunBound::Nodes,
                    ..
                }))
            ));
        }
    }
    let indexes: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(ordinal, (index, _))| (*index, ordinal))
        .collect();
    crate::admission::transfer::source::test_fresh_stamps(
        entries.len(),
        |fresh| {
            for nodes in [required, required - 1] {
                let mut limits = TransferLimits::default();
                limits.run.nodes = nodes;
                let mut meter = TransferMeter::new(limits).unwrap();
                let rebuilt = ResourceCache::transfer_reconstruct(
                    &indexes,
                    fresh,
                    tables.meanings.len(),
                    &mut meter,
                );
                if nodes == required {
                    let rebuilt = rebuilt.unwrap();
                    for (ordinal, (index, old)) in entries.iter().enumerate() {
                        let stamp = fresh.get(ordinal).unwrap();
                        assert!(!Rc::ptr_eq(old, stamp));
                        assert_eq!(rebuilt.index(stamp), Some(*index));
                        assert_eq!(source.index(old), Some(*index));
                    }
                } else {
                    assert!(matches!(
                        rebuilt,
                        Err(TransferError::Run(RunError::LimitExceeded {
                            bound: RunBound::Nodes,
                            ..
                        }))
                    ));
                }
            }
        },
    );
}
