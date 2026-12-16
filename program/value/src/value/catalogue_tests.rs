use super::{Kind, Reason};
use crate::value::resource::ResourceError;
use alloc::string::ToString;

#[test]
fn run_reasons_have_distinct_entries_from_checking() {
    let reasons = [
        (Reason::Budget, "RUN001", Kind::Limit),
        (Reason::DivideByZero, "RUN002", Kind::Fault),
        (Reason::NotFinite, "RUN003", Kind::Fault),
        (
            Reason::NotExact {
                value: "2.5".into(),
                target: "Integer".into(),
            },
            "RUN004",
            Kind::Fault,
        ),
        (
            Reason::Failed {
                entry: 0,
                value: "0".into(),
            },
            "RUN005",
            Kind::Fault,
        ),
        (Reason::Cast, "RUN006", Kind::Fault),
        (
            Reason::Defect("invalid checked body".into()),
            "RUN007",
            Kind::Defect,
        ),
        (Reason::Host("no entry".into()), "RUN008", Kind::Refused),
        (Reason::Message("oops".into()), "RUN009", Kind::Fault),
    ];
    for (reason, id, kind) in reasons {
        assert_eq!(reason.entry().id, id);
        assert_eq!(reason.kind(), kind);
        assert!(reason.check_entry().id.starts_with("CHK"));
    }
    let defect = Reason::Defect("missing packed identity".into());
    assert_eq!(defect.check_entry().id, "CHK007");
    assert_eq!(defect.to_string(), "missing packed identity");
    assert_eq!(Reason::Host("denied".into()).to_string(), "host: denied");
}

#[test]
fn resource_errors_distinguish_lookup_projection_and_budget() {
    for (error, id) in [
        (ResourceError::NotFound, "RUN011"),
        (ResourceError::Ambiguous, "RUN012"),
        (ResourceError::NotResource, "RUN013"),
        (ResourceError::NotMonomorphic, "RUN014"),
        (ResourceError::NoPendingCall, "RUN015"),
        (ResourceError::NotResourceResult, "RUN016"),
        (ResourceError::NonConcrete, "RUN017"),
        (ResourceError::InvalidPath { step: 2 }, "RUN018"),
    ] {
        assert_eq!(error.entry().id, id);
        assert_eq!(error.kind(), Kind::Usage);
    }
    assert_eq!(ResourceError::Budget.entry().id, "RUN019");
    assert_eq!(ResourceError::Budget.kind(), Kind::Limit);
}
