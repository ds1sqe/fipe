use crate::{
    admission::producer::{CheckedSession, Executable},
    check,
    decl::Declarations,
    embed::Outcome,
    infer::interface::BYPASS_RESOLUTION,
    meter::{interface::Limits, Charges, ProducerLimits},
};
use alloc::{string::String, vec::Vec};

fn preparation(
    declarations: &Declarations,
    script: bool,
    limits: ProducerLimits,
) -> Result<Charges, String> {
    let report = if script {
        Executable::check_script(
            "1",
            "main",
            Vec::new(),
            declarations,
            check::Options::default(),
            Limits::default(),
            limits,
        )
    } else {
        CheckedSession::new(
            declarations.clone(),
            check::Options::default(),
            Limits::default(),
            limits,
        )
        .map(|mut session| match session.line("1") {
            Outcome::Done(report) => report,
            Outcome::Request(_) => panic!("no files requested"),
        })
        .and_then(core::convert::identity)
    };
    report
        .map(|r| r.executable().unwrap().preparation_charges())
        .map_err(|e| alloc::format!("{e:?}"))
}

#[test]
fn first_line_and_script_keep_exact_charges() {
    let declarations = Declarations::new();
    for script in [false, true] {
        let run = |limits, bypass| {
            BYPASS_RESOLUTION.with(|flag| flag.set(bypass));
            let outcome = preparation(&declarations, script, limits);
            BYPASS_RESOLUTION.with(|flag| flag.set(false));
            outcome
        };
        let charges = run(ProducerLimits::default(), false).unwrap();
        assert_eq!(Ok(charges), run(ProducerLimits::default(), true));
        let exact = ProducerLimits {
            nodes: charges.nodes,
            edges: charges.edges,
            members: charges.members,
            work: charges.work,
        };
        for limits in [
            exact,
            ProducerLimits {
                nodes: charges.nodes - 1,
                ..exact
            },
            ProducerLimits {
                edges: charges.edges - 1,
                ..exact
            },
            ProducerLimits {
                members: charges.members - 1,
                ..exact
            },
            ProducerLimits {
                work: charges.work - 1,
                ..exact
            },
        ] {
            assert_eq!(run(limits, false), run(limits, true));
        }
    }
}
