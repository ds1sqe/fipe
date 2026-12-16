use super::*;
#[test]
fn inclusive_independent_atomic_limits() {
    for bound in [
        RunBound::Nodes,
        RunBound::Edges,
        RunBound::Members,
        RunBound::Work,
    ] {
        for maximum in [0, 1, 2] {
            let mut limits = RunLimits {
                nodes: usize::MAX,
                edges: usize::MAX,
                members: usize::MAX,
                work: u64::MAX,
            };
            let mut amount = Charges::default();
            match bound {
                RunBound::Nodes => {
                    limits.nodes = maximum;
                    amount.nodes = 1;
                }
                RunBound::Edges => {
                    limits.edges = maximum;
                    amount.edges = 1;
                }
                RunBound::Members => {
                    limits.members = maximum;
                    amount.members = 1;
                }
                RunBound::Work => {
                    limits.work = maximum as u64;
                    amount.work = 1;
                }
            }
            let meter = RunMeter::new(limits);
            for _ in 0..maximum {
                assert_eq!(meter.reserve(amount), Ok(()));
            }
            let accepted = meter.charges();
            assert_eq!(meter.reserve(amount), Err(bound));
            assert_eq!(meter.charges(), accepted);
            assert_eq!(RunMeter::new(limits).charges(), Charges::default());
        }
    }
    let overflow = RunMeter::new(RunLimits {
        work: u64::MAX,
        ..RunLimits::default()
    });
    let before = overflow.charges();
    assert_eq!(overflow.refuse(RunBound::Work), RunBound::Work);
    assert_eq!(overflow.nodes(0), Err(RunBound::Work));
    assert_eq!(overflow.refuse(RunBound::Nodes), RunBound::Work);
    assert_eq!(overflow.charges(), before);
    let meter = RunMeter::new(RunLimits {
        nodes: usize::MAX,
        edges: usize::MAX,
        members: usize::MAX,
        work: u64::MAX,
    });
    meter
        .reserve(Charges {
            nodes: usize::MAX,
            ..Charges::default()
        })
        .unwrap();
    assert_eq!(meter.nodes(1), Err(RunBound::Nodes));
}

#[test]
fn fits_neither_reserves_nor_poisons() {
    let meter = RunMeter::new(RunLimits {
        work: 10,
        ..RunLimits::default()
    });
    meter.work(4).unwrap();
    let six = Charges {
        work: 6,
        ..Charges::default()
    };
    assert!(meter.fits(six));
    assert!(!meter.fits(Charges { work: 7, ..six }));
    assert_eq!(meter.charges().work, 4);
    assert_eq!(meter.exhausted(), None);
    assert_eq!(meter.reserve(six), Ok(()));
    assert_eq!(meter.work(1), Err(RunBound::Work));
    assert!(!meter.fits(Charges::default()));
}

#[test]
fn preparation_and_declaration_entries() {
    use super::interface::{Bound, Error};
    use crate::error::adm;
    let site = crate::token::Span::default();
    for (error, expected) in [
        (PrepareError::InvalidState, &adm::INVALID_STATE),
        (PrepareError::InvalidTicket, &adm::INVALID_TICKET),
        (PrepareError::InvalidSource { site }, &adm::INVALID_SOURCE),
        (
            PrepareError::LimitExceeded {
                bound: RunBound::Work,
            },
            &adm::PREPARATION_LIMIT,
        ),
        (PrepareError::RevisionExhausted, &adm::REVISION_EXHAUSTED),
    ] {
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
    for (error, expected) in [
        (
            Error::InvalidContract { module: 1, site },
            &adm::INVALID_DECLARATION,
        ),
        (
            Error::MissingMember { required: 0 },
            &adm::MISSING_DECLARATION,
        ),
        (
            Error::IncompatibleInterface { required: 0 },
            &adm::INCOMPATIBLE_DECLARATION,
        ),
        (Error::InvalidMember { required: 0 }, &adm::INVALID_MEMBER),
        (
            Error::LimitExceeded {
                bound: Bound::Modules,
            },
            &adm::DECLARATION_LIMIT,
        ),
    ] {
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
        let wrapped = PrepareError::InvalidDeclarations(error);
        assert_eq!(wrapped.entry(), expected);
        assert_eq!(wrapped.kind(), expected.kind);
    }
}

#[test]
fn run_entries() {
    use crate::error::adm;
    let at = Locator::default();
    for (error, expected) in [
        (RunError::MissingProducer, &adm::DEFECT),
        (RunError::StaleContext { at }, &adm::STALE_CONTEXT),
        (RunError::InvalidContract { at }, &adm::INVALID_CONTRACT),
        (RunError::InvalidReference { at }, &adm::INVALID_REFERENCE),
        (RunError::InputArity { spots: 2 }, &adm::INPUT_ARITY),
        (RunError::InputMismatch { at }, &adm::INPUT_MISMATCH),
        (
            RunError::InvalidInputReference { at },
            &adm::INVALID_INPUT_REFERENCE,
        ),
        (RunError::ValueProof { at }, &adm::VALUE_PROOF),
        (
            RunError::MissingMember { required: 1, at },
            &adm::MISSING_MEMBER,
        ),
        (
            RunError::IncompatibleInterface { required: 1, at },
            &adm::INCOMPATIBLE_INTERFACE,
        ),
        (
            RunError::MissingIntrinsic { declaration: 1, at },
            &adm::MISSING_INTRINSIC,
        ),
        (
            RunError::IncompatibleIntrinsic { declaration: 1, at },
            &adm::INCOMPATIBLE_INTRINSIC,
        ),
        (
            RunError::UnsupportedTransport { required: 1, at },
            &adm::UNSUPPORTED_TRANSPORT,
        ),
        (RunError::Incomplete { at }, &adm::INCOMPLETE),
        (
            RunError::InvalidProfile { selector: 1 },
            &adm::INVALID_PROFILE,
        ),
        (
            RunError::DuplicateEntry { selector: 1 },
            &adm::DUPLICATE_ENTRY,
        ),
        (RunError::InvalidCall, &adm::INVALID_CALL),
        (RunError::AlreadyDispatched, &adm::ALREADY_DISPATCHED),
        (RunError::InvalidReply, &adm::INVALID_REPLY),
        (RunError::InvalidWithdrawal, &adm::INVALID_WITHDRAWAL),
        (RunError::RunPaused, &adm::RUN_PAUSED),
        (
            RunError::LimitExceeded {
                bound: RunBound::Work,
                at,
            },
            &adm::RUN_LIMIT,
        ),
    ] {
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
}

#[test]
fn transfer_entries() {
    use super::transfer::{TransferBound, TransferError};
    use crate::error::adm;
    let at = Locator::default();
    for (error, expected) in [
        (TransferError::Run(RunError::RunPaused), &adm::RUN_PAUSED),
        (TransferError::InvalidPacket { at }, &adm::INVALID_PACKET),
        (TransferError::Affinity { at }, &adm::AFFINITY),
        (
            TransferError::LimitExceeded {
                bound: TransferBound::Depth,
                at,
            },
            &adm::TRANSFER_LIMIT,
        ),
    ] {
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
}
