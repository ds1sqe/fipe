use super::{
    offers, refusal, Context, Host, Progress, Refusal, RunError, Selection,
};
use crate::work::TimeGroups;
use fipe_base::meter::{Locator, RunBound};
use fipe_host_contract::declarations::time::DECLARATIONS;
use fipe_semantic::decl::Declarations;
use fipe_value::value::Reason;

#[test]
fn every_run_error_keeps_its_work_refusal() {
    let at = Locator::default();
    let required = 42;
    let declaration = 7;
    let selector = 9;
    for error in [
        RunError::InputArity { spots: 2 },
        RunError::InputMismatch { at },
        RunError::InvalidInputReference { at },
    ] {
        assert_eq!(refusal(&error), Refusal::Input);
    }
    assert_eq!(
        refusal(&RunError::MissingMember { required, at }),
        Refusal::Member,
    );
    for error in [RunError::InvalidCall, RunError::AlreadyDispatched] {
        assert_eq!(refusal(&error), Refusal::Association);
    }
    for error in [
        RunError::MissingProducer,
        RunError::StaleContext { at },
        RunError::InvalidContract { at },
        RunError::InvalidReference { at },
        RunError::ValueProof { at },
        RunError::IncompatibleInterface { required, at },
        RunError::MissingIntrinsic { declaration, at },
        RunError::IncompatibleIntrinsic { declaration, at },
        RunError::UnsupportedTransport { required, at },
        RunError::Incomplete { at },
        RunError::InvalidProfile { selector },
        RunError::DuplicateEntry { selector },
        RunError::InvalidReply,
        RunError::InvalidWithdrawal,
        RunError::RunPaused,
        RunError::LimitExceeded {
            bound: RunBound::Work,
            at,
        },
    ] {
        assert_eq!(refusal(&error), Refusal::Profile);
    }
}

#[test]
fn a_time_call_requires_every_error_constructor() {
    let mut declarations = Declarations::new();
    for &(namespace, source) in DECLARATIONS {
        declarations
            .module(namespace, &source.replace(", Provider", ""))
            .unwrap();
    }
    let selection = Selection {
        time: Some(TimeGroups {
            monotonic: true,
            ..TimeGroups::default()
        }),
        ..Selection::default()
    };
    let offers = offers(&declarations, &selection);
    let mut context =
        Context::with_offers(declarations, &[], "", offers).unwrap();
    let checked = context.prepare("time_effects.monotonic_now ()").unwrap();
    let mut host = Host::default();
    let (_, Progress::Done(Err(fault))) =
        context.execute(&mut host, &checked, None).unwrap()
    else {
        panic!("expected an incomplete time schema")
    };
    assert_eq!(fault.reason, Reason::Host("InvalidTimeSchema".into()));
}
