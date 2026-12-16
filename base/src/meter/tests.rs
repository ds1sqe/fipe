use super::interface::{Bound, Error};
use super::transfer::{TransferBound, TransferError};
use super::*;
use crate::error::{adm, Entry};
use alloc::{collections::BTreeSet, string::ToString};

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

fn check_detail(error: &dyn core::fmt::Display) {
    let detail = error.to_string();
    assert!(!detail.trim().is_empty());
    assert!(
        detail.bytes().all(|byte| (b' '..=b'~').contains(&byte)),
        "{detail}"
    );
    let lower = detail.to_ascii_lowercase();
    assert!(!lower.contains("std host"), "{detail}");
    assert!(!lower.contains("standard host"), "{detail}");
    assert!(!detail.contains('{'), "{detail}");
}

fn preparation_cases() -> [(PrepareError, &'static Entry); 5] {
    let site = crate::token::Span::default();
    [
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
    ]
}

fn declaration_cases() -> [(Error, &'static Entry); 5] {
    let site = crate::token::Span::default();
    [
        (
            Error::InvalidContract { module: 1, site },
            &adm::INVALID_DECLARATION,
        ),
        (
            Error::MissingMember { required: 1 },
            &adm::MISSING_DECLARATION,
        ),
        (
            Error::IncompatibleInterface { required: 1 },
            &adm::INCOMPATIBLE_DECLARATION,
        ),
        (Error::InvalidMember { required: 1 }, &adm::INVALID_MEMBER),
        (
            Error::LimitExceeded { bound: Bound::Work },
            &adm::DECLARATION_LIMIT,
        ),
    ]
}

fn run_cases() -> [(RunError, &'static Entry); 24] {
    let at = Locator::default();
    [
        (RunError::MissingProducer, &adm::DEFECT),
        (RunError::StaleContext { at }, &adm::STALE_CONTEXT),
        (RunError::InvalidContract { at }, &adm::INVALID_CONTRACT),
        (RunError::InvalidReference { at }, &adm::INVALID_REFERENCE),
        (RunError::InputArity { spots: 0 }, &adm::INPUT_ARITY),
        (RunError::InputArity { spots: 1 }, &adm::INPUT_ARITY),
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
    ]
}

fn transfer_cases() -> [(TransferError, &'static Entry); 4] {
    let at = Locator::default();
    [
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
    ]
}

#[test]
fn preparation_and_declaration_entries() {
    for (error, expected) in preparation_cases() {
        check_detail(&error);
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
    for (error, expected) in declaration_cases() {
        check_detail(&error);
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
        let detail = error.to_string();
        let wrapped = PrepareError::InvalidDeclarations(error);
        assert_eq!(wrapped.to_string(), detail);
        assert_eq!(wrapped.entry(), expected);
        assert_eq!(wrapped.kind(), expected.kind);
    }
}

#[test]
fn run_entries() {
    for (error, expected) in run_cases() {
        check_detail(&error);
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
}

#[test]
fn transfer_entries() {
    for (error, expected) in transfer_cases() {
        check_detail(&error);
        assert_eq!(error.entry(), expected);
        assert_eq!(error.kind(), expected.kind);
    }
}

#[test]
fn admission_diagnostics_delegate_to_the_wrapped_cause() {
    let error = RunError::Incomplete {
        at: Locator::default(),
    };
    let expected =
        "error[ADM019] admission.incomplete: admission cannot follow every \
         call this code may make";
    assert_eq!(error.diagnostic().to_string(), expected);
    let wrapped = transfer::TransferError::Run(error);
    assert_eq!(wrapped.diagnostic().to_string(), expected);
}

#[test]
fn input_arity_describes_the_open_spots() {
    for (spots, detail) in [
        (0, "input was supplied but there are no open spots"),
        (1, "one open spot requires an input value"),
        (
            2,
            "this function has 2 open spots but input fills exactly one",
        ),
    ] {
        assert_eq!(RunError::InputArity { spots }.to_string(), detail);
    }
}

#[test]
fn different_admission_causes_have_distinct_details() {
    let mut details = BTreeSet::new();
    let mut record = |error: &dyn core::fmt::Display| {
        assert!(details.insert(error.to_string()), "{error}");
    };
    for (error, _) in preparation_cases() {
        record(&error);
    }
    for (error, _) in declaration_cases() {
        record(&error);
    }
    for (error, _) in run_cases() {
        record(&error);
    }
    for (error, _) in transfer_cases() {
        if let TransferError::Run(inner) = &error {
            assert_eq!(error.to_string(), inner.to_string());
        } else {
            record(&error);
        }
    }
    // 35 direct causes, including three wordings for input arity.
    assert_eq!(details.len(), 37);
}

#[test]
fn only_a_nonempty_source_span_gives_a_byte_range() {
    let detail = |start, end| {
        PrepareError::InvalidSource {
            site: crate::token::Span { start, end },
        }
        .to_string()
    };
    assert_eq!(detail(0, 0), "cannot prepare the source");
    assert_eq!(detail(4, 4), "cannot prepare the source");
    assert_eq!(detail(4, 10), "cannot prepare the source at bytes 4..10");
}

#[test]
fn a_shared_edge_limit_can_be_reported_as_nodes() {
    let limits = RunLimits {
        edges: 0,
        ..RunLimits::default()
    };
    let run = Rc::new(RunMeter::new(limits));
    let mut meter = interface::InterfaceMeter::with_run(
        interface::Limits::default(),
        Rc::clone(&run),
    );
    let error = meter.nodes(1).unwrap_err();
    assert_eq!(run.exhausted(), Some(RunBound::Edges));
    assert_eq!(
        error.to_string(),
        "checking declarations exceeds the limit on nodes or edges"
    );
}

#[test]
fn a_declaration_reports_bytes_only_for_a_nonempty_range() {
    let detail = |start, end| {
        Error::InvalidContract {
            module: 4,
            site: crate::token::Span { start, end },
        }
        .to_string()
    };
    let module = "invalid declaration contract reported at module index 4";
    assert_eq!(detail(0, 0), module);
    assert_eq!(detail(4, 4), module);
    assert_eq!(detail(4, 10), alloc::format!("{module}, bytes 4..10"));
}
